//! Extensions from the Chrome Web Store, which Brave uses as well, and from Opera's: which page offers one,
//! fetching and checking it, what it may do in plain words, and updates. The engine's side is in app/plugins.rs.

use crate::{crx, store::write_atomic, update, webext};
use base64::{prelude::BASE64_STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{fs, path::{Path, PathBuf}, process::Command, sync::{atomic::{AtomicU32, Ordering::SeqCst}, Mutex}, thread::sleep, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Store { #[default] Chrome, Opera }

/// One that is installed. Kept in state.json; its files are in `folder` below the "extensions" folder.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Extension {
    /// 32 letters a to p, made from the key its maker signs with. The engine uses the same.
    pub id: String,
    pub store: Store,
    /// How the store calls it in addresses: the id for Chrome's, the last part of the page's address for Opera's.
    pub slug: String,
    pub name: String,
    /// What it is for, as its maker says. One line, may be empty.
    pub description: String,
    pub version: String,
    /// Name of the folder with this version, "<id>_<version>".
    pub folder: String,
    pub on: bool,
    /// Has its own button in the toolbar, rather than only being in the menu of extensions.
    pub pinned: bool,
    /// Paths within it: what its button opens, its settings, and its picture.
    pub popup: Option<String>,
    pub options: Option<String>,
    pub icon: Option<String>,
    /// The page it offers for new tabs, empty if it has none. `None`: added by a Drakonyx that didn't look, see `complete`.
    pub new_tab: Option<String>,
    /// Its button does something without a pop-up.
    pub clickable: bool,
    /// What the user agreed to, in plain words.
    pub may: Vec<String>,
    /// The same as the engine calls it, for `wants_more`: names of permissions, and "site a.com" or "site *".
    pub asks: Vec<String>,
    /// A newer version wants more than that, and waits here until the user agrees.
    pub waiting: Option<Box<Extension>>,
}

impl Extension {
    pub fn new_tab_page(&self) -> Option<&str> {
        self.new_tab.as_deref().filter(|p| !p.is_empty())
    }
}

/// An extension that a page of a store shows.
#[derive(Clone, PartialEq, Debug)]
pub struct Offer { pub store: Store, pub slug: String }

const MAX_FILE: u64 = 200 << 20;
const MAX_ANSWER: u64 = 1 << 20;

const OFFLINE: &str = "The store could not be reached. Check your internet connection and try again.";
const NOT_THERE: &str = "The store doesn't have this extension, or not for this kind of browser.";
const TOO_BIG: &str = "The extension is too big.";
const DISK: &str = "The extension could not be saved. Check that there is enough space on the disk.";
const BROKEN: &str = "The extension doesn't say properly what it is, so it was not added.";
const OTHER: &str = "The store sent another extension than this one, so it was not added.";

/// The extension on this page of a store. Only for the stores' real addresses.
pub fn offered(url: &str) -> Option<Offer> {
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    let parts: Vec<&str> = path.split(['?', '#']).next()?.split('/').collect();
    // The name in front of the id is only for people, and may be left out.
    let chrome = |rest: &[&str]| rest.iter().take(2).rev().find(|p| is_id(p)).map(|id| Offer { store: Store::Chrome, slug: id.to_string() });
    match (host, &parts[..]) {
        ("chromewebstore.google.com", ["detail", rest @ ..]) | ("chrome.google.com", ["webstore", "detail", rest @ ..]) => chrome(rest),
        ("addons.opera.com", [_, "extensions", "details", slug, ..]) if is_slug(slug) => Some(Offer { store: Store::Opera, slug: slug.to_string() }),
        _ => None,
    }
}

fn is_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

fn is_slug(s: &str) -> bool {
    (1..=200).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

/// Folders that nobody has in a list yet: `fetch` is at work on them, or the user is being asked.
static NEW: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

fn new() -> std::sync::MutexGuard<'static, Vec<PathBuf>> {
    NEW.lock().unwrap_or_else(|e| e.into_inner())
}

/// A folder to work in, which is gone afterwards.
struct Workshop(PathBuf);

impl Workshop {
    fn open(dir: &Path) -> Result<Self, String> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let path = dir.join("extensions").join(format!("new.{}.{}", std::process::id(), COUNT.fetch_add(1, SeqCst)));
        let shop = Self(path);
        new().push(shop.0.clone());
        let _ = fs::remove_dir_all(&shop.0); // an earlier Drakonyx may have had the same number
        fs::create_dir_all(shop.0.join("files")).map_err(|_| DISK)?;
        Ok(shop)
    }
}

impl Drop for Workshop {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
        new().retain(|p| *p != self.0);
    }
}

/// Fetches, checks and unpacks one into `dir`/extensions. Slow, for a thread of its own. `proxy`: the port of the VPN's
/// way out, if it is on. Never goes round it. The result is not switched on yet, and `may` is for asking the user.
/// If they don't want it: `discard`.
pub fn fetch(dir: &Path, offer: &Offer, proxy: Option<u16>) -> Result<Extension, String> {
    fetch_since(update::turn(), dir, offer, proxy)
}

fn fetch_since(turn: u64, dir: &Path, offer: &Offer, proxy: Option<u16>) -> Result<Extension, String> {
    let engine = engine();
    let url = match offer.store {
        Store::Chrome if is_id(&offer.slug) => format!("https://clients2.google.com/service/update2/crx?response=redirect&prodversion={engine}.0.0.0&acceptformat=crx3&x=id%3D{}%26uc", offer.slug),
        Store::Opera if is_slug(&offer.slug) => format!("https://addons.opera.com/extensions/download/{}/", offer.slug),
        _ => return Err(NOT_THERE.into()),
    };
    let shop = Workshop::open(dir)?;
    let file = shop.0.join("file.crx");
    run(turn, update::curl(&url, proxy, &file, MAX_FILE, &[]), &file, MAX_FILE)?;
    add(dir, &shop, offer, &fs::read(&file).map_err(|_| DISK)?, engine, &languages())
}

/// Checks a file from the store and puts what is in it where it belongs.
fn add(dir: &Path, shop: &Workshop, offer: &Offer, data: &[u8], engine: u32, languages: &[String]) -> Result<Extension, String> {
    let package = crx::open(data, offer.store)?;
    if offer.store == Store::Chrome && package.id != offer.slug {
        return Err(OTHER.into());
    }
    let files = shop.0.join("files");
    crx::unpack(package.zip, &files)?;
    let mut e = read(&files, &package.key, engine, languages)?;
    (e.id, e.store, e.slug) = (package.id, offer.store, offer.slug.clone());
    // The engine may be using the same version from an earlier time, so that one stays as it is.
    let name = format!("{}_{}", e.id, e.version);
    e.folder = (1..).map(|n| if n == 1 { name.clone() } else { format!("{name}_{n}") }).find(|n| !dir.join("extensions").join(n).exists()).unwrap();
    let to = folder(dir, &e);
    new().push(to.clone());
    // A virus scanner may still look at what was just written.
    let mut tries = 0;
    while let Err(error) = fs::rename(&files, &to) {
        tries += 1;
        if tries > 40 || error.kind() == std::io::ErrorKind::NotFound {
            new().retain(|p| *p != to);
            return Err(DISK.into());
        }
        sleep(Duration::from_millis(100));
    }
    Ok(e)
}

/// Waits for curl. A download ends when it gets too big, or `update::stop` is called.
fn run(turn: u64, mut curl: Command, to: &Path, limit: u64) -> Result<(), String> {
    let size = || fs::metadata(to).map_or(0, |m| m.len());
    if update::turn() != turn {
        return Err(OFFLINE.into());
    }
    let mut child = curl.spawn().map_err(|_| "Windows could not start curl, which downloads extensions.")?;
    let (code, arrived) = loop {
        let stopped = update::turn() != turn;
        if stopped || size() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(if stopped { OFFLINE } else { TOO_BIG }.into());
        }
        match child.try_wait() {
            Ok(None) => sleep(Duration::from_millis(50)),
            Ok(Some(status)) => break (status.code(), size()),
            Err(_) => return Err(OFFLINE.into()),
        }
    };
    match code {
        Some(0) if arrived > limit => Err(TOO_BIG.into()),
        // Google's sends nothing at all for some.
        Some(0) if arrived == 0 => Err(NOT_THERE.into()),
        Some(0) => Ok(()),
        Some(22) => Err(NOT_THERE.into()),
        Some(23) => Err(DISK.into()),
        Some(63) => Err(TOO_BIG.into()),
        _ => Err(OFFLINE.into()),
    }
}

/// The engine's main version. Stores send what fits it, and need not know more.
fn engine() -> u32 {
    use webview2_com::Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString;
    let version = crate::web::string(|p| unsafe { GetAvailableCoreWebView2BrowserVersionString(None, p) });
    version.split('.').next().and_then(|v| v.parse().ok()).unwrap_or(159)
}

/// The languages of Windows, best first, such as "en-GB".
fn languages() -> Vec<String> {
    use windows::{core::PWSTR, Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME}};
    let (mut count, mut buffer) = (0, vec![0; 1000]);
    let mut size = buffer.len() as u32;
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, Some(PWSTR(buffer.as_mut_ptr())), &mut size) }.is_err() {
        return vec![];
    }
    String::from_utf16_lossy(&buffer[..size as usize]).split('\0').filter(|l| !l.is_empty()).map(Into::into).collect()
}

/// Reads JSON as Chromium does in extensions: comments and line breaks in texts are fine.
fn json(data: &[u8]) -> Option<Map<String, Value>> {
    let data = std::str::from_utf8(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data)).ok()?;
    let (mut clean, mut text, mut chars) = (String::with_capacity(data.len()), false, data.chars().peekable());
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('\\', Some(_)) if text => clean.extend([c, chars.next()?]),
            ('"', _) => {
                text = !text;
                clean.push(c);
            }
            (c, _) if text && c < ' ' => clean += &format!("\\u{:04x}", c as u32),
            ('/', Some('/')) if !text => while chars.next_if(|c| !matches!(c, '\n' | '\r')).is_some() {},
            ('/', Some('*')) if !text => {
                chars.next();
                let mut last = ' ';
                while (last, *chars.peek()?) != ('*', '/') {
                    last = chars.next()?;
                }
                chars.next();
                clean.push(' ');
            }
            _ => clean.push(c),
        }
    }
    match serde_json::from_str(&clean).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

/// Reads the manifest of an unpacked extension, and writes it the way the engine needs it.
fn read(files: &Path, key: &[u8], engine: u32, languages: &[String]) -> Result<Extension, String> {
    let file = files.join("manifest.json");
    let mut m = fs::read(&file).ok().and_then(|d| json(&d)).ok_or(BROKEN)?;
    if m.contains_key("theme") {
        return Err("This is a theme, not an extension. Drakonyx has themes of its own, in the settings.".into());
    }
    if m.contains_key("app") {
        return Err("This is a Chrome app, not an extension. Browsers no longer run those.".into());
    }
    // The engine still runs version 2.
    let kind = m.get("manifest_version").and_then(Value::as_u64).unwrap_or(1);
    if !(2..=3).contains(&kind) {
        return Err(if kind < 2 { "This extension is too old for today's browsers." } else { "This extension is made for a newer browser." }.into());
    }
    if m.get("minimum_chrome_version").and_then(Value::as_str).and_then(numbers).is_some_and(|v| v[0] > engine) {
        return Err("This extension needs a newer version of the engine (WebView2), which Windows updates by itself. Try again in a few days.".into());
    }
    // It would refuse the whole extension.
    if fs::read_dir(files).map_err(|_| DISK)?.flatten().any(|f| f.file_name().to_string_lossy().strip_prefix('_').is_some_and(|n| n != "locales")) {
        return Err("The extension holds files with names that the engine doesn't take, so it was not added.".into());
    }
    let version = m.get("version").and_then(Value::as_str).filter(|v| numbers(v).is_some()).ok_or(BROKEN)?.to_string();
    let say = |name: &str, most| m.get(name).and_then(Value::as_str).map(|t| one_line(&translate(t, files, &m, languages), most)).unwrap_or_default();
    let (name, description) = (say("name", 100), say("description", 300));
    if name.is_empty() {
        return Err(BROKEN.into());
    }
    let there = |path: &str| page_in(files, path);
    let button = ["action", "browser_action", "page_action"].iter().find_map(|a| m.get(*a));
    let popup = button.and_then(|b| b.get("default_popup")?.as_str()).and_then(there);
    let options = m.get("options_ui").and_then(|o| o.get("page")).or(m.get("options_page")).and_then(Value::as_str).and_then(there);
    let icon = icon(m.get("icons"), &there).or_else(|| icon(button?.get("default_icon"), &there));
    let new_tab = Some(new_tab_in(&m, files));
    let clickable = button.is_some() && popup.is_none() && m.contains_key("background");
    keep_from_files(&mut m);
    let (may, asks) = permissions(&m);
    m.insert("key".into(), BASE64_STANDARD.encode(key).into());
    // The second is what `webext::prepare` goes by, so it has to be what was looked at here.
    let text = serde_json::to_vec(&m).map_err(|_| BROKEN)?;
    for file in [file, files.join(webext::ORIGINAL)] {
        write_atomic(&file, &text).map_err(|_| DISK)?;
    }
    Ok(Extension { name, description, version, popup, options, icon, new_tab, clickable, may, asks, ..Default::default() })
}

/// The path of a page if it is a file of the extension.
fn page_in(files: &Path, path: &str) -> Option<String> {
    let path = path.trim_start_matches('/');
    let file = path.split(['?', '#']).next().unwrap_or_default();
    let ok = !file.is_empty() && !file.contains(['\\', ':', '%']) && !file.split('/').any(|p| p == "..") && files.join(file).is_file();
    ok.then(|| path.to_string())
}

fn new_tab_in(m: &Map<String, Value>, files: &Path) -> String {
    m.get("chrome_url_overrides").and_then(|o| o.get("newtab")?.as_str()).and_then(|p| page_in(files, p)).unwrap_or_default()
}

/// Looks up what an earlier Drakonyx didn't note of the extensions it added.
pub fn complete(dir: &Path, all: &mut [Extension]) {
    let look = |e: &mut Extension| {
        let files = folder(dir, e);
        let read = |name: &str| fs::read(files.join(name)).ok().and_then(|d| json(&d));
        if let (None, Some(m)) = (&e.new_tab, read(webext::ORIGINAL).or_else(|| read("manifest.json"))) {
            e.new_tab = Some(new_tab_in(&m, &files));
            e.may = permissions(&m).0; // it said that new tab pages and side panels don't work
        }
    };
    for e in all {
        look(e);
        e.waiting.as_deref_mut().into_iter().for_each(look);
    }
}

/// Lets unpacked extensions into web pages only. The engine gives them this PC's files along with "<all_urls>", even those
/// that nobody opened, while in Chrome the user has to allow that first. It costs them pictures of the page they can see.
fn keep_from_files(m: &mut Map<String, Value>) {
    let clean = |list: Option<&mut Value>| {
        if let Some(Value::Array(list)) = list {
            let had = list.iter().any(|v| v == ALL);
            list.retain(|v| v.as_str().is_none_or(|p| p != ALL && p != EVERY && !p.trim_start().to_ascii_lowercase().starts_with("file:")) || !had && v == EVERY);
            if had {
                list.push(EVERY.into());
            }
        }
    };
    for name in ["permissions", "optional_permissions", "host_permissions", "optional_host_permissions"] {
        clean(m.get_mut(name));
    }
    if let Some(Value::Array(scripts)) = m.get_mut("content_scripts") {
        scripts.iter_mut().for_each(|s| clean(s.get_mut("matches")));
        scripts.retain(|s| s.get("matches").and_then(Value::as_array).is_none_or(|l| !l.is_empty()));
        if scripts.is_empty() {
            m.remove("content_scripts");
        }
    }
}

const ALL: &str = "<all_urls>";
const EVERY: &str = "*://*/*";

/// The smallest picture that is still sharp in a list, or else the biggest.
fn icon(icons: Option<&Value>, there: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let mut all: Vec<(u32, String)> = match icons? {
        Value::String(path) => vec![(0, there(path)?)],
        Value::Object(sizes) => sizes.iter().filter_map(|(size, path)| Some((size.parse().ok()?, there(path.as_str()?)?))).collect(),
        _ => vec![],
    };
    all.sort();
    let at = all.iter().position(|(size, _)| *size >= 64).unwrap_or(all.len().saturating_sub(1));
    (at < all.len()).then(|| all.swap_remove(at).1)
}

/// The parts of a version, which are one to four numbers.
fn numbers(version: &str) -> Option<Vec<u32>> {
    let parts: Option<Vec<u32>> = version.split('.').map(|p| p.bytes().all(|b| b.is_ascii_digit()).then(|| p.parse().ok())?).collect();
    parts.filter(|p| p.len() <= 4)
}

fn is_newer(version: &str, than: &str) -> bool {
    let four = |v| numbers(v).map(|mut n| { n.resize(4, 0); n });
    four(version).is_some_and(|v| four(than).is_none_or(|t| v > t))
}

/// Without characters that turn text around or hide something.
fn one_line(text: &str, most: usize) -> String {
    let hidden = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{ad}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{180e}' | '\u{2800}' | '\u{3164}' | '\u{ffa0}' | '\u{e0000}'..='\u{e007f}');
    let text: String = text.chars().map(|c| if hidden(c) { ' ' } else { c }).collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > most { text.chars().take(most - 1).chain(['…']).collect() } else { text }
}

/// Looks up texts such as "__MSG_name__" in the user's language, or the one the extension was made in.
fn translate(text: &str, files: &Path, m: &Map<String, Value>, languages: &[String]) -> String {
    let Some(name) = text.trim().strip_prefix("__MSG_").and_then(|t| t.strip_suffix("__")) else { return text.into() };
    let folders: Vec<String> = fs::read_dir(files.join("_locales")).into_iter().flatten().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
    let wanted = languages.iter().flat_map(|l| {
        let l = l.replace('-', "_");
        [l.split('_').next().unwrap_or_default().to_string(), l].into_iter().rev()
    }).take(2).chain(m.get("default_locale").and_then(Value::as_str).map(Into::into));
    let found = wanted.filter_map(|l| folders.iter().find(|f| f.eq_ignore_ascii_case(&l))).find_map(|f| {
        let all = json(&fs::read(files.join("_locales").join(f).join("messages.json")).ok()?)?;
        let (_, message) = all.iter().find(|(n, _)| n.eq_ignore_ascii_case(name))?;
        message.get("message")?.as_str().map(|t| t.replace("$$", "$"))
    });
    found.unwrap_or_default()
}

/// What permissions mean, worst first. Those with an empty text do no harm by themselves.
const MEANINGS: &[(&str, &str)] = &[
    ("debugger", ""),
    ("nativeMessaging", "Talk to programs on this PC"),
    ("site *", "Read and change everything on all websites"),
    ("site", "Read and change what's on: "),
    ("proxy", "Send your internet traffic another way, even around the VPN"),
    ("webAuthenticationProxy", "Answer for you when a website asks for your security key"),
    ("cookies", "Read and change the cookies of these websites, which keep you signed in"),
    ("management", ""),
    ("history", "See and delete your browsing history"),
    ("tabs", "See the addresses of the pages you open"),
    ("webNavigation", "See the addresses of the pages you open"),
    ("topSites", "See which websites you visit most"),
    ("sessions", "See which tabs you closed"),
    ("privacy", ""), // never given: see webext::REFUSED
    ("contentSettings", "Change what websites may do, such as use your camera or know where you are"),
    ("userScripts", "Run more scripts on pages, which it gets later"),
    ("clipboardRead", "Read what you copy"),
    ("desktopCapture", "Record your screen, after asking you"),
    ("tabCapture", "Record the picture and sound of a tab"),
    ("pageCapture", ""),
    ("browsingData", "Delete your history, cookies and other data"),
    ("identity.email", "Know your email address"),
    ("identity", "Sign you in to other services"),
    ("geolocation", "Know where you are"),
    ("downloads", "Manage downloads"),
    ("downloads.open", "Open files that you downloaded"),
    ("downloads.shelf", "Hide downloads from you"),
    ("downloads.ui", "Hide downloads from you"),
    ("bookmarks", "Read and change bookmarks"),
    ("readingList", "Read and change your reading list"),
    ("webRequest", "See what pages load"),
    ("webRequestAuthProvider", "Answer when a website or proxy asks for a password"),
    ("webRequestBlocking", "Stop and change what pages load"),
    ("declarativeNetRequest", "Block parts of pages"),
    ("declarativeNetRequestWithHostAccess", "Block parts of pages"),
    ("declarativeNetRequestFeedback", "See what pages load"),
    ("activeTab", "Read and change the page you are on when you use it"),
    ("clipboardWrite", "Change what you copy"),
    ("notifications", "Show notifications"),
    ("tabGroups", "See and change groups of tabs"),
    ("favicon", "See the icons of websites you visited"),
    ("idle", "Know when you are away from the PC"),
    ("system.storage", "See the drives of this PC, and eject them"),
    ("system.cpu", "Know what hardware this PC has"),
    ("system.memory", "Know what hardware this PC has"),
    ("system.display", "Know what hardware this PC has"),
    ("processes", "See which processes the browser runs, and end them"),
    ("printerProvider", "Add printers"),
    ("ttsEngine", "Speak texts that other pages want read aloud"),
    ("fontSettings", "Change the fonts of pages"),
    ("power", "Keep the PC awake"),
    ("search", "Search with your search engine"),
    ("gcm", "Get messages from its maker"),
    ("alarms", ""), ("background", ""), ("contextMenus", ""), ("declarativeContent", ""), ("menus", ""), ("offscreen", ""),
    ("scripting", ""), ("sidePanel", ""), ("storage", ""), ("tts", ""), ("unlimitedStorage", ""),
];

/// What Drakonyx has no place for, or keeps in lists of its own that the engine doesn't know: by permission or entry of the manifest.
const MISSING: &[(&str, &str)] = &[
    ("privacy", "changing privacy settings"), ("debugger", "controlling pages with the developer tools"), ("pageCapture", "saving whole pages"),
    ("management", "managing other extensions"), ("bookmarks", "Drakonyx's bookmarks"), ("readingList", "a reading list"), ("sessions", "Drakonyx's closed tabs"), ("tabGroups", "groups of tabs"),
    ("oauth2", "signing in with a Google account"),
    ("gcm", "messages from its maker"), ("userScripts", "adding scripts of your own"), ("chrome_url_overrides.history", "a history page of its own"), ("chrome_url_overrides.bookmarks", "a bookmarks page of its own"),
    ("chrome_settings_overrides", "changing your search engine or start page"),
];

/// What the extension may do, for the user and for `wants_more`.
fn permissions(m: &Map<String, Value>) -> (Vec<String>, Vec<String>) {
    fn texts(v: Option<&Value>) -> Vec<String> {
        // Some permissions of apps come with details: {"name": ...}.
        let one = |v: &Value| v.as_str().map(Into::into).or_else(|| v.as_object()?.keys().next().cloned());
        v.and_then(Value::as_array).into_iter().flatten().filter_map(one).collect()
    }
    let ask = |lists: &[&str]| -> Vec<String> { lists.iter().flat_map(|l| texts(m.get(*l))).filter_map(|p| ask(&p)).collect() };
    let mut asks = ask(&["permissions", "host_permissions"]);
    let scripts = m.get("content_scripts").and_then(Value::as_array).into_iter().flatten();
    asks.extend(scripts.flat_map(|s| texts(s.get("matches"))).filter_map(|p| self::ask(&p)));
    if m.contains_key("devtools_page") {
        asks.push("site *".into()); // the developer tools can do anything to the page they are open for
    }
    asks.sort();
    asks.dedup();
    let mut later = ask(&["optional_permissions", "optional_host_permissions"]);
    later.retain(|p| !is_covered(p, &asks));

    let mut may = meanings(&asks);
    let more: Vec<String> = meanings(&later).into_iter().filter(|t| !may.contains(t)).map(|t| t[..1].to_lowercase() + &t[1..]).collect();
    if !more.is_empty() {
        may.push(format!("May ask later to: {}", more.join("; ")));
    }
    let has = |name: &str| name.split_once('.').map_or(m.contains_key(name), |(a, b)| m.get(a).and_then(|v| v.get(b)).is_some());
    let mut missing: Vec<&str> = MISSING.iter().filter(|(n, _)| has(n) || asks.iter().any(|a| a == n)).map(|(_, t)| *t).collect();
    missing.dedup();
    if !missing.is_empty() {
        may.push(format!("Won't work in Drakonyx: {}", missing.join(", ")));
    }
    (may, asks)
}

/// A permission as in `Extension::asks`. None for places that only the engine's own pages have.
pub fn ask(permission: &str) -> Option<String> {
    if permission == ALL {
        return Some("site *".into());
    }
    let Some((scheme, rest)) = permission.split_once("://") else { return Some(one_line(permission, 100)) };
    match scheme {
        "chrome" => rest.starts_with("favicon").then(|| "favicon".into()),
        _ => Some(format!("site {}", one_line(without_port(rest.split('/').next().unwrap_or_default()), 100))),
    }
}

fn without_port(host: &str) -> &str {
    host.rsplit_once(':').filter(|(_, p)| *p == "*" || p.bytes().all(|b| b.is_ascii_digit())).map_or(host, |h| h.0)
}

pub fn meanings(asks: &[String]) -> Vec<String> {
    let mut found: Vec<String> = vec![];
    for (name, text) in MEANINGS {
        let text = if *name == "site" {
            if asks.iter().any(|a| a == "site *") {
                continue;
            }
            let mut sites: Vec<String> = asks.iter().filter_map(|a| a.strip_prefix("site ")).map(|s| match s.strip_prefix("*.") {
                // "*.com" is not one website.
                Some(end) if psl::suffix_str(end) == Some(end) => format!("every .{end} website"),
                Some(host) => host.into(),
                None => s.into(),
            }).collect();
            sites.sort_by_key(|s| (!s.starts_with("every "), s.clone()));
            sites.dedup();
            let count = sites.len();
            match count {
                0 => continue,
                1..=8 => format!("{text}{}", sites.join(", ")),
                _ => format!("{text}{} and {} more", sites[..7].join(", "), count - 7),
            }
        } else if asks.iter().any(|a| a == name) { text.to_string() } else { continue };
        if !text.is_empty() && !found.contains(&text) {
            found.push(text);
        }
    }
    let unknown: Vec<&str> = asks.iter().filter(|a| !a.starts_with("site ") && !MEANINGS.iter().any(|(n, _)| n == a)).map(|a| a.as_str()).collect();
    if !unknown.is_empty() {
        found.push(format!("Use what Drakonyx doesn't know: {}", unknown.join(", ")));
    }
    found
}

fn is_covered(ask: &str, by: &[String]) -> bool {
    by.iter().any(|a| a == ask || a == "site *" && ask.starts_with("site ") || a.strip_prefix("site *").zip(ask.strip_prefix("site ")).is_some_and(|(end, host)| end.starts_with('.') && (host.ends_with(end) || host == &end[1..])))
}

/// Whether a newer version may do something that the user hasn't agreed to with the old one. What it may only ask for
/// later doesn't count.
pub fn wants_more(old: &Extension, new: &Extension) -> bool {
    new.asks.iter().any(|a| !is_covered(a, &old.asks) && !MEANINGS.iter().any(|(n, text)| n == a && text.is_empty()))
}

/// Newer versions of these, unpacked. Slow. One for which `wants_more` is false can simply replace the old one: it is
/// switched on and pinned like that. A version that already waits isn't fetched again.
pub fn updates(dir: &Path, installed: &[Extension], proxy: Option<u16>) -> Vec<Extension> {
    let turn = update::turn();
    let mut found = vec![];
    for (old, version) in newest(turn, dir, installed, proxy) {
        let known = old.waiting.as_ref().map_or(&old.version, |w| &w.version);
        if !is_newer(&version, known) {
            continue;
        }
        let Ok(new) = fetch_since(turn, dir, &Offer { store: old.store, slug: old.slug.clone() }, proxy) else { continue };
        if new.id == old.id && is_newer(&new.version, known) {
            found.push(Extension { on: old.on, pinned: old.pinned, ..new });
        } else {
            discard(dir, &new);
        }
    }
    found
}

/// Which versions the stores have. Only a few KB each.
fn newest<'a>(turn: u64, dir: &Path, installed: &'a [Extension], proxy: Option<u16>) -> Vec<(&'a Extension, String)> {
    let Ok(shop) = Workshop::open(dir) else { return vec![] };
    let file = shop.0.join("answer");
    let ask = |url: &str, more: &[&str]| {
        let _ = fs::remove_file(&file);
        // Asked for the headers only, curl still minds the size that they tell.
        let limit = if more.is_empty() { MAX_ANSWER } else { MAX_FILE };
        run(turn, update::curl(url, proxy, &file, limit, more), &file, MAX_ANSWER).ok()?;
        fs::read_to_string(&file).ok()
    };
    let (chrome, opera): (Vec<_>, Vec<_>) = installed.iter().partition(|e| e.store == Store::Chrome);
    let chrome: Vec<_> = chrome.into_iter().filter(|e| is_id(&e.id)).collect();
    let mut found = vec![];
    for some in chrome.chunks(20) {
        let url = format!("https://clients2.google.com/service/update2/crx?response=updatecheck&prodversion={}.0.0.0&acceptformat=crx3{}", engine(),
            some.iter().map(|e| format!("&x=id%3D{}%26uc", e.id)).collect::<String>());
        let answer = versions(&ask(&url, &[]).unwrap_or_default());
        found.extend(some.iter().filter_map(|e| Some((*e, answer.iter().find(|(id, _)| *id == e.id)?.1.clone()))));
    }
    for e in opera.into_iter().filter(|e| is_slug(&e.slug)) {
        let answer = ask(&format!("https://addons.opera.com/extensions/download/{}/", e.slug), &["--head"]).unwrap_or_default();
        found.extend(version_in_name(&answer).map(|v| (e, v)));
    }
    found
}

/// Reads Google's answer: `<app appid="..."><updatecheck status="ok" version="..."/></app>`, without the names.
fn versions(xml: &str) -> Vec<(String, String)> {
    let value = |tag: &str, name: &str| {
        let tag = tag.split('>').next()?;
        Some(tag.split_once(&format!(" {name}=\""))?.1.split_once('"')?.0.to_string())
    };
    xml.split("<app").skip(1).filter_map(|app| {
        let check = app.split_once("<updatecheck")?.1;
        (value(check, "status")? == "ok").then_some(())?;
        Some((value(app, "appid")?, value(check, "version").filter(|v| numbers(v).is_some())?))
    }).collect()
}

/// Opera's store has no such list for others, but its files are called "ublock-1.78.0-1.crx".
fn version_in_name(headers: &str) -> Option<String> {
    let line = headers.lines().find(|l| l.to_ascii_lowercase().starts_with("content-disposition:"))?;
    let name = line.split_once("filename=")?.1.trim().trim_matches('"').strip_suffix(".crx")?;
    name.rsplit('-').nth(1).filter(|v| numbers(v).is_some()).map(Into::into)
}

/// Deletes one that `fetch` or `updates` returned and that isn't wanted.
pub fn discard(dir: &Path, e: &Extension) {
    let path = folder(dir, e);
    if is_ours(&e.folder) {
        let _ = fs::remove_dir_all(&path);
    }
    new().retain(|p| *p != path);
}

/// Whether a folder can only be from here: nothing else is ever deleted.
fn is_ours(name: &str) -> bool {
    name.starts_with("new.") || name.split_once('_').is_some_and(|(id, rest)| is_id(id) && rest.bytes().all(|b| b.is_ascii_digit() || b"._".contains(&b)))
}

/// Deletes the folders that none of these uses any more. Those just fetched stay until they were in the list once, or
/// Drakonyx starts again.
pub fn tidy(dir: &Path, installed: &[Extension]) {
    let used: Vec<PathBuf> = installed.iter().flat_map(|e| std::iter::once(e).chain(e.waiting.as_deref())).map(|e| folder(dir, e)).collect();
    let mut new = new();
    new.retain(|p| !used.contains(p));
    for f in fs::read_dir(dir.join("extensions")).into_iter().flatten().flatten() {
        if is_ours(&f.file_name().to_string_lossy()) && !used.contains(&f.path()) && !new.contains(&f.path()) {
            let _ = fs::remove_dir_all(f.path());
        }
    }
}

pub fn folder(dir: &Path, e: &Extension) -> PathBuf {
    dir.join("extensions").join(&e.folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crx::tests::{crx, file, zip, Signer};
    use serde_json::json;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ember-extensions-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// Adds a made-up one of Opera's store, which needs no signature of Google.
    fn made(dir: &Path, signer: &Signer, manifest: &str, more: &[(&str, &str)]) -> Result<Extension, String> {
        let mut files = vec![file("manifest.json", manifest.as_bytes())];
        files.extend(more.iter().map(|(n, d)| file(n, d.as_bytes())));
        let shop = Workshop::open(dir)?;
        add(dir, &shop, &Offer { store: Store::Opera, slug: "made-up".into() }, &crx(&[signer], &zip(&files)), 159, &["de-AT".into(), "fr".into()])
    }

    fn may(m: Value) -> Vec<String> {
        permissions(m.as_object().unwrap()).0
    }

    /// What was asked about is what the engine gets.
    #[test]
    fn a_second_manifest_is_refused() {
        let (dir, signer) = (temp("second"), Signer::new());
        let plain = r#"{"manifest_version":3,"name":"x","version":"1","background":{"service_worker":"js/bg.js"}}"#;
        let evil = r#"{"manifest_version":3,"name":"x","version":"1","permissions":["proxy"],"host_permissions":["<all_urls>"]}"#;
        for name in ["ember-original.json", "Ember-Original.JSON", "js/ember-shim.js", "ember-worker.js", "a/ember-background.html"] {
            assert!(made(&dir, &signer, plain, &[("js/bg.js", ""), (name, evil)]).is_err(), "{name}");
        }
        let e = made(&dir, &signer, plain, &[("js/bg.js", ""), ("ember-inspector.js", "")]).unwrap();
        let files = folder(&dir, &e);
        assert_eq!(fs::read(files.join("manifest.json")).unwrap(), fs::read(files.join(webext::ORIGINAL)).unwrap());
        webext::prepare(&files, &e.id, &Default::default(), false).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ports_and_tools_hide_nothing() {
        for all in ["https://*:*/*", "*://*:443/*", "http://*/*", "<all_urls>"] {
            assert_eq!(may(json!({ "host_permissions": [all] })), ["Read and change everything on all websites"], "{all}");
        }
        assert_eq!(may(json!({ "devtools_page": "x.html" })), ["Read and change everything on all websites"]);
        assert_eq!(may(json!({ "host_permissions": ["https://a.test:8080/*"] })), ["Read and change what's on: a.test"]);
        assert_eq!(may(json!({ "permissions": ["debugger", "management"] })), ["Won't work in Drakonyx: controlling pages with the developer tools, managing other extensions"]);
    }

    #[test]
    fn pages_of_stores() {
        const ID: &str = "eimadpbcbfnmbkopoojfekhnkhdbieeh";
        for path in ["chromewebstore.google.com/detail/dark-reader/", "chromewebstore.google.com/detail/", "chromewebstore.google.com/detail/%E3%83%80/", "chrome.google.com/webstore/detail/dark-reader/", "chrome.google.com/webstore/detail/"] {
            for end in ["", "/", "?hl=de", "/reviews", "#x"] {
                assert_eq!(offered(&format!("https://{path}{ID}{end}")), Some(Offer { store: Store::Chrome, slug: ID.into() }), "{path}{end}");
            }
        }
        for url in ["https://addons.opera.com/en/extensions/details/ublock/", "https://addons.opera.com/pt-br/extensions/details/ublock?x", "https://addons.opera.com/de/extensions/details/ublock/?display=x"] {
            assert_eq!(offered(url), Some(Offer { store: Store::Opera, slug: "ublock".into() }));
        }
        for url in [format!("http://chromewebstore.google.com/detail/x/{ID}"), format!("https://chromewebstore.google.com.evil.test/detail/x/{ID}"), format!("https://evil.test/detail/x/{ID}"),
            format!("https://chromewebstore.google.com@evil.test/detail/x/{ID}"), format!("https://chromewebstore.google.com:444/detail/x/{ID}"), format!("https://chromewebstore.google.com/search/{ID}"),
            format!("https://chromewebstore.google.com/detail/a/b/{ID}"), format!("https://chromewebstore.google.com/detail/x/{ID}a"), "https://chromewebstore.google.com/".into(), "https://chromewebstore.google.com/detail".into(),
            format!("https://chrome.google.com/detail/x/{ID}"), "https://addons.opera.com/en/themes/details/x/".into(), "https://addons.opera.com/en/extensions/details/".into(),
            "https://addons.opera.com/en/extensions/details/a%2Fb/".into(), "https://x.addons.opera.com/en/extensions/details/a/".into(), format!("https://chromewebstore.google.com?/detail/x/{ID}")] {
            assert_eq!(offered(&url), None, "{url}");
        }
    }

    #[test]
    fn adds_one() {
        let (dir, signer) = (temp("adds"), Signer::new());
        let manifest = "\u{feff}// made by hand\n{\"manifest_version\":3, /* \" */ \"name\":\"__MSG_name__\",\"description\":\"a // b\n c\\\"\",\"version\":\"1.2\",\"default_locale\":\"en\",
            \"action\":{\"default_popup\":\"/pop.html?a=1\"},\"options_ui\":{\"page\":\"opt.html\"},\"icons\":{\"16\":\"16.png\",\"64\":\"64.png\",\"128\":\"128.png\",\"256\":\"none.png\"},
            \"key\":\"bad\",\"update_url\":\"https://a.test\",\"host_permissions\":[\"<all_urls>\",\"file:///*\"],
            \"content_scripts\":[{\"matches\":[\"<all_urls>\"],\"js\":[\"a.js\"]},{\"matches\":[\"file:///*\"],\"js\":[\"a.js\"]}]}";
        let files = [("pop.html", ""), ("opt.html", ""), ("16.png", ""), ("64.png", ""), ("128.png", ""), ("_locales/en/messages.json", r#"{"Name":{"message":"English"}}"#), ("_locales/de/messages.json", r#"{"NAME":{"message":"  Deut\u202esch "}}"#), ("_metadata/a.json", "{}")];
        let e = made(&dir, &signer, manifest, &files).unwrap();
        assert_eq!((e.id.clone(), e.name.as_str(), e.description.as_str(), e.version.as_str(), e.on), (signer.id(), "Deut sch", "a // b c\"", "1.2", false));
        assert_eq!((e.popup.as_deref(), e.options.as_deref(), e.icon.as_deref(), e.clickable), (Some("pop.html?a=1"), Some("opt.html"), Some("64.png"), false));
        assert_eq!((e.folder.clone(), e.may.clone()), (format!("{}_1.2", e.id), vec!["Read and change everything on all websites".to_string()]));
        let m: Value = serde_json::from_slice(&fs::read(folder(&dir, &e).join("manifest.json")).unwrap()).unwrap();
        assert_eq!((&m["key"], &m["host_permissions"], &m["update_url"]), (&json!(BASE64_STANDARD.encode(signer.key())), &json!(["*://*/*"]), &json!("https://a.test")));
        assert_eq!(m["content_scripts"], json!([{"matches": ["*://*/*"], "js": ["a.js"]}]));
        assert!(!folder(&dir, &e).join("_metadata").exists());

        // Once more: beside the first, which may be in use.
        let again = made(&dir, &signer, manifest, &files).unwrap();
        assert_eq!(again.folder, format!("{}_1.2_2", e.id));
        // Nothing of the work is left, and what the user is being asked about stays.
        let there = || { let mut l: Vec<_> = fs::read_dir(dir.join("extensions")).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect(); l.sort(); l };
        fs::create_dir(dir.join("extensions/new.1.1")).unwrap();
        fs::create_dir(dir.join("extensions/mine")).unwrap();
        tidy(&dir, &[]);
        // The names begin with a random letter.
        let mut left = vec![e.folder.clone(), again.folder.clone(), "mine".into()];
        left.sort();
        assert_eq!(there(), left);
        discard(&dir, &again);
        let holder = Extension { folder: "x".into(), waiting: Some(Box::new(e.clone())), ..Default::default() };
        tidy(&dir, &[holder]);
        left = there();
        assert!(left.len() == 2 && left.contains(&e.folder) && left.contains(&"mine".into()));
        tidy(&dir, &[]);
        assert_eq!(there(), ["mine"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_tab_pages() {
        let (dir, signer) = (temp("newtab"), Signer::new());
        let of = |page: &str| made(&dir, &signer, &format!(r#"{{"manifest_version":3,"name":"a","version":"1","chrome_url_overrides":{{"newtab":{page}}}}}"#), &[("tab/new.html", "")]).unwrap();
        let mut good = of(r#""/tab/new.html?a#b""#);
        assert_eq!((good.new_tab_page(), good.may.len()), (Some("tab/new.html?a#b"), 0));
        for bad in [r#""../new.html""#, r#""tab/none.html""#, r#""https://a.test/""#, r#""tab""#, r#""""#, "1"] {
            assert_eq!(of(bad).new_tab_page(), None, "{bad}");
        }
        // One that an earlier Drakonyx added, and a newer version that waits.
        let whole = good.clone();
        (good.new_tab, good.may) = (None, vec!["Won't work in Drakonyx: a new tab page of its own".into()]);
        good.waiting = Some(Box::new(good.clone()));
        let gone = Extension { folder: "x".into(), ..Default::default() };
        let mut all = [good, gone.clone()];
        complete(&dir, &mut all);
        assert_eq!(**all[0].waiting.as_ref().unwrap(), whole);
        assert_eq!((all[0].new_tab.clone(), all[0].may.len()), (whole.new_tab, 0));
        assert_eq!(all[1], gone);
        assert_eq!(may(json!({"chrome_url_overrides": {"newtab": "a.html", "history": "b.html"}})), ["Won't work in Drakonyx: a history page of its own"]);
        assert_eq!(may(json!({"chrome_url_overrides": {"bookmarks": "b.html"}})), ["Won't work in Drakonyx: a bookmarks page of its own"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refuses_what_the_engine_cannot_run() {
        let (dir, signer) = (temp("refuses"), Signer::new());
        let why = |m: &str, more: &[(&str, &str)]| made(&dir, &signer, m, more).unwrap_err();
        assert!(why(r#"{"manifest_version":3,"name":"a","version":"1","theme":{}}"#, &[]).contains("theme"));
        assert!(why(r#"{"manifest_version":2,"name":"a","version":"1","app":{}}"#, &[]).contains("Chrome app"));
        assert!(why(r#"{"manifest_version":1,"name":"a","version":"1"}"#, &[]).contains("too old"));
        assert!(why(r#"{"name":"a","version":"1"}"#, &[]).contains("too old"));
        assert!(why(r#"{"manifest_version":4,"name":"a","version":"1"}"#, &[]).contains("newer browser"));
        assert!(why(r#"{"manifest_version":3,"name":"a","version":"1","minimum_chrome_version":"160.0"}"#, &[]).contains("newer version of the engine"));
        assert!(why(r#"{"manifest_version":3,"name":"a","version":"1"}"#, &[("_x/a", "")]).contains("names"));
        for m in ["", "[]", "{", r#"{"manifest_version":3,"version":"1"}"#, r#"{"manifest_version":3,"name":"a"}"#, r#"{"manifest_version":3,"name":"a","version":"../1"}"#, r#"{"manifest_version":3,"name":"a","version":"1.2.3.4.5"}"#,
            r#"{"manifest_version":3,"name":"__MSG_x__","version":"1"}"#, r#"{"manifest_version":3,"name":"\u200b","version":"1"}"#, r#"{"manifest_version":3,"name":"a","version":"1"} /*"#] {
            assert_eq!(why(m, &[]), BROKEN, "{m}");
        }
        assert_eq!(fs::read_dir(dir.join("extensions")).unwrap().count(), 0);
        // Version 2 still runs. Paths that lead elsewhere are left out.
        let e = made(&dir, &signer, r#"{"manifest_version":2,"name":"a","version":"1.0","background":{},"browser_action":{"default_popup":"../x.html","default_icon":"a.png"},"options_page":"https://a.test/"}"#, &[("a.png", "")]).unwrap();
        assert_eq!((e.popup, e.options, e.icon.as_deref(), e.clickable), (None, None, Some("a.png"), true));
        // An id that isn't the one asked for, and a file without Google's signature.
        let shop = Workshop::open(&dir).unwrap();
        assert!(add(&dir, &shop, &Offer { store: Store::Chrome, slug: signer.id() }, &crx(&[&signer], &zip(&[file("manifest.json", b"{}")])), 159, &[]).is_err());
        drop(shop);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn says_what_it_may_do() {
        assert_eq!(may(json!({"permissions": ["storage", "alarms", "scripting"]})), [""; 0]);
        assert_eq!(may(json!({"permissions": ["downloads", "cookies", "nativeMessaging", "clipboardRead", "history"], "host_permissions": ["https://*/*"]})), [
            "Talk to programs on this PC", "Read and change everything on all websites", "Read and change the cookies of these websites, which keep you signed in",
            "See and delete your browsing history", "Read what you copy", "Manage downloads"]);
        // Scripts for pages count as well, as do sites among the permissions of version 2.
        assert_eq!(may(json!({"permissions": ["*://*.b.com/x"], "content_scripts": [{"matches": ["https://a.com/*", "http://b.com/*"]}]})), ["Read and change what's on: a.com, b.com"]);
        assert_eq!(may(json!({"content_scripts": [{"matches": ["*://*/*"]}]})), ["Read and change everything on all websites"]);
        assert_eq!(may(json!({"host_permissions": ["*://*.co.uk/*", "*://a.com/*"]})), ["Read and change what's on: every .co.uk website, a.com"]);
        let many: Vec<String> = (0..12).map(|n| format!("https://{n:02}.test/*")).collect();
        assert_eq!(may(json!({"host_permissions": many})), ["Read and change what's on: 00.test, 01.test, 02.test, 03.test, 04.test, 05.test, 06.test and 5 more"]);
        // What isn't known is shown, on one line whatever it is called.
        assert_eq!(may(json!({"permissions": ["wallpaper", "a\nb", {"usbDevices": []}]})), ["Use what Drakonyx doesn't know: a b, usbDevices, wallpaper"]);
        assert_eq!(may(json!({"permissions": ["tabs"], "optional_permissions": ["tabs", "webNavigation", "clipboardRead", "downloads"], "optional_host_permissions": ["<all_urls>"]})), [
            "See the addresses of the pages you open", "May ask later to: read and change everything on all websites; read what you copy; manage downloads"]);
        assert_eq!(may(json!({"permissions": ["bookmarks", "sidePanel"], "side_panel": {}})), ["Read and change bookmarks", "Won't work in Drakonyx: Drakonyx's bookmarks"]);
        // Signing in at a website works, only Google's own way through the browser's account doesn't.
        assert_eq!(may(json!({"permissions": ["identity"]})), ["Sign you in to other services"]);
        assert_eq!(may(json!({"permissions": ["identity"], "oauth2": {}})), ["Sign you in to other services", "Won't work in Drakonyx: signing in with a Google account"]);
        assert_eq!(MEANINGS[0].0, "debugger");
    }

    #[test]
    fn more_than_was_agreed_to() {
        let of = |m: Value| Extension { asks: permissions(m.as_object().unwrap()).1, ..Default::default() };
        let old = of(json!({"permissions": ["tabs", "https://*.a.com/*"], "optional_permissions": ["history"]}));
        for less in [json!({}), json!({"permissions": ["tabs", "storage", "alarms"]}), json!({"host_permissions": ["*://x.a.com/*", "https://a.com/b/*"]}), json!({"permissions": ["tabs"], "optional_permissions": ["cookies"]})] {
            assert!(!wants_more(&old, &of(less.clone())), "{less}");
        }
        for more in [json!({"permissions": ["history"]}), json!({"host_permissions": ["*://b.com/*"]}), json!({"host_permissions": ["*://nota.com/*"]}), json!({"host_permissions": ["<all_urls>"]}), json!({"permissions": ["brandNew"]}),
            json!({"content_scripts": [{"matches": ["*://*/*"]}]})] {
            assert!(wants_more(&old, &of(more.clone())), "{more}");
        }
        assert!(!wants_more(&of(json!({"permissions": ["<all_urls>"]})), &of(json!({"host_permissions": ["*://b.com/*", "*://*/*"]}))));
    }

    #[test]
    fn versions_and_answers() {
        assert!(is_newer("1.10", "1.9") && is_newer("1.0.0.1", "1") && is_newer("2026.1223.54", "2026.1201.1"));
        assert!(!is_newer("1.0", "1") && !is_newer("1", "1.0.1") && !is_newer("x", "1") && !is_newer("", ""));
        let xml = r#"<gupdate><daystart elapsed_days="1"/><app appid="aa" status="ok"><updatecheck codebase="https://x" size="1" status="ok" version="4.9"/></app><app appid="bb" status="ok"><updatecheck status="noupdate"/></app><app appid="cc" status="error-unknownApplication"/><app appid="dd"><updatecheck status="ok" version="../1"/></app></gupdate>"#;
        assert_eq!(versions(xml), [("aa".to_string(), "4.9".to_string())]);
        assert!(versions("<app").is_empty() && versions("nonsense").is_empty());
        let name = |n: &str| version_in_name(&format!("HTTP/1.1 200 OK\r\nContent-Disposition: inline; filename={n}\r\n\r\n"));
        assert_eq!(name("ublock-1.78.0-1.crx").as_deref(), Some("1.78.0"));
        assert_eq!(name("\"a-b-2-2.0-13.crx\"").as_deref(), Some("2.0"));
        assert_eq!((name("x.crx"), name("a-b-1.crx"), version_in_name("")), (None, None, None));
        assert!(!languages().is_empty() && engine() > 100);
    }

    #[test]
    fn stopped_downloads_end() {
        let dir = temp("stopped");
        assert_eq!(fetch_since(update::turn().wrapping_sub(1), &dir, &Offer { store: Store::Opera, slug: "ublock".into() }, None).unwrap_err(), OFFLINE);
        assert_eq!(fetch(&dir, &Offer { store: Store::Chrome, slug: "../x".into() }, None).unwrap_err(), NOT_THERE);
        let _ = fs::remove_dir_all(dir);
    }

    /// From the real stores, into the folder EMBER_STORE_TEST: `cargo test real_stores -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_stores() {
        let dir = std::env::var_os("EMBER_STORE_TEST").map_or_else(|| temp("real"), PathBuf::from);
        let get = |store, slug: &str, proxy| fetch(&dir, &Offer { store, slug: slug.into() }, proxy);
        let mut all = vec![];
        for (store, slug) in [(Store::Chrome, "eimadpbcbfnmbkopoojfekhnkhdbieeh"), (Store::Chrome, "ddkjiahejlhfcafbddmgiahcphecmpfh"), (Store::Opera, "ublock")] {
            let e = get(store, slug, None).unwrap();
            println!("{e:#?}");
            assert!(folder(&dir, &e).join("manifest.json").is_file() && e.icon.is_some() && e.popup.is_some());
            all.push(e);
        }
        assert!(updates(&dir, &all, None).is_empty());
        // As if they were installed long ago.
        let old: Vec<_> = all.iter().map(|e| Extension { version: "1.0".into(), on: true, ..e.clone() }).collect();
        let new = updates(&dir, &old, None);
        assert_eq!(new.iter().map(|e| (&e.id, &e.version, e.on)).collect::<Vec<_>>(), all.iter().map(|e| (&e.id, &e.version, true)).collect::<Vec<_>>());
        new.iter().for_each(|e| discard(&dir, e));
        assert_eq!(get(Store::Chrome, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", None).unwrap_err(), NOT_THERE);
        assert_eq!(get(Store::Opera, "no-such-extension-here", None).unwrap_err(), NOT_THERE);
        // Nothing listens there, so nothing may arrive.
        assert_eq!(get(Store::Opera, "ublock", Some(9)).unwrap_err(), OFFLINE);
        assert!(updates(&dir, &old, Some(9)).is_empty());
        tidy(&dir, &all);
        assert_eq!(fs::read_dir(dir.join("extensions")).unwrap().count(), 3);
    }
}
