//! What the engine is told of extensions: their files made ready for it, loading them, messages from them, and the
//! page in a pop-up. app/plugins.rs decides what happens when.

use crate::{address, crx, app::{post, News, Ev}, security::Guard, tools, web::{string, Live}};
use serde_json::{json, Map, Value};
use std::{collections::{BTreeMap, BTreeSet}, fs, io, path::Path, rc::Rc, time::Instant};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::core::{Interface, Result, BOOL, HSTRING};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::{Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK}, Input::KeyboardAndMouse::*, WindowsAndMessaging::*};

/// The files that Drakonyx adds to its copy of an extension, and the manifest as its maker wrote it.
const WORKER: &str = "ember-worker.js";
const SHIM: &str = "ember-shim.js";
pub const ORIGINAL: &str = "ember-original.json";
const PAGE: &str = "ember-background.html";
/// Which versions the engine has, so that nothing is loaded again without need: the engine tells extensions of that as an update.
const LOADED: &str = "loaded.json";
/// What the user let extensions do beyond what they need to work.
const GRANTED: &str = "granted.json";
/// A service worker that has something to say asks for a window with this address and the extension's key.
/// Websites can read the key if the extension lets them read all its files, so this only makes Drakonyx ask the worker.
const SAYS: &str = "about:blank#ember-";
/// How the name of the developer tools' window begins, in every language.
const TOOLS: &str = "DevTools";
/// How a worker keeps what it has to say, and asks for that window. While the developer tools are open, the engine would send
/// it to theirs, which isn't Drakonyx's, and open a real one. Then it only waits: Drakonyx asks by itself (`tools_open`).
const WIRE: &str = "((c,w,q)=>u=>Object.assign(m=>{q.push([Date.now(),m]);w({windowTypes:['devtools']},a=>{void chrome.runtime.lastError;a?.length||c({url:u},()=>void chrome.runtime.lastError)})},{q}))(chrome.tabs.create.bind(chrome.tabs),chrome.windows.getAll.bind(chrome.windows),[])";

/// A shortcut of an extension.
#[derive(Clone, PartialEq, Debug)]
pub struct Shortcut { pub key: u32, pub ctrl: bool, pub alt: bool, pub shift: bool, pub id: String, pub command: String }

/// What Drakonyx needs to know of one that is ready to be loaded.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Ready {
    /// Only its own files know this, so a message with it is from its service worker.
    pub key: String,
    /// Changes whenever the engine has to load it anew.
    pub stamp: String,
    pub worker: bool,
    /// It may let the user sign in at websites for it.
    pub signs_in: bool,
    /// It gets the page in front only when the user clicks its button.
    pub asks_page: bool,
    /// It may have a side panel, and the page in it unless the extension says otherwise.
    pub side: bool,
    pub panel: Option<String>,
    pub shortcuts: Vec<Shortcut>,
}

#[derive(Clone, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Granted { pub permissions: BTreeSet<String>, pub origins: BTreeSet<String> }

/// The script for extension pages and workers, without its remarks.
fn shim() -> &'static str {
    static JS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    JS.get_or_init(|| include_str!("plugin.js").lines().map(str::trim).filter(|l| !l.starts_with("//") && !l.starts_with("/**")).collect::<Vec<_>>().join("\n"))
}

/// For a page of the extension `id`. `role`: "page" in a tab, "side" in the side panel, or "popup" over the tab with the address `hint`.
pub fn page_script(id: &str, role: &str, hint: &str) -> String {
    format!("if(location.origin==='chrome-extension://{id}'&&!window.emberShim){{Object.defineProperty(window,'emberShim',{{value:1}});{}\
        ((w=>m=>w.postMessage(JSON.stringify(m)))(chrome.webview),'{role}',{})}}", shim(), Value::from(hint))
}

/// For everything of Drakonyx's that pages get: extensions have a right to be left alone.
pub fn not_in_extensions(js: &str) -> String {
    format!("if(location.protocol!=='chrome-extension:'){{{js}\n}}")
}

fn write(file: &Path, text: &str) -> io::Result<()> {
    if fs::read(file).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(());
    }
    let new = file.with_extension("ember-new");
    fs::write(&new, text)?;
    fs::rename(&new, file)
}

fn parse(text: &[u8]) -> Option<Value> {
    serde_json::from_slice(text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(text)).ok()
}

/// Gets an extension's folder ready for the engine: its service worker starts with Drakonyx's script, which gives it tabs.
/// Its own files stay as they are, except the manifest. `held`: the VPN is on, so it may not choose another way out.
pub fn prepare(folder: &Path, id: &str, granted: &Granted, held: bool) -> io::Result<Ready> {
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    let (now, original) = (folder.join("manifest.json"), folder.join(ORIGINAL));
    let text = match fs::read(&original) {
        Ok(t) => t,
        Err(_) => {
            let t = fs::read(&now)?;
            parse(&t).ok_or_else(bad)?;
            fs::write(&original, &t)?;
            t
        }
    };
    let manifest = parse(&text).filter(Value::is_object).ok_or_else(bad)?;
    let (new, worker) = adapt(&manifest, granted, held);
    // The maker chose this name, and what it names is read, and written next to.
    if let Some((place, Some(name))) = &worker {
        let file = format!("{place}{name}");
        if !crx::is_safe(&file) || is_reserved(&file) || !folder.join(&file).is_file() {
            return Err(bad());
        }
    }
    let mut ready = Ready { worker: worker.is_some(), asks_page: asks_page(&new), signs_in: signs_in(&new), side: panel(&new).0, panel: panel(&new).1, shortcuts: shortcuts(&manifest, id), ..Default::default() };
    if let Some((place, theirs)) = &worker {
        let place = folder.join(place);
        let old = fs::read_to_string(place.join(SHIM)).ok().and_then(|s| s.strip_prefix("//").map(|s| s.chars().take(32).collect::<String>()));
        ready.key = old.filter(|k| k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit())).unwrap_or_else(new_key);
        let shim = format!("//{0}\ntry{{{1}\n({WIRE}('{SAYS}{0}'),'worker','')}}catch(e){{console.error(e)}}\n", ready.key, shim());
        write(&place.join(SHIM), &shim)?;
        if is_old(&manifest) {
            if let Some(name) = theirs {
                let page = String::from_utf8_lossy(&fs::read(place.join(name))?).into_owned();
                write(&place.join(PAGE), &format!("<!doctype html><script src=\"{SHIM}\"></script>\n{page}"))?;
            }
        } else {
        let names: Vec<String> = [Some(SHIM.to_string()), theirs.clone()].into_iter().flatten().map(|n| Value::from(format!("./{n}")).to_string()).collect();
        let module = manifest["background"]["type"] == "module";
        write(&place.join(WORKER), &if module { names.iter().map(|n| format!("import {n};\n")).collect() } else { format!("importScripts({});\n", names.join(",")) })?;
        }
    }
    let new = serde_json::to_string_pretty(&new)?;
    write(&now, &new)?;
    let hash = ring::digest::digest(&ring::digest::SHA256, format!("{}{}{WIRE}{new}", folder.display(), shim()).as_bytes());
    ready.stamp = hash.as_ref()[..12].iter().map(|b| format!("{b:02x}")).collect();
    Ok(ready)
}

pub fn new_key() -> String {
    let mut k = [0u8; 16];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut k);
    k.iter().map(|b| format!("{b:02x}")).collect()
}

fn list<'a>(m: &'a Value, name: &str) -> Vec<&'a str> {
    m[name].as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

fn everywhere(pattern: &str) -> bool {
    ["<all_urls>", "*://*/*"].contains(&pattern)
}

/// Version 2, which has a hidden page instead of a service worker, and sites among its permissions.
fn is_old(m: &Value) -> bool {
    m["manifest_version"].as_u64().is_some_and(|v| v < 3)
}

fn asks_page(m: &Value) -> bool {
    list(m, "permissions").contains(&"activeTab") && !["permissions", "host_permissions"].iter().any(|l| list(m, l).iter().any(|p| everywhere(p)))
}

/// Whether it may have a side panel, and which page is in it from the start. Version 2 calls it a sidebar.
fn panel(m: &Value) -> (bool, Option<String>) {
    let path = m["side_panel"]["default_path"].as_str().or(m["sidebar_action"]["default_panel"].as_str()).filter(|p| !p.is_empty());
    (path.is_some() || list(m, "permissions").contains(&"sidePanel"), path.map(String::from))
}

fn signs_in(m: &Value) -> bool {
    list(m, "permissions").contains(&"identity")
}

/// The manifest for the engine, with the folder of the service worker and the name of the extension's own.
fn adapt(manifest: &Value, granted: &Granted, held: bool) -> (Value, Option<(String, Option<String>)>) {
    let mut m = manifest.clone();
    let mut permissions: Vec<String> = list(&m, "permissions").into_iter().map(String::from).collect();
    let mut origins: Vec<String> = list(&m, "host_permissions").into_iter().map(String::from).collect();
    let old = is_old(manifest);
    let may = list(manifest, "optional_permissions");
    let may_sites = if old { may.clone() } else { list(manifest, "optional_host_permissions") };
    permissions.extend(granted.permissions.iter().filter(|p| may.contains(&p.as_str())).cloned());
    origins.extend(granted.origins.iter().filter(|o| covers(&may_sites, o)).cloned());
    if old { permissions.extend(origins) } else { m["host_permissions"] = origins.into() }
    m["permissions"] = permissions.clone().into();
    let page = asks_page(&m);
    if page {
        permissions.push("contextMenus".into()); // see `offer` in plugin.js
    }
    // It would go before the way out that Drakonyx has chosen.
    let loose = |p: &str| REFUSED.contains(&p) || held && p == ROUTE;
    permissions.retain(|p| !loose(p));
    permissions.sort();
    permissions.dedup();
    let left: Vec<&str> = may.into_iter().filter(|p| !permissions.iter().any(|q| q == p) && !loose(p)).collect();
    m["optional_permissions"] = left.into();
    m["permissions"] = permissions.into();
    let needed = page || signs_in(&m); // the worker hears how signing in ended
    if old {
        let own = manifest["background"]["page"].as_str().map(|s| s.trim_start_matches('/').to_string());
        let has = own.is_some() || manifest["background"]["scripts"].is_array();
        if !has && !needed {
            return (m, None);
        }
        let b = &mut m["background"];
        if !b.is_object() {
            *b = json!({});
        }
        b["persistent"] = true.into(); // Drakonyx couldn't wake it for a click
        let (place, name) = match own {
            Some(p) => p.rsplit_once('/').map_or((String::new(), p.clone()), |(a, b)| (format!("{a}/"), b.into())),
            None => {
                let mut all = b["scripts"].as_array().cloned().unwrap_or_default();
                all.insert(0, SHIM.into());
                b["scripts"] = all.into();
                return (m, Some((String::new(), None)));
            }
        };
        b["page"] = format!("{place}{PAGE}").into();
        return (m, Some((place, Some(name))));
    }
    let theirs = manifest["background"]["service_worker"].as_str().map(|s| s.trim_start_matches(['/', '.']).to_string()).filter(|s| !s.is_empty());
    if theirs.is_none() && !needed {
        return (m, None);
    }
    let (place, name) = match &theirs {
        Some(t) => t.rsplit_once('/').map_or((String::new(), Some(t.clone())), |(p, n)| (format!("{p}/"), Some(n.into()))),
        None => (String::new(), None),
    };
    if !m["background"].is_object() {
        m["background"] = Value::Object(Map::new());
    }
    m["background"]["service_worker"] = format!("{place}{WORKER}").into();
    (m, Some((place, name)))
}

/// The permission to choose another way to the internet.
pub const ROUTE: &str = "proxy";

/// Nobody gets these. What an extension sets with "privacy" stays set, and can show the real address in spite of the VPN
/// (blockers ask for it, but do without). "debugger" and "pageCapture" would reach every file of this PC, as unpacked
/// extensions may open them. "management" would switch others on that Drakonyx has switched off.
const REFUSED: [&str; 4] = ["privacy", "debugger", "pageCapture", "management"];

/// Names of files that only Drakonyx may add to an extension.
pub fn is_reserved(name: &str) -> bool {
    let last = name.rsplit('/').next().unwrap_or(name).to_uppercase();
    [WORKER, SHIM, ORIGINAL, PAGE].iter().any(|n| n.to_uppercase() == last)
}

/// Whether the manifest says that the extension may ask for these sites.
fn covers(may: &[&str], origin: &str) -> bool {
    let web = origin.starts_with("http://") || origin.starts_with("https://") || origin.starts_with("*://") || everywhere(origin);
    may.contains(&origin) || web && may.iter().any(|p| everywhere(p)) || origin.starts_with("https://") && may.contains(&"https://*/*") || origin.starts_with("http://") && may.contains(&"http://*/*")
}

/// What of these the extension may ask the user for. `None` if it is something else as well.
pub fn may_ask(folder: &Path, permissions: &[String], origins: &[String]) -> Option<Granted> {
    let m = fs::read(folder.join(ORIGINAL)).ok().and_then(|t| parse(&t))?;
    let (p, o) = (list(&m, "optional_permissions"), list(&m, if is_old(&m) { "optional_permissions" } else { "optional_host_permissions" }));
    let own = |all: &str, x: &String| list(&m, all).contains(&x.as_str());
    let ok = permissions.iter().all(|x| p.contains(&x.as_str()) || own("permissions", x)) && origins.iter().all(|x| covers(&o, x) || own("host_permissions", x));
    ok.then(|| Granted { permissions: permissions.iter().cloned().collect(), origins: origins.iter().cloned().collect() })
}

fn shortcuts(m: &Value, id: &str) -> Vec<Shortcut> {
    let all = m["commands"].as_object();
    all.into_iter().flatten().filter_map(|(command, c)| {
        let keys = c["suggested_key"]["windows"].as_str().or(c["suggested_key"]["default"].as_str()).or(c["suggested_key"].as_str())?;
        let mut s = Shortcut { key: 0, ctrl: false, alt: false, shift: false, id: id.into(), command: command.clone() };
        for part in keys.split('+').map(str::trim) {
            match part {
                "Ctrl" => s.ctrl = true,
                "Alt" => s.alt = true,
                "Shift" => s.shift = true,
                k => s.key = key_code(k)?,
            }
        }
        // Copying and the like stay what they are. Both Ctrl and Alt is what AltGr is.
        let taken = s.ctrl && !s.shift && b"ACVXYZ".contains(&(s.key as u8)) && s.key < 256;
        (s.key != 0 && s.ctrl != s.alt && !taken).then_some(s)
    }).collect()
}

fn key_code(name: &str) -> Option<u32> {
    if let [b @ (b'A'..=b'Z' | b'0'..=b'9')] = name.as_bytes() {
        return Some(*b as u32);
    }
    Some(match name {
        "Comma" => VK_OEM_COMMA, "Period" => VK_OEM_PERIOD, "Home" => VK_HOME, "End" => VK_END, "PageUp" => VK_PRIOR, "PageDown" => VK_NEXT, "Space" => VK_SPACE,
        "Insert" => VK_INSERT, "Delete" => VK_DELETE, "Up" => VK_UP, "Down" => VK_DOWN, "Left" => VK_LEFT, "Right" => VK_RIGHT, _ => return None,
    }.0 as u32)
}

/// The extension that has this shortcut, given what is held down now.
pub fn shortcut(guard: &Guard, key: u32) -> Option<Shortcut> {
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) < 0 };
    let keys = guard.shortcuts.borrow();
    let same = |s: &&Shortcut| s.key == key && s.ctrl == down(VK_CONTROL) && s.alt == down(VK_MENU) && s.shift == down(VK_SHIFT);
    keys.iter().find(same).cloned()
}

// Which are loaded

fn kept<T: serde::de::DeserializeOwned + Default>(dir: &Path, name: &str) -> T {
    fs::read(dir.join("extensions").join(name)).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
}
fn keep(dir: &Path, name: &str, what: &impl serde::Serialize) {
    if let Ok(text) = serde_json::to_string(what) {
        let _ = fs::create_dir_all(dir.join("extensions")).and_then(|_| write(&dir.join("extensions").join(name), &text));
    }
}
pub fn loaded(dir: &Path) -> BTreeMap<String, String> { kept(dir, LOADED) }
pub fn keep_loaded(dir: &Path, all: &BTreeMap<String, String>) { keep(dir, LOADED, all) }
pub fn granted(dir: &Path) -> BTreeMap<String, Granted> { kept(dir, GRANTED) }
pub fn keep_granted(dir: &Path, all: &BTreeMap<String, Granted>) { keep(dir, GRANTED, all) }

/// One that the engine has.
pub struct Found { pub id: String, pub on: bool, item: ICoreWebView2BrowserExtension }

/// What to do about one of them.
#[derive(PartialEq, Debug)]
pub enum Step { Load(String), Turn(String, bool), Remove(String) }

/// How to get from what the engine has, as (id, on), to what is wanted. `had`: the stamps of those that Drakonyx loaded. `ready`: of those whose files are there.
pub fn plan(wanted: &[(String, bool)], has: &[(String, bool)], had: &BTreeMap<String, String>, ready: &BTreeMap<String, String>) -> Vec<Step> {
    let mut steps = vec![];
    for (id, _) in has {
        // The engine has a few of its own, which are left alone.
        if !wanted.iter().any(|e| e.0 == *id) && had.contains_key(id) {
            steps.push(Step::Remove(id.clone()));
        }
    }
    for (id, on) in wanted {
        let now = has.iter().find(|h| h.0 == *id);
        match ready.get(id) {
            Some(stamp) if *on && (now.is_none() || had.get(id) != Some(stamp)) => {
                steps.push(Step::Load(id.clone()));
                if now.is_some_and(|n| !n.1) {
                    steps.push(Step::Turn(id.clone(), true));
                }
            }
            _ => if now.is_some_and(|n| n.1 != *on) { steps.push(Step::Turn(id.clone(), *on)) },
        }
    }
    steps
}

fn profile(view: &ICoreWebView2) -> Result<ICoreWebView2Profile7> {
    unsafe { view.cast::<ICoreWebView2_13>()?.Profile()?.cast() }
}

/// Asks the engine what it has. `News::Has` answers.
pub fn find(view: &ICoreWebView2) -> Result<()> {
    unsafe {
        profile(view)?.GetBrowserExtensions(&ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(|_, list| {
            let (mut all, mut n) = (vec![], 0);
            if let Some(list) = list {
                list.Count(&mut n)?;
                for i in 0..n {
                    let item = list.GetValueAtIndex(i)?;
                    let mut on = BOOL(0);
                    item.IsEnabled(&mut on)?;
                    all.push(Found { id: string(|p| item.Id(p)), on: on.as_bool(), item });
                }
            }
            post(Ev::Plugins(News::Has(all)));
            Ok(())
        })))
    }
}

/// `done` gets the id that the engine gave it.
pub fn load(view: &ICoreWebView2, folder: &Path, done: impl Fn(Option<String>) + 'static) -> Result<()> {
    unsafe {
        profile(view)?.AddBrowserExtension(&HSTRING::from(folder), &ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |code, e| {
            done(code.ok().and(e).map(|e| string(|p| e.Id(p))));
            Ok(())
        })))
    }
}

impl Found {
    pub fn turn(&self, on: bool, done: impl Fn(bool) + 'static) -> Result<()> {
        unsafe { self.item.Enable(on, &BrowserExtensionEnableCompletedHandler::create(Box::new(move |code| { done(code.is_ok()); Ok(()) }))) }
    }
    /// With everything it stored.
    pub fn remove(&self, done: impl Fn(bool) + 'static) -> Result<()> {
        unsafe { self.item.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(move |code| { done(code.is_ok()); Ok(()) }))) }
    }
}

// Messages

/// The extension that sent this from one of its pages. The engine says where it is from, so nobody can pass as another.
pub fn sender(args: &ICoreWebView2WebMessageReceivedEventArgs, guard: &Guard) -> Option<String> {
    let source = string(|p| unsafe { args.Source(p) });
    address::extension(&source).filter(|id| guard.extensions.borrow().contains(*id)).map(String::from)
}

/// Hands on a message from a page of an extension, in this tab. False if it is from a website.
pub fn heard(args: &ICoreWebView2WebMessageReceivedEventArgs, guard: &Guard, tab: Option<u32>) -> bool {
    if !address::is_extension(&string(|p| unsafe { args.Source(p) })) {
        return false;
    }
    if let Some(id) = sender(args, guard) {
        post(Ev::Plugins(News::Says { id, tab, text: string(|p| unsafe { args.TryGetWebMessageAsString(p) }) }));
    }
    true
}

/// The same for a window that isn't one: the service worker has messages, which `view` is to get from it.
pub fn heard_worker(url: &str, guard: &Guard, view: &ICoreWebView2) -> bool {
    let Some(key) = url.strip_prefix(SAYS) else { return false };
    let id = guard.workers.borrow().get(key).cloned();
    if let Some(id) = &id {
        collect(view, id);
    }
    true
}

/// Gets what the service worker of this extension has to say, if it is awake.
pub fn collect(view: &ICoreWebView2, id: &str) {
    let from = id.to_string();
    tell(view, id, "ember.said()", false, move |r| {
        let all = r.ok().and_then(|v| serde_json::from_str::<Vec<Value>>(v.as_str()?).ok()).unwrap_or_default();
        all.iter().for_each(|m| post(Ev::Plugins(News::Says { id: from.clone(), tab: None, text: m.to_string() })));
    });
}

// Windows that the engine opens by itself, such as for the developer tools

thread_local! { static WATCHED: std::cell::RefCell<(u32, Vec<HWINEVENTHOOK>)> = const { std::cell::RefCell::new((0, Vec::new())) };
    /// The windows it has shown, and since when.
    static SHOWN: std::cell::RefCell<Vec<(isize, Instant)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Hears of the windows of this engine from now on, and no longer of those of the one before.
pub fn watch_windows(view: &ICoreWebView2) {
    let mut pid = 0;
    if unsafe { view.BrowserProcessId(&mut pid) }.is_err() || WATCHED.with_borrow(|w| w.0 == pid) {
        return;
    }
    let hooks = [EVENT_OBJECT_SHOW, EVENT_OBJECT_NAMECHANGE].map(|e| unsafe { SetWinEventHook(e, e, None, Some(window_event), pid, 0, WINEVENT_OUTOFCONTEXT) });
    for old in WATCHED.replace((pid, hooks.to_vec())).1 {
        unsafe { let _ = UnhookWinEvent(old); }
    }
}

/// Whether it is one of its own that the user can see, not a page or a list within Drakonyx's.
fn is_own(hwnd: HWND) -> bool {
    unsafe { IsWindowVisible(hwnd).as_bool() && GetAncestor(hwnd, GA_ROOT) == hwnd && GetWindow(hwnd, GW_OWNER).unwrap_or_default().is_invalid() }
}

unsafe extern "system" fn window_event(_: HWINEVENTHOOK, event: u32, hwnd: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object != OBJID_WINDOW.0 || !is_own(hwnd) {
        return;
    }
    let since = SHOWN.with_borrow_mut(|s| {
        s.retain(|w| unsafe { IsWindow(Some(HWND(w.0 as _))).as_bool() });
        match s.iter().find(|w| w.0 == hwnd.0 as isize) {
            Some(w) => w.1,
            None => { s.push((hwnd.0 as isize, Instant::now())); Instant::now() }
        }
    });
    if name(hwnd).starts_with(SAYS) {
        // One that was there with something else in it is the user's.
        if since.elapsed().as_secs() >= 3 {
            return post(Ev::Plugins(News::Windows));
        }
        // What a worker says, which none of Drakonyx's pages got. Nobody is to see it.
        unsafe {
            let _ = ShowWindowAsync(hwnd, SW_HIDE);
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        post(Ev::Plugins(News::Windows));
    } else if event == EVENT_OBJECT_SHOW || name(hwnd).starts_with(TOOLS) {
        // They get their name only once they are there.
        post(Ev::Plugins(News::Windows));
    }
}

fn name(hwnd: HWND) -> String {
    let mut name = [0u16; 64];
    let n = unsafe { GetWindowTextW(hwnd, &mut name) }.max(0) as usize;
    String::from_utf16_lossy(&name[..n])
}

/// Whether the developer tools are on screen.
pub fn tools_open() -> bool {
    unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> BOOL {
        let found = unsafe { &mut *(found.0 as *mut (u32, bool)) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)); }
        found.1 |= pid == found.0 && is_own(hwnd) && name(hwnd).starts_with(TOOLS);
        BOOL::from(!found.1)
    }
    let mut found = (WATCHED.with_borrow(|w| w.0), false);
    if found.0 != 0 {
        unsafe { let _ = EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize)); }
    }
    found.1
}

/// Runs something in the service worker of an extension, starting it if it sleeps. `Err(true)`: it isn't there yet, so ask again soon.
/// Nothing stays attached, or the worker would never sleep.
pub fn tell(view: &ICoreWebView2, id: &str, js: &str, first: bool, done: impl Fn(std::result::Result<Value, bool>) + 'static) {
    let (view, scope, js, done) = (view.clone(), format!("chrome-extension://{id}/"), js.to_string(), Rc::new(done));
    tools::ask(&view.clone(), "Target.getTargets", json!({ "filter": [{ "type": "service_worker" }, { "type": "background_page" }] }), move |all| {
        let target = all.ok().and_then(|a| a["targetInfos"].as_array()?.iter().find(|t| t["url"].as_str().is_some_and(|u| u.starts_with(&scope)))?["targetId"].as_str().map(String::from));
        let Some(target) = target else {
            if first {
                tools::ask(&view, "ServiceWorker.enable", json!({}), |_| {});
                let after = view.clone();
                tools::ask(&view, "ServiceWorker.startWorker", json!({ "scopeURL": scope }), move |_| tools::ask(&after, "ServiceWorker.disable", json!({}), |_| {}));
            }
            return done(Err(true));
        };
        let (view, js, done) = (view.clone(), js.clone(), done.clone());
        tools::ask(&view.clone(), "Target.attachToTarget", json!({ "targetId": target, "flatten": true }), move |r| {
            let Some(session) = r.ok().and_then(|r| r["sessionId"].as_str().map(String::from)) else { return done(Err(true)) };
            let (again, done, js) = (view.clone(), done.clone(), format!("typeof ember==='undefined'?'later':{js}"));
            tools::ask_in(&view, &session.clone(), "Runtime.evaluate", json!({ "expression": js, "awaitPromise": true, "returnByValue": true }), move |r| {
                tools::ask(&again, "Target.detachFromTarget", json!({ "sessionId": session }), |_| {});
                match r {
                    Ok(r) if r["result"]["value"] == "later" => done(Err(true)),
                    Ok(r) if r["exceptionDetails"].is_null() => done(Ok(r["result"]["value"].clone())),
                    _ => done(Err(false)),
                }
            });
        });
    });
}

/// A right click that the page doesn't notice, for an item that the extension has just put in its menu: that gives it the page.
/// `Shared::offered` holds the name of the item, and `picked` takes it before a menu shows.
pub fn right_click(view: &ICoreWebView2) {
    let quiet = "(()=>{const n=['pointerdown','mousedown','pointerup','mouseup','auxclick','contextmenu'],f=e=>{e.stopImmediatePropagation();if(e.type!=='contextmenu')e.preventDefault()};\
        for(const x of n)addEventListener(x,f,true);setTimeout(()=>{for(const x of n)removeEventListener(x,f,true)},400);return 1})()";
    let again = view.clone();
    unsafe {
        let _ = view.ExecuteScript(&HSTRING::from(quiet), &ExecuteScriptCompletedHandler::create(Box::new(move |_, _| {
            for kind in ["mousePressed", "mouseReleased"] {
                tools::ask(&again, "Input.dispatchMouseEvent", json!({ "type": kind, "x": 1, "y": 1, "button": "right", "clickCount": 1 }), |_| {});
            }
            Ok(())
        })));
    }
}

/// Chooses the item with this name.
pub fn pick(args: &ICoreWebView2ContextMenuRequestedEventArgs, name: &str) -> Result<bool> {
    fn within(items: &ICoreWebView2ContextMenuItemCollection, name: &str) -> Result<Option<i32>> {
        let mut n = 0;
        unsafe {
            items.Count(&mut n)?;
            for i in 0..n {
                let item = items.GetValueAtIndex(i)?;
                let mut id = -1;
                item.CommandId(&mut id)?;
                if string(|p| item.Label(p)) == name {
                    return Ok(Some(id));
                }
                if let Some(id) = item.Children().ok().and_then(|c| within(&c, name).ok().flatten()) {
                    return Ok(Some(id));
                }
            }
        }
        Ok(None)
    }
    unsafe {
        let id = within(&args.MenuItems()?, name)?;
        if let Some(id) = id {
            args.SetSelectedCommandId(id)?;
        }
        args.SetHandled(true)?; // no menu in any case
        Ok(id.is_some())
    }
}

/// Prepares the page of the pop-up `n`. `News::Dressed` says when it can open its address.
pub fn dress(controller: ICoreWebView2Controller, n: u32, id: &str, over: &str, guard: Rc<Guard>) -> Result<Live> {
    let mut token = 0i64;
    let t = &mut token;
    unsafe {
        let view = controller.CoreWebView2()?;
        let settings = view.Settings()?;
        let _ = settings.SetAreHostObjectsAllowed(false);
        let _ = settings.SetIsStatusBarEnabled(false);
        let _ = settings.SetIsZoomControlEnabled(false);
        controller.cast::<ICoreWebView2Controller2>()?.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: 255, G: 255, B: 255 })?;
        let own = format!("chrome-extension://{id}/");
        view.add_NavigationStarting(&NavigationStartingEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let url = string(|p| args.Uri(p));
            if !url.starts_with(&own) {
                args.SetCancel(true)?;
                if address::host(&url).is_some() {
                    post(Ev::OpenTab { url, private: false, background: false });
                }
            }
            Ok(())
        })), t)?;
        view.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new({
            let guard = guard.clone();
            move |_, args| {
                if let Some(args) = args {
                    heard(&args, &guard, None);
                }
                Ok(())
            }
        })), t)?;
        let opener = id.to_string();
        view.add_NewWindowRequested(&NewWindowRequestedEventHandler::create(Box::new({
            let guard = guard.clone();
            move |view, args| {
                let (Some(view), Some(args)) = (view, args) else { return Ok(()) };
                args.SetHandled(true)?;
                let url = string(|p| args.Uri(p));
                if !heard_worker(&url, &guard, &view) {
                    post(Ev::Plugins(News::Opens { id: opener.clone(), url, background: crate::ctrl_down() }));
                }
                Ok(())
            }
        })), t)?;
        view.add_WindowCloseRequested(&WindowCloseRequestedEventHandler::create(Box::new(move |_, _| { post(Ev::Plugins(News::Close(n))); Ok(()) })), t)?;
        view.add_ProcessFailed(&ProcessFailedEventHandler::create(Box::new(move |_, args| {
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            if let Some(args) = args {
                args.ProcessFailedKind(&mut kind)?;
            }
            if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
                post(Ev::Plugins(News::Close(n)));
            } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                post(Ev::EngineDied);
            }
            Ok(())
        })), t)?;
        view.add_PermissionRequested(&PermissionRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
            args.PermissionKind(&mut kind)?;
            if guard.refused.borrow().contains(&kind.0) {
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
            }
            Ok(())
        })), t)?;
        view.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(page_script(id, "popup", over)),
            &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |_, _| { post(Ev::Plugins(News::Dressed(n))); Ok(()) })))?;
        Ok(Live { controller, view })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(id: &str, on: bool) -> (String, bool) { (id.into(), on) }
    fn map(all: &[(&str, &str)]) -> BTreeMap<String, String> { all.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() }

    #[test]
    fn only_what_differs_is_done() {
        let has = |all: &[(&str, bool)]| all.iter().map(|(a, b)| (a.to_string(), *b)).collect::<Vec<_>>();
        let (s, own) = (|x: &str| x.to_string(), ("pdf", true));
        assert_eq!(plan(&[e("a", true)], &has(&[("a", true), own]), &map(&[("a", "1")]), &map(&[("a", "1")])), []);
        assert_eq!(plan(&[e("a", true)], &has(&[own]), &map(&[]), &map(&[("a", "1")])), [Step::Load(s("a"))]);
        assert_eq!(plan(&[e("a", true)], &has(&[("a", true)]), &map(&[("a", "1")]), &map(&[("a", "2")])), [Step::Load(s("a"))]);
        assert_eq!(plan(&[e("a", false)], &has(&[("a", true)]), &map(&[("a", "1")]), &map(&[("a", "2")])), [Step::Turn(s("a"), false)]);
        assert_eq!(plan(&[e("a", true)], &has(&[("a", false)]), &map(&[("a", "1")]), &map(&[("a", "1")])), [Step::Turn(s("a"), true)]);
        assert_eq!(plan(&[e("a", true)], &has(&[("a", false)]), &map(&[("a", "1")]), &map(&[("a", "2")])), [Step::Load(s("a")), Step::Turn(s("a"), true)]);
        assert_eq!(plan(&[], &has(&[("a", true), own]), &map(&[("a", "1")]), &map(&[])), [Step::Remove(s("a"))]);
        // Its files are gone: nothing to load.
        assert_eq!(plan(&[e("a", true), e("b", false)], &has(&[own]), &map(&[("a", "1")]), &map(&[])), []);
    }

    #[test]
    fn manifests_get_a_worker() {
        let none = Granted::default();
        let (m, w) = adapt(&json!({ "background": { "service_worker": "/js/bg.js", "type": "module" }, "permissions": ["storage", "proxy"], "optional_permissions": ["proxy", "tabs"] }), &none, true);
        assert_eq!((m["background"]["service_worker"].as_str(), m["background"]["type"].as_str()), (Some("js/ember-worker.js"), Some("module")));
        assert_eq!(w, Some(("js/".into(), Some("bg.js".into()))));
        assert_eq!((&m["permissions"], &m["optional_permissions"]), (&json!(["storage"]), &json!(["tabs"])));
        assert_eq!(adapt(&json!({ "permissions": ["proxy"] }), &none, false).0["permissions"], json!(["proxy"]));
        for held in [true, false] {
            let m = adapt(&json!({ "manifest_version": 3, "permissions": ["privacy", "tabs"], "optional_permissions": ["privacy"] }), &none, held).0;
            assert_eq!((&m["permissions"], &m["optional_permissions"]), (&json!(["tabs"]), &json!([])));
        }
        // Version 2.
        let (m, w) = adapt(&json!({ "manifest_version": 2, "background": { "scripts": ["a.js"], "persistent": false }, "permissions": ["*://*/*"] }), &none, false);
        assert_eq!((&m["background"], &m["permissions"], w), (&json!({ "scripts": [SHIM, "a.js"], "persistent": true }), &json!(["*://*/*"]), Some((String::new(), None))));
        let (m, w) = adapt(&json!({ "manifest_version": 2, "background": { "page": "/bg/x.html" } }), &none, false);
        assert_eq!((m["background"]["page"].as_str(), w), (Some("bg/ember-background.html"), Some(("bg/".into(), Some("x.html".into())))));
        assert!(m["host_permissions"].is_null());
        // Only a click gives it the page, for which it needs a worker and the menu.
        let (m, w) = adapt(&json!({ "permissions": ["activeTab"] }), &none, false);
        assert!(asks_page(&m) && w == Some((String::new(), None)) && m["permissions"] == json!(["activeTab", "contextMenus"]), "{m}");
        assert_eq!(adapt(&json!({ "permissions": ["activeTab"], "host_permissions": ["<all_urls>"] }), &none, false).1, None);
        // So does signing in.
        let (m, w) = adapt(&json!({ "permissions": ["identity"] }), &none, false);
        assert!(signs_in(&m) && w == Some((String::new(), None)) && m["permissions"] == json!(["identity"]), "{m}");
        let more = Granted { permissions: ["tabs", "history"].map(String::from).into(), origins: ["https://a.test/*", "file:///*"].map(String::from).into() };
        let (m, _) = adapt(&json!({ "optional_permissions": ["tabs"], "optional_host_permissions": ["*://*/*"] }), &more, false);
        assert_eq!((&m["permissions"], &m["host_permissions"], &m["optional_permissions"]), (&json!(["tabs"]), &json!(["https://a.test/*"]), &json!([])));
    }

    #[test]
    fn side_panels() {
        assert_eq!(panel(&json!({ "permissions": ["sidePanel"], "side_panel": { "default_path": "a.html" } })), (true, Some("a.html".into())));
        assert_eq!(panel(&json!({ "manifest_version": 2, "sidebar_action": { "default_panel": "b.html" } })), (true, Some("b.html".into())));
        assert_eq!(panel(&json!({ "permissions": ["sidePanel"] })), (true, None));
        assert_eq!(panel(&json!({ "permissions": ["tabs"], "side_panel": {} })), (false, None));
    }

    #[test]
    fn workers_stay_in_their_folder() {
        let top = std::env::temp_dir().join(format!("ember-webext-out-{}", std::process::id()));
        let (dir, other) = (top.join("ext"), top.join("other"));
        fs::create_dir_all(dir.join("x")).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(top.join("state.json"), "secret").unwrap();
        fs::write(other.join("bg.js"), "").unwrap();
        let full = top.join("state.json").display().to_string();
        for name in ["..\\state.json", "../state.json", "x/../../state.json", "x/../../other/bg.js", "/x/..\\..\\other\\bg.js", full.as_str(), "\\\\127.0.0.1\\share\\a.js", "//127.0.0.1/share/a.js", "ember-shim.js", "none.js"] {
            for m in [json!({ "manifest_version": 2, "background": { "page": name } }), json!({ "manifest_version": 3, "background": { "service_worker": name } })] {
                let _ = fs::remove_file(dir.join(ORIGINAL));
                fs::write(dir.join("manifest.json"), m.to_string()).unwrap();
                assert!(prepare(&dir, "id", &Granted::default(), false).is_err(), "{name}");
                assert!(!dir.join(PAGE).exists() && !dir.join(SHIM).exists(), "{name}");
            }
        }
        assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&top);
    }

    #[test]
    fn copying_stays_copying() {
        let of = |keys: &str| shortcuts(&json!({ "commands": { "a": { "suggested_key": keys } } }), "id").len();
        assert_eq!(["Ctrl+C", "Ctrl+V", "Ctrl+A", "Ctrl+Shift+C", "Alt+C", "Ctrl+Alt+K", "Ctrl+K"].map(of), [0, 0, 0, 1, 1, 0, 1]);
    }

    #[test]
    fn folders_are_made_ready_once() {
        let dir = std::env::temp_dir().join(format!("ember-webext-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("manifest.json"), b"\xEF\xBB\xBF{\"name\":\"x\",\"background\":{\"service_worker\":\"bg.js\"},\"commands\":{\"go\":{\"suggested_key\":{\"default\":\"Alt+Shift+K\"}}}}").unwrap();
        assert!(prepare(&dir, "id", &Granted::default(), false).is_err()); // its worker isn't there
        fs::write(dir.join("bg.js"), "").unwrap();
        let a = prepare(&dir, "id", &Granted::default(), false).unwrap();
        let b = prepare(&dir, "id", &Granted::default(), false).unwrap();
        assert!(a == b && a.key.len() == 32 && a.worker && !a.asks_page, "{a:?}");
        assert_eq!(a.shortcuts, [Shortcut { key: 'K' as u32, ctrl: false, alt: true, shift: true, id: "id".into(), command: "go".into() }]);
        assert_eq!(fs::read_to_string(dir.join(WORKER)).unwrap(), "importScripts(\"./ember-shim.js\",\"./bg.js\");\n");
        assert!(fs::read_to_string(dir.join(SHIM)).unwrap().contains(&format!("{SAYS}{}", a.key)));
        fs::write(dir.join(ORIGINAL), "{\"name\":\"y\",\"background\":{\"service_worker\":\"bg.js\"}}").unwrap();
        let c = prepare(&dir, "id", &Granted::default(), false).unwrap();
        assert!(c.key == a.key && c.stamp != a.stamp);
        assert!(prepare(&dir.join("none"), "id", &Granted::default(), false).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn asking_for_more() {
        assert!(covers(&["*://*/*"], "https://a.test/*") && covers(&["https://a.test/*"], "https://a.test/*") && covers(&["https://*/*"], "https://b.test/*"));
        assert!(!covers(&["https://a.test/*"], "https://b.test/*") && !covers(&["*://*/*"], "file:///*") && !covers(&[], "<all_urls>") && !covers(&["https://*/*"], "http://a.test/*"));
    }
}
