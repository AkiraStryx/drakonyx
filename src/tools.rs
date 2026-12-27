//! Things to do with the page in front: read it in peace, keep a picture of it, pop its video out.

use crate::ui;
use base64::Engine;
use serde_json::{json, Value};
use std::{ffi::c_void, io::Write, path::{Path, PathBuf}, ptr, rc::Rc};
use webview2_com::{CallDevToolsProtocolMethodCompletedHandler, ExecuteScriptCompletedHandler, Microsoft::Web::WebView2::Win32::*};
use windows::core::{w, Interface, BOOL, HSTRING};
use windows::Win32::{
    Foundation::*,
    Graphics::GdiPlus::{self, BitmapData, GdipBitmapLockBits, GdipBitmapUnlockBits, GdipCreateBitmapFromStream, GdipDisposeImage, GdipGetImageHeight, GdipGetImageWidth, GpBitmap, Rect},
    System::{Com::CoTaskMemFree, DataExchange::*, SystemInformation::GetLocalTime},
    UI::{Shell::*, WindowsAndMessaging::*},
};

/// Asks the engine's developer interface for something. It may answer at once if it can't be asked.
pub fn ask(view: &ICoreWebView2, method: &str, params: Value, done: impl Fn(Result<Value, String>) + 'static) {
    let done = Rc::new(done);
    let answer = done.clone();
    let asked = unsafe {
        view.CallDevToolsProtocolMethod(&HSTRING::from(method), &HSTRING::from(params.to_string()),
            &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |code, json| {
                answer(match code {
                    Ok(()) => serde_json::from_str(&json).map_err(|e| e.to_string()),
                    Err(e) => Err(e.message()),
                });
                Ok(())
            })))
    };
    if let Err(e) = asked {
        done(Err(e.message()));
    }
}

/// The same in a session with something else than the page, such as a service worker.
pub fn ask_in(view: &ICoreWebView2, session: &str, method: &str, params: Value, done: impl Fn(Result<Value, String>) + 'static) {
    let done = Rc::new(done);
    let answer = done.clone();
    let asked = view.cast::<ICoreWebView2_11>().and_then(|v| unsafe {
        v.CallDevToolsProtocolMethodForSession(&HSTRING::from(session), &HSTRING::from(method), &HSTRING::from(params.to_string()),
            &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |code, json| {
                answer(code.map_err(|e| e.message()).and_then(|_| serde_json::from_str(&json).map_err(|e| e.to_string())));
                Ok(())
            })))
    });
    if let Err(e) = asked {
        done(Err(e.message()));
    }
}

/// Loads the page again without anything the engine has saved of it. Unlike its own Ctrl+F5, this also works from the menu.
pub fn reload_fresh(view: &ICoreWebView2) {
    ask(view, "Page.reload", json!({ "ignoreCache": true }), |_| {});
}

/// Darkens pages that have no dark design of their own, or keeps those light that have one.
pub fn dark(view: &ICoreWebView2, on: bool, light: bool) {
    let wish = if light { json!([{ "name": "prefers-color-scheme", "value": "light" }]) } else { json!([]) };
    ask(view, "Emulation.setEmulatedMedia", json!({ "features": wish }), |_| {});
    ask(view, "Emulation.setAutoDarkModeOverride", if on { json!({ "enabled": true }) } else { json!({}) }, |_| {});
}

/// Tells pages whether the user likes dark designs. It counts for every tab of the same profile.
pub fn prefers_dark(view: &ICoreWebView2, on: bool) {
    let scheme = if on { COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK } else { COREWEBVIEW2_PREFERRED_COLOR_SCHEME_AUTO };
    unsafe {
        let _ = view.cast::<ICoreWebView2_13>().and_then(|v| v.Profile()).and_then(|p| p.SetPreferredColorScheme(scheme));
    }
}

pub fn mute(view: &ICoreWebView2, on: bool) {
    unsafe {
        let _ = view.cast::<ICoreWebView2_8>().and_then(|v| v.SetIsMuted(on));
    }
}

#[allow(dead_code)]
pub fn muted(view: &ICoreWebView2) -> bool {
    let mut on = BOOL(0);
    view.cast::<ICoreWebView2_8>().is_ok_and(|v| unsafe { v.IsMuted(&mut on) }.is_ok()) && on.as_bool()
}

/// Whether the page is making sound, even if it is muted.
#[allow(dead_code)]
pub fn playing(view: &ICoreWebView2) -> bool {
    let mut on = BOOL(0);
    view.cast::<ICoreWebView2_8>().is_ok_and(|v| unsafe { v.IsDocumentPlayingAudio(&mut on) }.is_ok()) && on.as_bool()
}

/// The engine's processes, to add up what they use.
pub fn process_ids(env: &ICoreWebView2Environment) -> Vec<u32> {
    let (mut out, mut count) = (Vec::new(), 0);
    unsafe {
        let Ok(all) = env.cast::<ICoreWebView2Environment8>().and_then(|e| e.GetProcessInfos()) else { return out };
        let _ = all.Count(&mut count);
        for n in 0..count {
            let mut id = 0;
            if all.GetValueAtIndex(n).and_then(|p| p.ProcessId(&mut id)).is_ok() && id > 0 {
                out.push(id as u32);
            }
        }
    }
    out
}

/// The highest and widest picture, in real pixels. Graphics cards stop a little above this.
const HIGHEST: f64 = 16_000.0;
const WIDEST: f64 = 8_000.0;

/// Takes a picture of what is on screen, or of the page from top to bottom.
pub fn screenshot(view: &ICoreWebView2, whole_page: bool, done: impl Fn(Result<Vec<u8>, String>) + 'static) {
    let finish = move |answer: Result<Value, String>| done(answer.and_then(|v| {
        let data = v["data"].as_str().unwrap_or_default();
        base64::engine::general_purpose::STANDARD.decode(data).ok().filter(|p| !p.is_empty())
            .ok_or_else(|| "The page gave no picture.".to_string())
    }));
    if !whole_page {
        return ask(view, "Page.captureScreenshot", json!({ "format": "png" }), finish);
    }
    let (again, finish) = (view.clone(), Rc::new(finish));
    ask(view, "Page.getLayoutMetrics", json!({}), move |metrics| match metrics {
        Ok(m) => {
            let finish = finish.clone();
            ask(&again, "Page.captureScreenshot", whole(&m), move |a| finish(a));
        }
        Err(e) => finish(Err(e)),
    });
}

/// What to ask for to get the whole page, given its measurements.
fn whole(m: &Value) -> Value {
    let n = |a: &str, b: &str| m[a][b].as_f64().filter(|n| *n > 0.0);
    let (Some(w), Some(h)) = (n("cssContentSize", "width"), n("cssContentSize", "height")) else { return json!({ "format": "png" }) };
    // How many real pixels make one of the page's.
    let scale = n("layoutViewport", "clientWidth").zip(n("cssLayoutViewport", "clientWidth")).map_or(1.0, |(real, css)| (real / css).max(1.0));
    json!({ "format": "png", "captureBeyondViewport": true,
        "clip": { "x": 0, "y": 0, "width": w.min((WIDEST / scale).floor()), "height": h.min((HIGHEST / scale).floor()), "scale": 1 } })
}

/// Saves a screenshot in the user's Pictures and says where.
pub fn save_picture(png: &[u8], title: &str) -> Result<PathBuf, String> {
    let pictures = unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_CREATE, None).map_err(|e| e.message())?;
        let folder = path.to_hstring().to_os_string();
        CoTaskMemFree(Some(path.0 as _));
        PathBuf::from(folder)
    };
    let t = unsafe { GetLocalTime() };
    let when = format!("{}-{:02}-{:02} {:02}.{:02}.{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    save_in(&pictures.join("Drakonyx screenshots"), &when, png, title)
}

fn save_in(dir: &Path, when: &str, png: &[u8], title: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let title = safe_name(title);
    let name = if title.is_empty() { when.to_string() } else { format!("{when} {title}") };
    for n in 1..1000 {
        let path = dir.join(if n == 1 { format!("{name}.png") } else { format!("{name} ({n}).png") });
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                return file.write_all(png).map(|_| path.clone()).map_err(|e| {
                    // Half a picture is no use to anyone.
                    let _ = std::fs::remove_file(&path);
                    e.to_string()
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("There are too many pictures with this name.".into())
}

/// A page's title without what Windows can't have in a file name, or what would disguise it.
fn safe_name(title: &str) -> String {
    let plain: String = title.chars().map(|c| match c {
        '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
        // Marks that turn the reading direction around can make a name look like another kind of file.
        '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' => ' ',
        c if c.is_control() => ' ',
        c => c,
    }).collect();
    let short: String = plain.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
    short.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string()
}

// The windows crate has these behind a feature that nothing else here needs.
extern "system" {
    fn GlobalAlloc(flags: u32, size: usize) -> *mut c_void;
    fn GlobalLock(memory: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(memory: *mut c_void) -> i32;
    fn GlobalFree(memory: *mut c_void) -> *mut c_void;
}

/// Puts a picture on the clipboard: as it is for programs that know PNG, and as plain pixels for the rest.
pub fn copy_picture(png: &[u8]) -> bool {
    const CF_DIB: u32 = 8;
    let Some(pixels) = dib(png) else { return false };
    unsafe {
        // The clipboard wants an owner. This window is never on screen.
        let Ok(owner) = CreateWindowExW(Default::default(), w!("STATIC"), None, Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
            else { return false };
        // Another program may be using the clipboard for a moment.
        let open = (0..10).any(|n| {
            if n > 0 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            OpenClipboard(Some(owner)).is_ok()
        });
        let mut done = false;
        if open {
            if EmptyClipboard().is_ok() {
                let kind = RegisterClipboardFormatW(w!("PNG"));
                // The first one counts most to programs that take what they find.
                let first = kind != 0 && put(kind, png);
                done = put(CF_DIB, &pixels) || first;
            }
            let _ = CloseClipboard();
        }
        let _ = DestroyWindow(owner);
        done
    }
}

unsafe fn put(format: u32, data: &[u8]) -> bool {
    const MOVEABLE: u32 = 2;
    let memory = GlobalAlloc(MOVEABLE, data.len());
    if memory.is_null() {
        return false;
    }
    let at = GlobalLock(memory);
    if !at.is_null() {
        ptr::copy_nonoverlapping(data.as_ptr(), at as *mut u8, data.len());
        GlobalUnlock(memory);
        // From here on it belongs to the clipboard.
        if SetClipboardData(format, Some(HANDLE(memory))).is_ok() {
            return true;
        }
    }
    GlobalFree(memory);
    false
}

/// The picture as the plain pixels every program understands: a header, then rows from the bottom up.
fn dib(png: &[u8]) -> Option<Vec<u8>> {
    const RGB24: i32 = 0x21808;
    const READ: u32 = 1;
    struct Image(*mut GpBitmap);
    impl Drop for Image {
        fn drop(&mut self) {
            unsafe { GdipDisposeImage(self.0 as _) };
        }
    }
    ui::start_gdiplus();
    unsafe {
        let stream = SHCreateMemStream(Some(png))?;
        let mut bmp = ptr::null_mut();
        if GdipCreateBitmapFromStream(&stream, &mut bmp) != GdiPlus::Ok || bmp.is_null() {
            return None;
        }
        let bmp = Image(bmp);
        let (mut w, mut h) = (0, 0);
        GdipGetImageWidth(bmp.0 as _, &mut w);
        GdipGetImageHeight(bmp.0 as _, &mut h);
        let row = (w as usize * 3 + 3) & !3;
        let size = row.checked_mul(h as usize).filter(|s| *s > 0 && *s < 1 << 30)?;
        let mut out = Vec::with_capacity(40 + size);
        for n in [40, w, h, 1 | 24 << 16, 0, size as u32, 0, 0, 0, 0] {
            out.extend(n.to_le_bytes());
        }
        out.resize(40 + size, 0);
        let all = Rect { X: 0, Y: 0, Width: w as i32, Height: h as i32 };
        let mut data = BitmapData::default();
        if GdipBitmapLockBits(bmp.0, &all, READ, RGB24, &mut data) != GdiPlus::Ok {
            return None;
        }
        for y in 0..h as usize {
            let from = (data.Scan0 as *const u8).offset(data.Stride as isize * y as isize);
            ptr::copy_nonoverlapping(from, out[40 + (h as usize - 1 - y) * row..].as_mut_ptr(), w as usize * 3);
        }
        GdipBitmapUnlockBits(bmp.0, &mut data);
        Some(out)
    }
}

/// Shows the page's main video in a small window above everything else, or puts it back. Tells whether it is
/// out there now, or None if there is no such video.
pub fn pop_out(view: &ICoreWebView2, done: impl Fn(Option<bool>) + 'static) {
    // Pages may only do this right after a click, which the user's click in Drakonyx stands in for.
    ask(view, "Runtime.evaluate", json!({ "expression": POP_OUT, "userGesture": true, "awaitPromise": true, "returnByValue": true }),
        move |a| done(a.ok().and_then(|v| match &v["result"]["value"] {
            v if v == true => Some(true),
            v if v == "back" => Some(false),
            _ => None,
        })));
}

/// Whether a video of the page is still in the small window. Frames of other sites can't be asked, nor popped out.
pub fn still_out(view: &ICoreWebView2, done: impl Fn(bool) + 'static) {
    ask(view, "Runtime.evaluate", json!({ "expression": STILL_OUT, "returnByValue": true }),
        move |a| done(a.is_ok_and(|v| v["result"]["value"] == true)));
}

/// Looks where `POP_OUT` does, in frames inside shadow roots as well.
pub const STILL_OUT: &str = "(()=>{const f=r=>!!r.pictureInPictureElement||[...r.querySelectorAll('*')].some(e=>{\
if(e.shadowRoot&&f(e.shadowRoot))return true;if(e.localName!=='iframe'&&e.localName!=='frame')return false;\
try{return!!e.contentDocument&&f(e.contentDocument)}catch{return false}});return f(document)})()";

const POP_OUT: &str = r##"(async()=>{try{
const videos=[],pages=[];
// Frames of other sites can't be looked into and are passed over.
const look=(root,seen)=>{for(const e of root.querySelectorAll('*')){
  if(e.localName==='video')videos.push([e,seen]);
  if(e.shadowRoot)look(e.shadowRoot,seen);
  if(e.localName==='iframe'||e.localName==='frame'){let d=null;try{d=e.contentDocument}catch{}
    if(d){const r=e.getBoundingClientRect();pages.push(d);look(d,seen&&r.width>0&&r.height>0)}}}};
pages.push(document);look(document,true);
for(const d of pages)if(d.pictureInPictureElement){await d.exitPictureInPicture();return"back"}
const best=videos.map(([v,seen])=>{const r=v.getBoundingClientRect();
  return{v,on:!v.paused&&!v.ended&&v.readyState>1,size:seen?r.width*r.height:0}})
  .filter(x=>x.v.readyState>0&&x.v.videoWidth>0).sort((a,b)=>b.on-a.on||b.size-a.size)[0];
if(!best)return false;
best.v.disablePictureInPicture=false;
await Promise.race([best.v.requestPictureInPicture(),new Promise((_,no)=>setTimeout(no,4000))]);
return true}catch{return false}})()"##;

/// Shows only the article of the page, in dark or light colours. Reloading brings the page back;
/// asking again only changes the colours.
pub fn read(view: &ICoreWebView2, dark: bool, done: impl Fn(bool) + 'static) {
    let done = Rc::new(done);
    let answer = done.clone();
    let asked = unsafe {
        view.ExecuteScript(&HSTRING::from(format!("{}({dark})", reader_script())), &ExecuteScriptCompletedHandler::create(Box::new(move |code, json| {
            answer(code.is_ok() && json == "true");
            Ok(())
        })))
    };
    if asked.is_err() {
        done(false);
    }
}

/// A function of whether to be dark, which answers whether there was an article.
pub fn reader_script() -> &'static str {
    READER
}

const READER: &str = r##"(dark=>{try{
const D=document,open=D.querySelector('[data-ember-reading]');
if(open){open.dispatchEvent(new CustomEvent('ember-colours',{detail:dark}));return true}
const body=D.body;
if(!body||body.localName!=='body')return false;

// What the page looks like now decides what counts: hidden parts are left out.
const styles=new Map,style=e=>{let s=styles.get(e);if(!s){const c=getComputedStyle(e);
  styles.set(e,s={inline:/^(inline|contents|ruby)/.test(c.display),shown:c.display!=='none'&&c.visibility!=='hidden'})}return s};
const kids=e=>e.localName==='slot'&&e.assignedNodes().length?e.assignedNodes():(e.shadowRoot||e).childNodes;
const tidy=s=>(s||'').replace(/\s+/g,' ').trim();
const cjk=/[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af]/g;
const size=s=>{s=tidy(s);return s.length+(s.match(cjk)||[]).length};
const text=e=>tidy(e.textContent);
const named=e=>((e.getAttribute('class')||'')+' '+e.id).replace(/([a-z])([A-Z])/g,'$1-$2').toLowerCase();

const DROP=/^(script|style|noscript|template|nav|footer|aside|form|button|input|select|textarea|dialog|object|embed|canvas|svg|map|link|meta|menu|progress|meter)$/;
const ROLE=/^(navigation|complementary|contentinfo|search|dialog|alertdialog|menu|menubar|toolbar|banner)$/;
const NAME=/(^|[\s_-])(ads?|adverts?|advertisement|advertising|adsbygoogle|sponsor(ed|s)?|promos?|promoted|promotion|shar(e|es|ing)|share(bar|tools|buttons)|social|related|recommend(ed|ations?)|newsletters?|subscribe|subscription|sign-?up|comments?|disqus|breadcrumbs?|sidebar|menu|nav|navigation|navbar|navbox|footer|cookies?|consent|popup|modal|toolbar|outbrain|taboola|paywall|pagination|pager|tags|read-?more|read-?next|more-stories|trending|most-popular|author-(bio|box|info)|about-(the-)?author|(entry|post|article)-meta|gutter|lineno|linenos|line-numbers-rows|print-only)([\s_-]|$)/;
// Long discussions can outweigh what they are about, so these go however big they are.
const TALK=/(^|[\s_-])(comments|comment-(list|section|thread|area)|disqus|respond|related|recommendations)([\s_-]|$)/;
const NEVER='[hidden],.sr-only,.visually-hidden,.screen-reader-text,.mw-editsection,.katex-html,.headerlink,.anchor-link,.noprint';
const MORE=/^(related|more (from|on|stories|in|like)|read (more|next|also)|you (may|might)|recommended|share (this|on)|advertisement|sponsored|sign up|subscribe|most (read|popular)|trending|up next|follow us)\b/i;
const FILLER=/^(advertisement|advert|ad|sponsored|read more|share|share this( article| story)?|(story|article) continues below( advertisement)?|skip (ad|advertisement|to content)|loading\W*|copy( link)?|print|save)$/i;

// A part that holds much of the page's writing is kept whatever it is called: whole pages sit
// in forms, or in boxes named after the sidebar next to them.
const prose=e=>{let n=0;for(const p of e.querySelectorAll('p'))n+=p.textContent.length;return n};
const everything=prose(body);
const big=e=>{const n=prose(e);return n>400&&n>everything*.4||!!e.querySelector('main,h1+p,[itemprop~="articleBody"]')};
const judged=new Map;
const junk=e=>{let j=judged.get(e);if(j===undefined)judged.set(e,j=judge(e));return j};
const judge=e=>{const t=e.localName;
  if(e.matches(NEVER))return true;
  if(e.closest('pre,code,math'))return /^(button|script|style|svg)$/.test(t)||/(^|[\s_-])(gutter|linenos?|line-numbers-rows)([\s_-]|$)/.test(named(e));
  if(t==='footer'&&e.closest('blockquote'))return false;
  if(t==='form'||t==='aside')return !big(e);
  if(DROP.test(t))return true;
  if(t==='main')return false;
  if(t==='header'&&!e.closest('article,main,[role=main]'))return !big(e);
  if(ROLE.test(e.getAttribute('role')||''))return !big(e);
  if(style(e).inline)return false;
  // Names that say what is near, allowed or written about don't say what this is.
  const n=named(e).replace(/(^|\s)((has|with|no|tag|category|topic)-|comments?-(open|closed))\S*/g,' ');
  if(TALK.test(n)&&!e.querySelector('main,h1,[itemprop~="articleBody"]')&&!/^(main|article)$/.test(t))return true;
  if(NAME.test(n))return !big(e);
  if(/^(div|section|ul)$/.test(t)){const h=e.firstElementChild;
    if(h&&(/^h[1-6]$/.test(h.localName)||e.children.length>1&&h.children.length<2)&&size(h.textContent)<60&&MORE.test(text(h)))return !big(e)}
  return false};

// Weighs the writing in each part. Long paragraphs count for more, so that a dozen teasers don't
// outweigh the article. Per part: loose text, how much of it is links, weight, characters, paragraphs.
const weights=new Map,none=[0,0,0,0,0];
const weigh=(e,link)=>{let t=0,l=0,w=0,g=0,b=0;
  for(const k of kids(e)){
    if(k.nodeType===3){const n=size(k.data);t+=n;if(link)l+=n}
    else if(k.nodeType===1&&style(k).shown&&!junk(k)){const r=weigh(k,link||k.localName==='a');
      w+=r[2];g+=r[3];b+=r[4];if(style(k).inline){t+=r[0];l+=r[1]}}}
  if(!style(e).inline){if(t>=40&&l<t*.5){w+=t*Math.min(t/120,1.5);g+=t;b++}t=l=0}
  const r=[t,l,w,g,b];weights.set(e,r);return r};
weigh(body,false);
const of=e=>weights.get(e)||none;

// Goes down for as long as one part holds nearly all of it, then out again to the whole article.
const ARTICLE='article,[role=article],[itemprop~="articleBody"],[itemtype*="Article"],[itemtype*="BlogPosting"],main,[role=main]';
let from=body;
for(;;){let best=null;
  for(const k of kids(from))if(k.nodeType===1&&of(k)[2]>(best?of(best)[2]:0))best=k;
  if(!best||style(best).inline&&best.localName.indexOf('-')<0||/^(p|pre|ul|ol|li|dl|blockquote|figure|h[1-6])$/.test(best.localName))break;
  if(of(best)[2]<of(from)[2]*(best.matches(ARTICLE)?.6:.8))break;
  from=best}
if(!from.matches('article,main'))for(let p=from.parentElement;p&&p!==body;p=p.parentElement)
  if(p.matches(ARTICLE)&&!p.matches('[itemprop~="articleBody"]')){if(of(p)[2]<=of(from)[2]*1.35)from=p;break}
const [,,,chars,paragraphs]=of(from);
if(chars<400||paragraphs<2&&chars<600)return false;
// Front pages and search results are headlines that lead elsewhere.
const here=location.pathname+location.search;
const away=a=>!!a&&!!a.href&&typeof a.href==='string'&&(a.origin!==location.origin||a.pathname+a.search!==here);
const leads=[...from.querySelectorAll('h1,h2,h3,h4')].filter(h=>away(h.querySelector('a[href]')||h.closest('a[href]'))).length;
if(leads>2&&leads*2>=paragraphs)return false;

// Who wrote it, where and when.
const meta=(...names)=>{for(const n of names){const m=D.querySelector(`meta[property="${n}"],meta[name="${n}"],meta[itemprop="${n}"]`);
  const c=tidy(m&&m.content);if(c)return c}return''};
let facts={};
for(const s of D.querySelectorAll('script[type="application/ld+json"]'))try{
  const find=o=>{if(!o||typeof o!=='object')return null;if(o.headline||o.articleBody)return o;
    for(const k of Array.isArray(o)?o:Array.isArray(o['@graph'])?o['@graph']:[]){const f=find(k);if(f)return f}return null};
  const f=find(JSON.parse(s.textContent));if(f){facts=f;break}}catch{}
const plain=s=>typeof s==='string'?tidy(s):'';
const same=(a,b)=>{const f=s=>s.toLowerCase().replace(/[^\p{L}\p{N}]+/gu,'');return f(a)===f(b)&&!!f(a)};
const site=meta('og:site_name','application-name')||location.hostname.replace(/^www\./,'');
const heads=[...D.querySelectorAll('h1')].filter(h=>style(h).shown&&text(h).length>3&&text(h).length<300);
const inside=heads.filter(h=>from.contains(h)),before=heads.filter(h=>h.compareDocumentPosition(from)&4);
let title=inside.length?text(inside[0]):'';
const announced=meta('og:title','twitter:title')||plain(facts.headline);
if(!title){const h=before.filter(h=>!same(text(h),site)).pop();title=h?text(h):''}
if(!title)title=announced||tidy(D.title).replace(/\s+[|\u2013\u2014\u00b7-]\s+[^|\u2013\u2014\u00b7]{2,40}$/,'')||site;
const WRITER='[rel~="author"],[itemprop~="author"] [itemprop~="name"],[itemprop~="author"],[class*="byline" i],[class~="author" i],[class*="author-name" i]';
const person=s=>{s=tidy(s).replace(/^(written |posted |published )?by[\s:]+/i,'');return s.length>1&&s.length<90&&!/^https?:|^@/.test(s)?s:''};
const people=[].concat(facts.author||[]).map(a=>person(plain(a&&a.name||a))).filter(Boolean).slice(0,4).join(', ');
let writer=people||person(meta('author','article:author','dc.creator'));
if(!writer)for(const e of[...from.querySelectorAll(WRITER),...(from.parentElement||body).querySelectorAll(WRITER)])
  if(style(e).shown&&!e.closest('.comment,.comments,#comments,[class*="comment-" i],[class~="related" i]')&&(writer=person(e.innerText)))break;
if(same(writer,site))writer='';
let when='';
const timed=from.querySelector('time[datetime]'),stamp=plain(facts.datePublished)||meta('article:published_time','datePublished','date')||(timed?timed.dateTime:'');
if(/^\d{4}-\d\d/.test(stamp)){const d=new Date(stamp);
  if(!isNaN(d))when=d.toLocaleDateString(undefined,{day:'numeric',month:'long',year:'numeric',...(stamp.length<11?{timeZone:'UTC'}:{})})}

const make=(tag,name,words)=>{const e=D.createElement(tag);if(name)e.className=name;if(words)e.textContent=words;return e};
const web=(u,kinds)=>{try{const x=new URL(u,D.baseURI);
  return kinds.test(x.protocol)||x.protocol==='file:'&&location.protocol==='file:'?x.href:''}catch{return''}};
const LINK=/^(https?|mailto|tel):$/,PICTURE=/^(https?|blob):$/;

// Many pages load pictures late and keep the real address elsewhere until then.
const EMPTY=/(^|[\/_.-])(placeholder|blank|spacer|transparent|1x1|pixel|loading|lazy(load)?|grey|gray)([\/_.-]|$)/i;
const real=u=>{u=tidy(u);if(!u)return'';if(/^data:/i.test(u))return /^data:image\//i.test(u)&&u.length>2000?u:'';return EMPTY.test(u)?'':web(u,PICTURE)};
// The smallest one that is still sharp in the column on a screen with small pixels.
const pick=set=>{const all=[];for(const m of(set||'').matchAll(/([^\s,]\S*[^\s,])(?:\s+([\d.]+)([wx]))?\s*(?:,|$)/g)){
    const u=real(m[1]);if(u)all.push([u,m[2]?m[3]==='x'?m[2]*700:+m[2]:700])}
  all.sort((a,b)=>a[1]-b[1]);const f=all.find(x=>x[1]>=1360)||all[all.length-1];return f?f[0]:''};
const LATE=['data-src','data-original','data-lazy-src','data-lazy','data-original-src','data-hi-res-src','data-full-src','data-url','data-image'];
const address=i=>{
  if(i.naturalWidth>40){const u=real(i.currentSrc);if(u)return u}
  const list=[i,...(i.parentElement&&i.parentElement.localName==='picture'?i.parentElement.querySelectorAll('source'):[])];
  for(const e of list)for(const n of['data-srcset','data-lazy-srcset','srcset']){const u=pick(e.getAttribute(n));if(u)return u}
  for(const n of LATE){const u=real(i.getAttribute(n));if(u)return u}
  const u=real(i.getAttribute('src'));if(u)return u;
  const box=i.closest('picture')||i;
  for(const e of[box.nextElementSibling,box.previousElementSibling])if(e&&e.localName==='noscript'){
    const m=/<img[^>]*?\ssrc\s*=\s*["']?([^"'\s>]+)/i.exec(e.textContent);if(m)return real(m[1].replace(/&amp;/g,'&'))}
  return''};
const used=new Set;
const picture=i=>{
  const u=address(i);if(!u)return null;
  // The size of a stand-in says nothing about the picture that is to come.
  const here=i.naturalWidth>0&&real(i.currentSrc)===u,r=here?i.getBoundingClientRect():{};
  const w=+i.getAttribute('width')||r.width||(here?i.naturalWidth:0),h=+i.getAttribute('height')||r.height||(here?i.naturalHeight:0);
  // Little ones belong to the line they are in, if any. Dots and counters belong nowhere.
  const little=w>0&&h>0&&w<=48&&h<=48&&!/%/.test(i.getAttribute('width')||'');
  if(little&&(w<8||h<8||!style(i).inline||!text(i.parentElement)))return null;
  if(!little&&used.has(u))return null;
  used.add(u);
  const p=make('img',little?'little':'');
  if(i.referrerPolicy)p.referrerPolicy=i.referrerPolicy;
  if(i.crossOrigin!==null)p.crossOrigin=i.crossOrigin;
  p.alt=i.alt||'';p.decoding='async';
  if(!little&&i.naturalWidth>40){p.width=i.naturalWidth;p.height=i.naturalHeight}
  p.addEventListener('error',()=>{const f=p.closest('figure');p.remove();if(f&&!f.querySelector('img'))f.remove()});
  p.src=u;return p};

// Players are left out, with a link in their place.
const player=(u,words)=>{let at=web(u,/^https?:$/);if(!at)return null;
  const x=new URL(at),h=x.hostname.replace(/^www\./,'');let m;
  if(/(^|\.)youtube(-nocookie)?\.com$/.test(h)&&(m=/^\/embed\/([\w-]{6,})/.exec(x.pathname))&&m[1]!=='videoseries')at='https://www.youtube.com/watch?v='+m[1];
  else if(h==='player.vimeo.com'&&(m=/^\/video\/(\d+)/.exec(x.pathname)))at='https://vimeo.com/'+m[1];
  else if(/(^|\.)dailymotion\.com$/.test(h)&&(m=/([a-z0-9]+)$/i.exec(x.searchParams.get('video')||x.pathname)))at='https://www.dailymotion.com/video/'+m[1];
  else if(h==='platform.twitter.com'&&(m=/^\d+$/.exec(x.searchParams.get('id')||''))){at='https://x.com/i/status/'+m[0];words='Post on X'}
  else if(!words&&!/(video|player|embed|\.mp4|\.webm|\.mp3)/i.test(x.pathname)||/(^|\.)(doubleclick|googlesyndication|google|facebook)\./.test(h))return null;
  const p=make('p','player'),a=make('a','',words==='Post on X'?words:'\u25b6  '+(tidy(words).slice(0,120)||'Watch the video'));
  a.href=at;p.append(a,make('span','',new URL(at).hostname.replace(/^www\./,'')));return p};

const KEEP=/^(p|h[1-6]|ul|ol|li|dl|dt|dd|blockquote|pre|code|kbd|samp|var|em|i|strong|b|u|s|del|ins|sub|sup|small|mark|a|figure|figcaption|table|thead|tbody|tfoot|tr|th|td|caption|br|hr|q|cite|abbr|time|details|summary|ruby|rt|rp)$/;
const ATTRS={ol:['start','type','reversed'],li:['value'],td:['colspan','rowspan'],th:['colspan','rowspan','scope'],abbr:['title'],time:['datetime'],details:['open']};
const SOURCES=/(^|[\s_-])(references?|reflist|footnotes?|citations?|bibliography|endnotes?|sources)([\s_-]|$)/;
const cited=e=>{for(;e&&e!==from.parentElement;e=e.parentElement)if(SOURCES.test(named(e)))return true;return false};
// Boxes of links to other pages, whatever they are called.
const links=e=>{if(!/^(ul|ol|div|section|table|dl)$/.test(e.localName)||e===from)return false;
  const all=[...e.querySelectorAll('a[href]')].filter(a=>!a.parentElement.closest('a'));if(all.length<3)return false;
  let n=0;for(const a of all)n+=text(a).length;return n>text(e).length*.7&&!cited(e)};
const layout=e=>/^(presentation|none)$/.test(e.getAttribute('role')||'')||!!e.querySelector('table,pre')||![...e.rows].some(r=>r.cells.length>1);
const holds=e=>!!tidy(e.textContent)||!!e.querySelector('img,hr');

const copy=(e,to,pre)=>{for(const k of kids(e)){
  if(k.nodeType===3){to.append(k.data);continue}
  if(k.nodeType!==1||!style(k).shown)continue;
  const t=k.localName;
  if(t==='br'){to.append(pre?'\n':make('br'));continue}
  if(t==='img'){const p=picture(k);if(p)to.append(p);continue}
  if(t==='video'||t==='audio'){
    const s=k.currentSrc||k.src||(k.querySelector('source')||{}).src||'',still=real(k.poster),words=k.title||k.getAttribute('aria-label')||(t==='audio'?'Listen':'Watch the video');
    if(still&&!used.has(still)){used.add(still);const p=make('img');p.alt='';p.src=still;to.append(p)}
    const p=/^blob:/.test(s)?null:player(s,words);if(p)to.append(p);continue}
  if(t==='iframe'){const p=player(k.getAttribute('data-src')||k.src,k.title);if(p)to.append(p);continue}
  if(t==='lite-youtube'||t==='youtube-video'){const p=player('https://www.youtube.com/embed/'+k.getAttribute('videoid'),k.getAttribute('playlabel'));if(p)to.append(p);continue}
  if(t==='math'){const m=k.cloneNode(true);
    for(const x of[m,...m.querySelectorAll('*')])for(const a of[...x.attributes])if(/^on|href$|^style$/i.test(a.name))x.removeAttribute(a.name);
    for(const x of m.querySelectorAll('annotation-xml,script,style'))x.remove();
    to.append(m);continue}
  if(junk(k))continue;
  if(!pre){
    if(links(k))continue;
    const loose=!style(k).inline&&!k.querySelector('img,picture,video,iframe'),s=loose&&k.childElementCount<9?text(k):'';
    if(s&&s.length<140){
      if(FILLER.test(s))continue;
      if(writer&&k.matches(WRITER)&&!/^h[1-6]$/.test(t))continue;
      if(when&&s.length<70&&(k.querySelector('time')||t==='time')&&!/^(li|td|dd)$/.test(t)&&!k.closest('table,li'))continue}
    if(/^h[1-6]$/.test(t)&&(same(text(k),title)||t==='h1'&&same(text(k),announced)))continue;
    // A teaser: one link around a headline.
    if(t==='a'&&away(k)&&k.querySelector('h1,h2,h3,h4,h5,h6'))continue}
  if(KEEP.test(t)&&!(t==='table'&&layout(k))&&!(/^(thead|tbody|tfoot|tr|td|th|caption)$/.test(t)&&!/^(table|thead|tbody|tfoot|tr)$/.test(to.localName))){
    let n=make(t==='h1'?'h2':t);
    for(const a of['id','lang','dir',...(ATTRS[t]||[])])if(k.hasAttribute(a))n.setAttribute(a,k.getAttribute(a));
    if(t==='a'){const u=web(k.getAttribute('href')||'',LINK);
      if(k.hasAttribute('href')&&u)n.href=u;else{n=make('span');if(k.id)n.id=k.id}}
    copy(k,n,pre||t==='pre');
    if(!holds(n)&&!/^(hr|td|th)$/.test(t)){if(n.id&&/^(a|span)$/.test(t))to.append(n);continue}
    if(t==='table'){const b=make('div','wide');b.append(n);to.append(b)}else to.append(n);
    continue}
  if(style(k).inline){
    // Slanted and heavy words are often only so by the page's own design.
    copy(k,to,pre);continue}
  if(pre){copy(k,to,pre);if(!/\n$/.test(to.textContent))to.append('\n');continue}
  // Boxes only matter if they hold loose words; then they are paragraphs in all but name.
  let loose=false;for(const x of kids(k))if(x.nodeType===3?x.data.trim():x.nodeType===1&&style(x).inline&&!junk(x)&&text(x)){loose=true;break}
  if(!loose){copy(k,to,pre);continue}
  const n=make('div','para');if(k.id)n.id=k.id;copy(k,n,pre);if(holds(n))to.append(n)}};
const page=make('article');copy(from,page,false);
// Headings left with nothing under them, because it was dropped.
const level=e=>/^H[1-6]$/.test(e.tagName)?+e.tagName[1]:0;
for(let e=page.lastElementChild;e;){const up=e.previousElementSibling,next=e.nextElementSibling;
  if(e.tagName==='HR'&&(!up||!next)||level(e)&&(!next||level(next)&&level(next)<level(e)))e.remove();e=up}
const words=tidy(page.textContent);
if(size(words)<350)return false;
const wide=(words.match(cjk)||[]).length,minutes=Math.max(1,Math.round((words.replace(cjk,' ').split(/\s+/).filter(Boolean).length/230)+wide/450));

const top=make('header');top.append(make('div','site',site),make('h1','',title));
const facts2=make('div','facts');
for(const s of[writer&&'By '+writer,when,minutes+' min read'])if(s)facts2.append(make('span','',s));
top.append(facts2);
const column=make('div','column');column.append(top,page);
column.lang=D.documentElement.lang||'';column.dir=getComputedStyle(from).direction;

const colours=d=>d?{back:'#17181c',ink:'#dcdde1',strong:'#f3f3f5',dim:'#9a9ea8',line:'#33363e',box:'#202228',accent:'#2fe39b',mark:'#1d4a3a',scheme:'only dark'}
  :{back:'#f7f1e5',ink:'#35302a',strong:'#1f1b17',dim:'#786e61',line:'#ddd2bf',box:'#eee5d4',accent:'#b0440f',mark:'#fbd9a5',scheme:'only light'};
const outer=c=>`:root:root:root:root{all:initial!important;display:block!important;background:${c.back}!important;color-scheme:${c.scheme}!important;scrollbar-gutter:auto!important}
:root:root:root:root>body{all:initial!important;display:block!important;background:${c.back}!important}
:root:root:root:root>:not(head,body),:root:root:root:root>body>:not([data-ember-reading]){display:none!important}
:root:root:root:root::before,:root:root:root:root::after,:root:root:root:root>body::before,:root:root:root:root>body::after{content:none!important}
:root:root:root:root>body>[data-ember-reading]{all:initial!important;display:block!important}`;
const inner=c=>`:host{color-scheme:${c.scheme}}
*{box-sizing:border-box}
.column{max-width:43rem;margin:0 auto;padding:4.5rem 1.5rem 7rem;color:${c.ink};background:${c.back};font:400 19px/1.68 'Sitka Text',Charter,Georgia,Cambria,serif;overflow-wrap:break-word;text-rendering:optimizeLegibility;font-kerning:normal}
header{margin:0 0 2.4rem;padding:0 0 1.5rem;border-bottom:1px solid ${c.line}}
.site,.facts,h1,h2,h3,h4,h5,h6,figcaption,.wide,.player,summary{font-family:'Segoe UI Variable Text','Segoe UI',system-ui,sans-serif}
.site{color:${c.accent};font-size:14px;font-weight:600;line-height:1.4;margin-bottom:.9rem}
h1,h2,h3,h4,h5,h6{color:${c.strong};text-wrap:balance}
h1{font:650 38px/1.18 'Segoe UI Variable Display','Segoe UI',system-ui,sans-serif;letter-spacing:-.018em;margin:0 0 1.1rem}
.facts{color:${c.dim};font-size:15px;line-height:1.5}
.facts span+span::before{content:'\\00b7';margin:0 .55em}
h2{font-size:26px;line-height:1.28;font-weight:650;letter-spacing:-.01em;margin:2.6rem 0 .8rem}
h3{font-size:21.5px;line-height:1.35;font-weight:650;margin:2.1rem 0 .6rem}
h4,h5,h6{font-size:18px;line-height:1.4;font-weight:650;margin:1.8rem 0 .5rem}
h2+h3,h3+h4{margin-top:1.2rem}
p,.para{margin:0 0 1.3rem;text-wrap:pretty}
article>:first-child{margin-top:0}article>:last-child{margin-bottom:0}
a{color:${c.accent};text-decoration:underline;text-decoration-thickness:1px;text-underline-offset:.18em;text-decoration-color:color-mix(in srgb,${c.accent} 45%,transparent)}
a:hover{text-decoration-color:currentColor}a:focus-visible{outline:2px solid ${c.accent};outline-offset:2px;border-radius:2px}
strong,b{font-weight:700;color:${c.strong}}
img{display:block;max-width:100%;height:auto;margin:2rem auto;border-radius:6px}
img.little{display:inline;height:1.2em;width:auto;margin:0 .1em;vertical-align:-.2em;border-radius:0}
figure{margin:2.2rem 0}figure img{margin:0 auto}figure img+img{margin-top:.8rem}
figcaption{color:${c.dim};font-size:14.5px;line-height:1.5;margin-top:.75rem}figcaption p,figcaption .para{margin:0}
ul,ol{margin:0 0 1.3rem;padding-inline-start:1.6rem}li{margin:.4rem 0;padding-inline-start:.2rem}li::marker{color:${c.dim}}li p,li .para{margin:0 0 .5rem}li>ul,li>ol{margin:.3rem 0}
dl{margin:0 0 1.3rem}dt{font-weight:700;color:${c.strong}}dd{margin:.1rem 0 .8rem 1.4rem}
blockquote{margin:1.8rem 0;padding:.1rem 0 .1rem 1.3rem;border-inline-start:3px solid ${c.accent};font-style:italic}
blockquote>:last-child{margin-bottom:0}blockquote cite,blockquote em{font-style:normal}
code,kbd,samp,pre{font-family:'Cascadia Code','Cascadia Mono',Consolas,monospace;font-size:.82em}
code,kbd,samp{background:${c.box};padding:.14em .36em;border-radius:4px;overflow-wrap:anywhere}
pre{background:${c.box};border:1px solid ${c.line};padding:1rem 1.15rem;border-radius:8px;font-size:15px;line-height:1.55;overflow-x:auto;white-space:pre;margin:1.6rem 0;tab-size:4}
pre code,pre kbd,pre samp{background:none;padding:0;font-size:inherit;overflow-wrap:normal}
.wide{overflow-x:auto;margin:1.8rem 0;font-size:15.5px;line-height:1.5}
table{border-collapse:collapse;min-width:100%;color:inherit;font-size:inherit}
th,td{text-align:start;vertical-align:top;padding:.6rem .9rem .6rem 0;border-bottom:1px solid ${c.line}}th{color:${c.strong};font-weight:600}td>:last-child{margin-bottom:0}
caption{color:${c.dim};text-align:start;padding-bottom:.5rem}td img,th img{margin:.2rem 0}
.player{display:flex;flex-wrap:wrap;gap:.2rem .8rem;justify-content:space-between;background:${c.box};border-radius:8px;padding:.85rem 1.1rem;font-size:16px;line-height:1.5}
.player a{text-decoration:none;font-weight:600}.player a:hover{text-decoration:underline}.player span{color:${c.dim}}
hr{border:0;border-top:1px solid ${c.line};margin:2.6rem auto;width:40%}
sup,sub{font-size:.7em;line-height:0}small{font-size:.86em}mark{background:${c.mark};color:inherit;padding:0 .15em;border-radius:2px}
::selection{background:color-mix(in srgb,${c.accent} 35%,transparent)}
@media(max-width:600px){.column{padding:2rem 1.15rem 4rem;font-size:18px}h1{font-size:30px}h2{font-size:23px}}
@media print{.column{padding:0;max-width:none}}`;
// Made as objects, not text in the page: a page's rules against foreign code don't reach these.
const outside=new CSSStyleSheet,within=new CSSStyleSheet;
const paint=d=>{const c=colours(d);outside.replaceSync(outer(c));within.replaceSync(inner(c))};
paint(!!dark);
const host=make('div');host.setAttribute('data-ember-reading','');
host.addEventListener('ember-colours',e=>paint(!!e.detail));
const root=host.attachShadow({mode:'closed'});root.adoptedStyleSheets=[within];root.append(column);
// The page's own scripts still run, and shouldn't get to forbid copying or catch clicks.
for(const n of['click','auxclick','dblclick','mousedown','mouseup','contextmenu','copy','cut','selectstart','dragstart','keydown','keyup','keypress','touchstart','touchmove','wheel'])
  root.addEventListener(n,e=>e.stopPropagation(),{passive:true});
root.addEventListener('click',e=>{const a=e.target.closest&&e.target.closest('a[href]');
  if(!a||!a.hash||away(a))return;
  let id=a.hash.slice(1);try{id=decodeURIComponent(id)}catch{}
  const to=root.getElementById(id);e.preventDefault();if(to)to.scrollIntoView({block:'start'})});

// Videos play on after they leave the page, so they are stopped and kept so.
const hush=r=>{for(const e of r.querySelectorAll('*')){
  if(e.localName==='video'||e.localName==='audio'){const stop=()=>{try{e.muted=true;e.pause()}catch{}};e.autoplay=false;stop();e.addEventListener('play',stop)}
  if(e.shadowRoot)hush(e.shadowRoot)}};
hush(D);
const fresh=make('body');fresh.append(host);
for(const e of D.querySelectorAll('style,link[rel~="stylesheet" i]'))e.remove();
for(const a of[...D.documentElement.attributes])if(a.name!=='lang'&&a.name!=='dir')D.documentElement.removeAttribute(a.name);
D.adoptedStyleSheets=[outside];
body.replaceWith(fresh);
scrollTo({top:0,left:0,behavior:'instant'});
return true}catch{return false}})"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_are_safe() {
        assert_eq!(safe_name("  A/B: \"what?\" <now>|*\\ \n\t end. . "), "A B what now end");
        assert_eq!(safe_name("..\\..\\Windows"), "Windows");
        assert_eq!(safe_name("photo\u{202e}gnp.exe"), "photo gnp.exe");
        assert_eq!(safe_name("???"), "");
        assert_eq!(safe_name(&"é漢😀".repeat(100)).chars().count(), 80);
    }

    #[test]
    fn never_overwrites() {
        let dir = std::env::current_exe().unwrap().with_file_name(format!("pictures-{}", std::process::id()));
        let names: Vec<_> = [&b"one"[..], b"two"].iter().map(|p| save_in(&dir, "2026-01-02 03.04.05", p, "CON: a?").unwrap()).collect();
        assert_eq!(names[0].file_name().unwrap(), "2026-01-02 03.04.05 CON a.png");
        assert_eq!(names[1].file_name().unwrap(), "2026-01-02 03.04.05 CON a (2).png");
        assert_eq!(std::fs::read(&names[0]).unwrap(), b"one");
        assert_eq!(save_in(&dir, "x", b"", "").unwrap().file_name().unwrap(), "x.png");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn whole_pages_stay_in_bounds() {
        let m = json!({ "cssContentSize": { "width": 1000, "height": 90000 }, "layoutViewport": { "clientWidth": 1500 }, "cssLayoutViewport": { "clientWidth": 1000 } });
        assert_eq!(whole(&m)["clip"], json!({ "x": 0, "y": 0, "width": 1000.0, "height": 10666.0, "scale": 1 }));
        assert_eq!(whole(&json!({})), json!({ "format": "png" }));
    }

    #[test]
    fn makes_plain_pixels() {
        let d = dib(&ui::test_png(5, 0xff102030)).unwrap();
        // Rows are filled up to a multiple of four bytes.
        assert_eq!(d.len(), 40 + 16 * 5);
        assert_eq!((d[4], d[8], d[14]), (5, 5, 24));
        assert_eq!(&d[40..43], &[0x30, 0x20, 0x10]);
        assert_eq!(&d[40 + 16 * 4 + 12..], &[0x30, 0x20, 0x10, 0]);
        assert!(dib(b"junk").is_none());
    }

    // Each window station has a clipboard of its own, so the user's is left alone.
    #[link(name = "user32")]
    extern "system" {
        fn CreateWindowStationW(name: *const u16, flags: u32, access: u32, security: *const c_void) -> *mut c_void;
        fn SetProcessWindowStation(station: *mut c_void) -> i32;
        fn CreateDesktopW(name: *const u16, a: *const u16, b: *const c_void, flags: u32, access: u32, security: *const c_void) -> *mut c_void;
        fn SetThreadDesktop(desktop: *mut c_void) -> i32;
    }

    /// Runs only in the process that the next test starts for it.
    #[test]
    fn copies_in_private() {
        if std::env::var_os("EMBER_CLIPBOARD").is_none() {
            return;
        }
        const ALL: u32 = 0x1000_0000;
        unsafe {
            let station = CreateWindowStationW(ptr::null(), 0, ALL, ptr::null());
            assert!(!station.is_null() && SetProcessWindowStation(station) != 0);
            let desktop = CreateDesktopW(w!("ember").0, ptr::null(), ptr::null(), 0, ALL, ptr::null());
            assert!(!desktop.is_null() && SetThreadDesktop(desktop) != 0);
            // Windows may hand out the same station again, so each run copies something else.
            let png = ui::test_png(5, 0xff00_0000 | std::process::id());
            assert!(copy_picture(&png));
            let own = CreateWindowExW(Default::default(), w!("STATIC"), None, Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).unwrap();
            OpenClipboard(Some(own)).unwrap();
            for (kind, wanted) in [(RegisterClipboardFormatW(w!("PNG")), png.clone()), (8, dib(&png).unwrap())] {
                let at = GlobalLock(GetClipboardData(kind).unwrap().0) as *const u8;
                assert_eq!(std::slice::from_raw_parts(at, wanted.len()), wanted);
            }
            CloseClipboard().unwrap();
        }
        println!("copied");
    }

    #[test]
    fn copies_pictures() {
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tools::tests::copies_in_private", "--nocapture"]).env("EMBER_CLIPBOARD", "1").output().unwrap();
        assert!(String::from_utf8_lossy(&run.stdout).contains("copied"), "{}", String::from_utf8_lossy(&run.stderr));
    }

    /// Runs the scripts on made-up pages in a hidden Edge. Set EMBER_PICTURE to a folder to see them.
    #[test]
    fn scripts_work_in_a_browser() {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/test-pages.mjs");
        let dir = std::env::current_exe().unwrap().with_file_name(format!("pages-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("reader.js"), reader_script()).unwrap();
        std::fs::write(dir.join("pop-out.js"), POP_OUT).unwrap();
        let run = std::process::Command::new("node").arg(&script).arg(&dir).output();
        let _ = std::fs::remove_dir_all(&dir);
        match run {
            Ok(run) => {
                let said = String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
                println!("{said}");
                assert!(run.status.success(), "{said}");
            }
            Err(_) => println!("skipped: this needs node"),
        }
    }
}
