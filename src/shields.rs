//! Ad and tracker blocking, using Brave's `adblock` engine.

use crate::{address, security, store::write_atomic};
use adblock::{lists::{FilterSet, ParseOptions}, request::Request, resources::{PermissionMask, Resource}, Engine};
use std::{cell::RefCell, collections::{BTreeSet, VecDeque}, fs, io::{self, Write}, os::windows::process::CommandExt,
    path::{Path, PathBuf}, process::{Child, Command}, sync::{atomic::{AtomicU64, Ordering::SeqCst}, mpsc::Sender, Mutex},
    time::{Duration, UNIX_EPOCH}};

/// (file name, address, may use trusted scriptlets)
const LISTS: &[(&str, &str, bool)] = &[
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt", false),
    ("easyprivacy.txt", "https://easylist.to/easylist/easyprivacy.txt", false),
    ("ubo-filters.txt", "https://ublockorigin.github.io/uAssets/filters/filters.min.txt", true),
    ("ubo-privacy.txt", "https://ublockorigin.github.io/uAssets/filters/privacy.min.txt", true),
    ("ubo-unbreak.txt", "https://ublockorigin.github.io/uAssets/filters/unbreak.min.txt", true),
    ("brave.txt", "https://raw.githubusercontent.com/brave/adblock-lists/master/brave-lists/brave-specific.txt", true),
];
const RESOURCES: (&str, &str) =
    ("resources.json", "https://raw.githubusercontent.com/brave/adblock-resources/master/dist/resources.json");
const REFRESH: Duration = Duration::from_secs(4 * 24 * 3600);
/// Far more than any real list needs, so a bad address can't fill the disk or the memory.
const MAX_SIZE: u64 = 20 * 1024 * 1024;

/// A list the user can add with one click.
pub struct Extra {
    pub name: &'static str,
    pub url: &'static str,
}

/// The two malware lists are the variants of plain `||host^` rules: the usual ones are bare host names or,
/// with every single address in them, a hundred times as big.
pub const EXTRAS: &[Extra] = &[
    Extra { name: "Cookie notices (EasyList Cookie)", url: "https://secure.fanboy.co.nz/fanboy-cookiemonster.txt" },
    Extra { name: "Cookie notices (uBlock Origin)", url: "https://ublockorigin.github.io/uAssets/filters/annoyances-cookies.txt" },
    Extra { name: "Annoyances, with cookie notices and social buttons (Fanboy)", url: "https://easylist.to/easylist/fanboy-annoyance.txt" },
    Extra { name: "Annoyances (uBlock Origin)", url: "https://ublockorigin.github.io/uAssets/filters/annoyances.min.txt" },
    Extra { name: "Social buttons (Fanboy)", url: "https://easylist.to/easylist/fanboy-social.txt" },
    Extra { name: "Malware sites (URLhaus)", url: "https://malware-filter.gitlab.io/malware-filter/urlhaus-filter-agh-online.txt" },
    Extra { name: "Phishing sites (OpenPhish, PhishTank)", url: "https://malware-filter.gitlab.io/malware-filter/phishing-filter-agh.txt" },
    Extra { name: "Risky and fake download sites (uBlock Origin)", url: "https://ublockorigin.github.io/uAssets/filters/badware.min.txt" },
    Extra { name: "Chinese (EasyList China)", url: "https://easylist-downloads.adblockplus.org/easylistchina.txt" },
    Extra { name: "Dutch (EasyList Dutch)", url: "https://easylist-downloads.adblockplus.org/easylistdutch.txt" },
    Extra { name: "French (Liste FR)", url: "https://easylist-downloads.adblockplus.org/liste_fr.txt" },
    Extra { name: "German (EasyList Germany)", url: "https://easylist.to/easylistgermany/easylistgermany.txt" },
    Extra { name: "Italian (EasyList Italy)", url: "https://easylist-downloads.adblockplus.org/easylistitaly.txt" },
    Extra { name: "Japanese (AdGuard Japanese)", url: "https://filters.adtidy.org/extension/ublock/filters/7.txt" },
    Extra { name: "Nordic (Dandelion Sprout)", url: "https://easylist-downloads.adblockplus.org/dandelion_sprouts_nordic_filters.txt" },
    Extra { name: "Polish (EasyList Polish)", url: "https://easylist-downloads.adblockplus.org/easylistpolish.txt" },
    Extra { name: "Portuguese (EasyList Portuguese)", url: "https://easylist-downloads.adblockplus.org/easylistportuguese.txt" },
    Extra { name: "Russian and Ukrainian (RU AdList)", url: "https://easylist-downloads.adblockplus.org/ruadlist.txt" },
    Extra { name: "Spanish (EasyList Spanish)", url: "https://easylist-downloads.adblockplus.org/easylistspanish.txt" },
];

const MY_RULES: &str = "\
! Your own blocking rules, one per line. Lines that start with ! are notes and do nothing.
! These are written the same way as in uBlock Origin and Adblock Plus. Some examples:
!
!   ads.example.com                 block everything from this address, on every site
!   ||example.com/banner^           block addresses that start like this
!   @@||example.com^                never block anything from example.com
!   example.com##.newsletter        hide the parts of example.com that have the class \"newsletter\"
!
! Save this file, then have Ember load the block lists again.

";

pub enum Verdict {
    Allow,
    Block,
    /// Serve this harmless stand-in (mime type, body) so the page keeps working.
    Replace(String, Vec<u8>),
}

#[derive(Default)]
pub struct Shields {
    engine: RefCell<Option<Engine>>,
    pub off: RefCell<BTreeSet<String>>,
    /// Off on every site.
    pub all_off: std::cell::Cell<bool>,
    /// Sites on the block lists that the user opened anyway, until Ember closes.
    pub passed: RefCell<BTreeSet<String>>,
}

/// Compiled filters, built on a worker thread.
pub struct Compiled {
    rules: Vec<u8>,
    resources: Vec<Resource>,
}

impl Shields {
    pub fn install(&self, c: Compiled) {
        let mut engine = Engine::default();
        if engine.deserialize(&c.rules).is_ok() {
            engine.use_resources(c.resources);
            *self.engine.borrow_mut() = Some(engine);
        }
    }

    pub fn ready(&self) -> bool {
        self.engine.borrow().is_some()
    }

    pub fn enabled_for(&self, page: &str) -> bool {
        !self.all_off.get() && self.wanted_on(page)
    }

    /// The user hasn't turned the shield off for this site. Protections other than blocking go by this alone.
    pub fn wanted_on(&self, page: &str) -> bool {
        address::host(page).is_none_or(|h| !self.off.borrow().contains(&h))
    }

    /// A window that `page` opens would show an ad, by the lists' rules for windows. Windows of the same site and for signing in never count.
    pub fn ad_window(&self, url: &str, page: &str) -> bool {
        let engine = self.engine.borrow();
        let Some(engine) = engine.as_ref().filter(|_| self.enabled_for(page) && !security::sign_in(url)) else { return false };
        Request::new(url, page, "popup", "get").is_ok_and(|r| r.is_third_party && engine.check_network_request(&r).should_block())
    }

    /// The page itself is on the block lists: an ad, or a dangerous site if the user added such a list.
    pub fn stops(&self, url: &str) -> bool {
        let engine = self.engine.borrow();
        let Some(engine) = engine.as_ref().filter(|_| self.enabled_for(url)) else { return false };
        if address::host(url).is_none_or(|h| self.passed.borrow().contains(&h)) {
            return false;
        }
        let ask = |kind| Request::new(url, url, kind, "get").ok().map(|r| engine.check_network_request_subset(&r, false, true));
        // The lists say which of these sites people open on purpose as exceptions for windows.
        ask("document").is_some_and(|r| r.should_block()) && ask("popup").is_none_or(|r| r.exception.is_none())
    }

    /// The user wants to see this address although it is on the lists.
    pub fn pass(&self, url: &str) {
        self.passed.borrow_mut().extend(address::host(url));
    }

    pub fn check(&self, url: &str, page: &str, kind: &str) -> Verdict {
        let engine = self.engine.borrow();
        let Some(engine) = engine.as_ref().filter(|_| self.enabled_for(page)) else { return Verdict::Allow };
        let Ok(req) = Request::new(url, page, kind, "get") else { return Verdict::Allow };
        // A listed site that the user opened anyway needs its own files. Others stay blocked on it.
        if !req.is_third_party && address::host(page).is_some_and(|h| self.passed.borrow().contains(&h)) {
            return Verdict::Allow;
        }
        let r = engine.check_network_request(&req);
        if !r.should_block() {
            return Verdict::Allow;
        }
        r.redirect.as_deref().and_then(decode_data_url).map_or(Verdict::Block, |(m, b)| Verdict::Replace(m, b))
    }

    /// Script that hides the ad boxes known for `page`.
    pub fn page_script(&self, page: &str) -> Option<String> {
        let engine = self.engine.borrow();
        let engine = engine.as_ref().filter(|_| self.enabled_for(page))?;
        let js = hide_script(engine.url_cosmetic_resources(page).hide_selectors.iter());
        (!js.is_empty()).then_some(js)
    }

    /// Script that disarms known ad code. It must run before the page's own scripts,
    /// and does nothing in documents from another host (such as embedded frames).
    pub fn early_script(&self, page: &str) -> Option<String> {
        let engine = self.engine.borrow();
        let engine = engine.as_ref().filter(|_| self.enabled_for(page))?;
        let code = engine.url_cosmetic_resources(page).injected_script;
        let host = serde_json::to_string(&address::host(page)?).ok()?;
        (!code.is_empty()).then(|| {
            // `scriptletGlobals` is the shared state uBlock's scriptlets expect to find.
            format!("if(location.hostname==={host})(()=>{{const scriptletGlobals={{}};try{{\n{code}\n}}catch{{}}}})()")
        })
    }

    /// Hides generic ad boxes, given the `[classes, ids]` JSON that `COLLECT` returned.
    pub fn generic_script(&self, page: &str, names: &str) -> Option<String> {
        let engine = self.engine.borrow();
        let engine = engine.as_ref().filter(|_| self.enabled_for(page))?;
        let (classes, ids): (Vec<String>, Vec<String>) = serde_json::from_str(names).ok()?;
        let r = engine.url_cosmetic_resources(page);
        if r.generichide {
            return None;
        }
        let js = hide_script(engine.hidden_class_id_selectors(classes, ids, &r.exceptions).iter());
        (!js.is_empty()).then_some(js)
    }
}

pub const COLLECT: &str = "(()=>{const c=new Set,i=new Set;for(const e of document.querySelectorAll('[class],[id]')){\
if(e.id&&i.size<5000)i.add(e.id);if(c.size<5000)for(const n of e.classList)c.add(n)}return[[...c],[...i]]})()";

// A constructed stylesheet is used because a page's own content policy can't refuse it.
fn hide_script<'a>(selectors: impl Iterator<Item = &'a String>) -> String {
    let css: String = selectors.map(|s| format!("{s}{{display:none!important}}\n")).collect();
    if css.is_empty() {
        return css;
    }
    format!(
        "try{{const s=new CSSStyleSheet;s.replaceSync({});document.adoptedStyleSheets=[...document.adoptedStyleSheets,s]}}catch{{}}\n",
        serde_json::to_string(&css).unwrap_or_default()
    )
}

fn decode_data_url(url: &str) -> Option<(String, Vec<u8>)> {
    use base64::Engine as _;
    let (mime, body) = url.strip_prefix("data:")?.split_once(";base64,")?;
    Some((mime.into(), base64::engine::general_purpose::STANDARD.decode(body).ok()?))
}

/// The user's own rules.
pub fn rules_file(dir: &Path) -> PathBuf {
    dir.join("filters").join("my-rules.txt")
}

/// Creates that file with a short explanation in it, unless it is already there.
pub fn make_rules_file(dir: &Path) -> io::Result<PathBuf> {
    let path = rules_file(dir);
    fs::create_dir_all(dir.join("filters"))?;
    match fs::File::create_new(&path) {
        Ok(mut f) => f.write_all(MY_RULES.replace('\n', "\r\n").as_bytes())?,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    Ok(path)
}

/// The address of a block list as it is to be kept, if it can be one. Only HTTPS: whoever can change
/// a list on its way here can break any site.
pub fn valid_list_url(s: &str) -> Option<String> {
    let s = s.trim();
    let rest = s.get(..8).filter(|p| p.eq_ignore_ascii_case("https://")).map(|_| &s[8..])?;
    let rest = address::without_fragment(rest);
    let (authority, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let (host, port) = authority.split_once(':').unwrap_or((authority, "443"));
    let label = |l: &str| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    let ok = s.len() <= 2000 && host.contains('.') && host.split('.').all(label) && port.parse::<u16>().is_ok_and(|p| p > 0)
        && !path.contains(|c: char| c.is_whitespace() || c.is_control() || "\"<>\\^`{|}".contains(c));
    let path: String = path.bytes().map(|b| if b.is_ascii() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let port = if port == "443" { String::new() } else { format!(":{port}") };
    ok.then(|| format!("https://{}{port}{}{path}", host.to_ascii_lowercase(), if path.starts_with('/') { "" } else { "/" }))
}

/// FNV-1a: names files and notices changes, for which it needs to be stable but not secret.
fn hash(data: &[u8]) -> u128 {
    data.iter().fold(0x6c62272e07bb014262b821756295c58d, |h, b| (h ^ *b as u128).wrapping_mul(0x1000000000000000000013b))
}

/// One block list: its file in the filters folder, its address, and whether it may use trusted scriptlets.
struct List {
    file: String,
    url: String,
    trusted: bool,
}

/// The built-in lists, then the user's.
fn all_lists(extra: &[String]) -> Vec<List> {
    let mut all: Vec<List> = LISTS.iter().map(|l| List { file: l.0.into(), url: l.1.into(), trusted: l.2 }).collect();
    for url in extra.iter().filter_map(|u| valid_list_url(u)) {
        if all.iter().all(|l| l.url != url) {
            all.push(List { file: format!("extra-{:032x}.txt", hash(url.as_bytes())), url, trusted: false });
        }
    }
    all
}

/// Lets only the newest of several loads finish: they take turns, and an older one gives up.
struct Turns {
    newest: AtomicU64,
    busy: Mutex<()>,
}

impl Turns {
    const fn new() -> Self {
        Self { newest: AtomicU64::new(0), busy: Mutex::new(()) }
    }
}

/// Fetches each address into its file, and says which ones arrived. To stop early when the second argument says so.
type Fetch<'a> = &'a dyn Fn(&[(String, PathBuf)], &dyn Fn() -> bool) -> Vec<bool>;

/// Sends the saved filters at once, then newer ones if a list is missing or old, or if the lists or the user's
/// rules changed since. `lists` are the addresses the user added. `again` is for when they were just changed:
/// the saved filters are then not even used to begin with. A newer call puts an end to an earlier one.
/// `proxy` is the port of the VPN's proxy, if there is one.
pub fn load_in_background(dir: &Path, lists: Vec<String>, proxy: Option<u16>, again: bool, tx: Sender<Compiled>, wake: impl Fn() + Send + 'static) {
    static TURNS: Turns = Turns::new();
    start(&TURNS, dir, lists, again, move |jobs, stop| download(jobs, proxy, stop), move |c| {
        let _ = tx.send(c);
        wake();
    });
}

fn start(turns: &'static Turns, dir: &Path, lists: Vec<String>, again: bool,
    fetch: impl Fn(&[(String, PathBuf)], &dyn Fn() -> bool) -> Vec<bool> + Send + 'static, send: impl Fn(Compiled) + Send + 'static) {
    let dir = dir.join("filters");
    // Taken here and not on the thread, so that the last call is the newest.
    let turn = turns.newest.fetch_add(1, SeqCst) + 1;
    std::thread::spawn(move || {
        let _busy = turns.busy.lock().unwrap_or_else(|e| e.into_inner());
        load(&dir, &all_lists(&lists), again, &fetch, &send, &|| turns.newest.load(SeqCst) != turn);
    });
}

fn load(dir: &Path, lists: &[List], again: bool, fetch: Fetch, send: &dyn Fn(Compiled), stop: &dyn Fn() -> bool) {
    if stop() {
        return;
    }
    let _ = fs::create_dir_all(dir);
    tidy(dir, lists);
    let send = |rules| send(Compiled { rules, resources: read_resources(dir) });
    let engine = dir.join("engine.dat");
    let saved = fs::read(&engine).ok().filter(|r| Engine::default().deserialize(r).is_ok());
    let current = saved.as_ref().is_some_and(|r| fs::read_to_string(dir.join("engine.key")).is_ok_and(|k| k == key(dir, lists, r)));
    // Even outdated filters are better than none while the browser starts.
    if let Some(rules) = saved.filter(|_| !again) {
        send(rules);
    }
    // Compiles before anything is downloaded, so a removed list or a new rule doesn't have to wait for that.
    let build = || {
        let print = fingerprint(dir, lists);
        let Some(rules) = compile(dir, lists).filter(|_| !stop()) else { return };
        // The key names this exact engine, so after a crash between the two it doesn't fit and all is done again.
        if write_atomic(&engine, &rules).is_ok() {
            let _ = write_atomic(&dir.join("engine.key"), format!("{print:x} {:x}", hash(&rules)).as_bytes());
        }
        send(rules);
    };
    if again || !current {
        build();
    }
    let part = |file: &str| dir.join(format!("{file}.{}.part", std::process::id()));
    let wanted: Vec<_> = lists.iter().map(|l| (l.file.as_str(), l.url.as_str())).chain([RESOURCES])
        .filter(|(file, _)| !is_fresh(&dir.join(file))).collect();
    if wanted.is_empty() || stop() {
        return;
    }
    let jobs: Vec<_> = wanted.iter().map(|(file, url)| (url.to_string(), part(file))).collect();
    let arrived = fetch(&jobs, stop);
    let mut changed = false;
    // What arrived is kept even if this load is no longer wanted: the next one then needn't fetch it.
    for (((file, _), (_, part)), arrived) in wanted.iter().zip(&jobs).zip(arrived) {
        if arrived && is_good(part, *file == RESOURCES.0) && fs::rename(part, dir.join(file)).is_ok() {
            changed = true;
        } else {
            let _ = fs::remove_file(part);
        }
    }
    if changed && !stop() {
        build();
    }
}

/// Deletes the lists that were removed, and what a crash left behind.
fn tidy(dir: &Path, lists: &[List]) {
    let _ = fs::remove_file(dir.join("updated")); // of earlier versions, which had one date for all lists
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(name) = entry.file_name().into_string() else { continue };
        let removed = name.starts_with("extra-") && name.ends_with(".txt") && lists.iter().all(|l| l.file != name);
        // Recent ones may belong to another Ember that is running.
        let left = name.ends_with(".part") && age(&entry.path()).is_none_or(|a| a > Duration::from_secs(3600));
        if removed || left {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// None if there is no such file, or if it is from the future: the clock was wrong once.
fn age(file: &Path) -> Option<Duration> {
    fs::metadata(file).ok()?.modified().ok()?.elapsed().ok()
}

fn is_fresh(file: &Path) -> bool {
    age(file).is_some_and(|a| a < REFRESH)
}

/// Changes whenever something the engine is made from does.
fn fingerprint(dir: &Path, lists: &[List]) -> u128 {
    let mut all = format!("{}\n", env!("CARGO_PKG_VERSION"));
    for l in lists {
        let meta = fs::metadata(dir.join(&l.file)).ok();
        let time = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok());
        all += &format!("{} {} {:?} {:?}\n", l.url, l.trusted, meta.map(|m| m.len()), time);
    }
    let mut all = all.into_bytes();
    all.extend(fs::read(dir.join("my-rules.txt")).unwrap_or_default());
    hash(&all)
}

fn key(dir: &Path, lists: &[List], engine: &[u8]) -> String {
    format!("{:x} {:x}", fingerprint(dir, lists), hash(engine))
}

/// Whether a download is what was asked for, and not the page of a hotel's Wi-Fi or an error message.
fn is_good(file: &Path, resources: bool) -> bool {
    if !fs::metadata(file).is_ok_and(|m| m.len() <= MAX_SIZE) {
        return false;
    }
    let Ok(data) = fs::read(file) else { return false };
    if resources {
        return serde_json::from_slice::<Vec<Resource>>(&data).is_ok_and(|r| !r.is_empty());
    }
    let text = String::from_utf8_lossy(&data);
    let mut lines = text.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(first) = lines.next() else { return false };
    let note = |l: &str| l.starts_with(['!', '[']) || l.starts_with('#') && !l.starts_with("##");
    // Rules have no spaces near their start, unlike sentences; and none starts like a web page or JSON.
    let rule = |l: &str| !l.starts_with(['<', '{']) && l.len() > 3 && (!l.contains(' ') || l.contains("##") || l.contains("#@#") || as_host(l).is_some());
    // A picture or a program has such bytes from the start; a few real lists have one somewhere.
    !data[..data.len().min(1000)].contains(&0) && (note(first) || rule(first)) && (rule(first) && !note(first) || lines.any(|l| !note(l) && rule(l)))
}

/// uBlock Origin's helpers, which most `+js(...)` and `$redirect` rules rely on.
/// Regenerate with tools/update-scriptlets.mjs.
const BUILT_IN: &[u8] = include_bytes!("../assets/scriptlets.json");

fn read_resources(dir: &Path) -> Vec<Resource> {
    let mut all: Vec<Resource> = serde_json::from_slice(BUILT_IN).unwrap_or_default();
    let brave = fs::read(dir.join(RESOURCES.0)).ok().and_then(|b| serde_json::from_slice::<Vec<Resource>>(&b).ok());
    all.extend(brave.unwrap_or_default());
    all
}

/// None if there is nothing to compile.
fn compile(dir: &Path, lists: &[List]) -> Option<Vec<u8>> {
    let mut set = FilterSet::new(false);
    let mut any = false;
    for l in lists {
        if let Ok(data) = fs::read(dir.join(&l.file)) {
            let text = String::from_utf8_lossy(&data);
            let permissions = if l.trusted { PermissionMask::from_bits(1) } else { PermissionMask::default() };
            let text = if l.file.starts_with("extra-") { with_hosts(&text) } else { text.into_owned() };
            set.add_filter_list(text, ParseOptions { permissions, ..Default::default() });
            any = true;
        }
    }
    if let Ok(data) = fs::read(dir.join("my-rules.txt")) {
        let text = with_hosts(&String::from_utf8_lossy(&data));
        any |= text.lines().any(|l| !l.trim().is_empty() && !l.starts_with('!'));
        set.add_filter_list(text, ParseOptions::default());
    }
    any.then(|| Engine::new_with_filter_set(set).serialize())
}

/// Turns lines that are just a host name, or a line of a hosts file, into rules that block that host. The
/// engine would take a bare "t.co" for a part of any address, and so block "reddit.com" too.
fn with_hosts(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 1024);
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        match as_host(line) {
            Some(host) => { out.push_str("||"); out.push_str(host); out.push('^') }
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

fn as_host(line: &str) -> Option<&str> {
    let mut words = line.split('#').next()?.split_whitespace();
    let host = match (words.next()?, words.next(), words.next()) {
        (host, None, _) if !line.contains('#') => host,
        ("0.0.0.0" | "127.0.0.1" | "::" | "::1", Some(host), None) => host,
        _ => return None,
    };
    let label = |l: &str| !l.is_empty() && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    // "_banner.gif" is a part of an address.
    (host.contains('.') && host != "0.0.0.0" && !host.starts_with('_') && host.split('.').all(label)).then_some(host)
}

/// Uses the curl.exe that ships with Windows, so no TLS stack is built into the browser.
/// By its full path, so that no other program can take its place.
pub fn curl() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32\\curl.exe")
}

/// A few at a time, as many lists share a server that would turn some away. Each gets a second chance.
fn download(jobs: &[(String, PathBuf)], proxy: Option<u16>, stop: &dyn Fn() -> bool) -> Vec<bool> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let curl = curl();
    let start = |(url, part): &(String, PathBuf)| Command::new(&curl)
        // "globoff": or curl would take brackets in an address for a pattern, and fetch many.
        .args(["-q", "--fail", "--silent", "--globoff", "--location", "--max-redirs", "5", "--proto", "=https", "--proto-redir", "=https",
            "--compressed", "--max-time", "90"])
        .args(proxy.iter().flat_map(|p| ["--proxy".into(), format!("socks5h://127.0.0.1:{p}"), "--noproxy".into(), String::new()]))
        .arg("-o").arg(part).arg(url).creation_flags(CREATE_NO_WINDOW).spawn();
    let mut arrived = vec![false; jobs.len()];
    let mut waiting: VecDeque<(usize, bool)> = (0..jobs.len()).map(|n| (n, true)).collect();
    let mut running: Vec<(usize, bool, Child)> = vec![];
    while !waiting.is_empty() || !running.is_empty() {
        while running.len() < 6 && !stop() {
            let Some((n, retry)) = waiting.pop_front() else { break };
            if let Ok(child) = start(&jobs[n]) {
                running.push((n, retry, child));
            }
        }
        std::thread::sleep(Duration::from_millis(50));
        let stop = stop();
        running.retain_mut(|(n, retry, child)| {
            let too_big = fs::metadata(&jobs[*n].1).is_ok_and(|m| m.len() > MAX_SIZE);
            match child.try_wait() {
                Ok(None) if !stop && !too_big => return true,
                Ok(Some(status)) => arrived[*n] = status.success() && !too_big,
                _ => {
                    // Waits for its end too, so that the file is free again.
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
            if !arrived[*n] && *retry && !too_big {
                waiting.push_back((*n, false));
            }
            false
        });
        if stop {
            break;
        }
    }
    arrived
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shields(rules: &str) -> Shields {
        let s = Shields::default();
        let rules = Engine::new_with_list_text(rules).serialize();
        s.install(Compiled { rules, resources: vec![] });
        s
    }

    #[test]
    fn blocks_only_matching_requests() {
        let s = shields("||ads.test^$third-party\n@@||ads.test/ok.js");
        let page = "https://news.test/";
        assert!(matches!(s.check("https://ads.test/a.js", page, "script"), Verdict::Block));
        assert!(matches!(s.check("https://ads.test/ok.js", page, "script"), Verdict::Allow));
        assert!(matches!(s.check("https://news.test/a.js", page, "script"), Verdict::Allow));
    }

    #[test]
    fn can_be_turned_off_per_site() {
        let s = shields("||ads.test^\nnews.test##.promo");
        s.off.borrow_mut().insert("news.test".into());
        assert!(matches!(s.check("https://ads.test/a.js", "https://news.test/", "script"), Verdict::Allow));
        assert!(matches!(s.check("https://ads.test/a.js", "https://other.test/", "script"), Verdict::Block));
        assert!(s.page_script("https://news.test/").is_none());
    }

    #[test]
    fn can_be_turned_off_everywhere() {
        let s = shields("||ads.test^\n||ads.test^$popup\nnews.test##.promo\n##.ad-box");
        s.all_off.set(true);
        assert!(!s.enabled_for(PAGE) && !s.enabled_for("about:blank"));
        assert!(matches!(s.check("https://ads.test/a.js", PAGE, "script"), Verdict::Allow));
        assert!(s.page_script(PAGE).is_none() && s.early_script(PAGE).is_none() && s.generic_script(PAGE, r#"[["ad-box"],[]]"#).is_none());
        assert!(!s.ad_window("https://ads.test/", PAGE) && !s.stops("https://ads.test/"));
        s.all_off.set(false);
        assert!(s.page_script(PAGE).is_some() && s.ad_window("https://ads.test/", PAGE) && s.stops("https://ads.test/"));
    }

    #[test]
    fn ad_windows() {
        let s = shields("||ads.test^$popup\n/popads/*$popup\n||google.com^$popup\n||page.test^\n||pics.test^$image\n@@||ads.test/good$popup");
        let ad = |url: &str| s.ad_window(url, PAGE);
        assert!(ad("https://ads.test/x") && ad("https://x.ads.test/") && ad("http://other.test/popads/1") && ad("https://www.google.com/"));
        for fine in ["https://accounts.google.com/o/oauth2", "https://news.test/popads/1", "https://www.news.test/popads/1", "https://pics.test/", "https://page.test/",
            "https://ads.test/good", "https://other.test/", "about:blank", "", "junk"] {
            assert!(!ad(fine), "{fine}");
        }
        s.off.borrow_mut().insert("news.test".into());
        assert!(!ad("https://ads.test/x"));
    }

    #[test]
    fn stops_listed_pages() {
        let s = shields("||ads.test^\n||bad.test^$document\n||cdn.test^$third-party\n||all.test/x$all\n||tool.test^\n@@||tool.test^$popup\n/banner/");
        for (url, stopped) in [("https://ads.test/", true), ("https://a.ads.test/x", true), ("https://bad.test/", true), ("https://all.test/x", true),
            ("https://cdn.test/", false), ("https://tool.test/", false), ("https://fine.test/banner/", false), ("about:blank", false)] {
            assert_eq!(s.stops(url), stopped, "{url}");
        }
        s.pass("https://ads.test/x");
        assert!(!s.stops("https://ads.test/") && s.stops("https://a.ads.test/"));
        assert!(matches!(s.check("https://ads.test/style.css", "https://ads.test/x", "stylesheet"), Verdict::Allow));
        assert!(matches!(s.check("https://cdn.test/a.js", "https://ads.test/x", "script"), Verdict::Block));
        assert!(matches!(s.check("https://ads.test/a.js", "https://fine.test/", "script"), Verdict::Block));
        s.off.borrow_mut().insert("bad.test".into());
        assert!(!s.stops("https://bad.test/"));
    }

    #[test]
    fn hides_ad_boxes() {
        let s = shields("news.test##.promo\n##.ad-box");
        assert!(s.page_script("https://news.test/").unwrap().contains(".promo"));
        let js = s.generic_script("https://news.test/", r#"[["ad-box","text"],[]]"#).unwrap();
        assert!(js.contains(".ad-box") && !js.contains(".text"));
    }

    #[test]
    fn decodes_stand_ins() {
        assert_eq!(decode_data_url("data:text/plain;base64,aGk="), Some(("text/plain".into(), b"hi".to_vec())));
    }

    #[test]
    fn helper_scripts_are_available() {
        let mut set = FilterSet::new(false);
        let trusted = ParseOptions { permissions: PermissionMask::from_bits(1), ..Default::default() };
        set.add_filter_list("news.test##+js(set, ads.on, false)\nnews.test##+js(trusted-rpfr, a, b)\n\
            ||ads.test/a.js$script,redirect=noopjs".to_string(), trusted);
        let s = Shields::default();
        s.install(Compiled { rules: Engine::new_with_filter_set(set).serialize(), resources: read_resources(Path::new("none")) });
        let js = s.early_script("https://news.test/").unwrap();
        assert!(js.contains(r#"setConstant("ads.on", "false")"#) && js.contains("function safeSelf"), "{js}");
        assert!(js.contains("trustedReplaceFetchResponse("));
        assert!(matches!(s.check("https://ads.test/a.js", "https://news.test/", "script"), Verdict::Replace(..)));
        assert!(s.early_script("https://other.test/").is_none());
    }

    const PAGE: &str = "https://news.test/";
    const COOKIES: &str = "https://lists.test/cookies.txt";

    /// A new empty folder, as Ember's data folder.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ember-shields-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("filters")).unwrap();
        dir
    }

    /// Answers as the internet would: with a rule against `builtin.test`, or what `special` says for an address.
    fn answer(url: &str, special: &[(&str, &str)]) -> Option<String> {
        match special.iter().find(|s| s.0 == url) {
            Some((_, "")) => None,
            Some((_, text)) => Some(text.to_string()),
            None if url == RESOURCES.1 => Some(String::from_utf8(BUILT_IN.to_vec()).unwrap()),
            None => Some("! Title: A list\n||builtin.test^\n".into()),
        }
    }

    /// Runs one load to its end. Returns the filters it sent and the addresses it fetched.
    fn run(dir: &Path, lists: &[&str], again: bool, special: &[(&str, &str)]) -> (Vec<Shields>, Vec<String>) {
        let (sent, asked) = (RefCell::new(vec![]), RefCell::new(vec![]));
        let lists: Vec<String> = lists.iter().map(|l| l.to_string()).collect();
        load(&dir.join("filters"), &all_lists(&lists), again, &|jobs, _| jobs.iter().map(|(url, part)| {
            asked.borrow_mut().push(url.clone());
            answer(url, special).is_some_and(|t| fs::write(part, t).is_ok())
        }).collect(), &|c| {
            let s = Shields::default();
            s.install(c);
            sent.borrow_mut().push(s);
        }, &|| false);
        (sent.into_inner(), asked.into_inner())
    }

    fn blocks(s: &Shields, host: &str) -> bool {
        !matches!(s.check(&format!("https://{host}/a.js"), PAGE, "script"), Verdict::Allow)
    }

    fn make_old(file: &Path) {
        fs::File::options().write(true).open(file).unwrap().set_modified(std::time::SystemTime::now() - 2 * REFRESH).unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        fs::read_dir(dir.join("filters")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect()
    }

    #[test]
    fn downloads_only_what_is_missing_or_old() {
        let dir = folder("missing");
        let (sent, asked) = run(&dir, &[], false, &[]);
        assert_eq!((sent.len(), asked.len()), (1, LISTS.len() + 1));
        assert!(blocks(&sent[0], "builtin.test"));
        let (sent, asked) = run(&dir, &[], false, &[]);
        assert!(sent.len() == 1 && asked.is_empty() && blocks(&sent[0], "builtin.test"));
        // One old list is fetched again; if that fails, the old copy stays and is tried again next time.
        make_old(&dir.join("filters/easylist.txt"));
        for _ in 0..2 {
            let (sent, asked) = run(&dir, &[], false, &[(LISTS[0].1, "")]);
            assert!(asked == [LISTS[0].1] && blocks(sent.last().unwrap(), "builtin.test"));
        }
        let (sent, _) = run(&dir, &[], false, &[(LISTS[0].1, "||newer.test^")]);
        assert!(sent.len() == 2 && !blocks(&sent[0], "newer.test") && blocks(&sent[1], "newer.test"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn extra_lists_come_and_go() {
        let dir = folder("extra");
        let web = [(COOKIES, "! Title: Cookies\n||cookies.test^\nbare.test\n0.0.0.0 hosts.test # note\n")];
        run(&dir, &[], false, &[]);
        let (sent, asked) = run(&dir, &[COOKIES, COOKIES, "http://lists.test/no.txt"], true, &web);
        let last = sent.last().unwrap();
        assert_eq!(asked, [COOKIES]);
        assert!(["cookies.test", "bare.test", "hosts.test", "builtin.test"].iter().all(|h| blocks(last, h)));
        assert!(!blocks(last, "notbare.test"));
        let (sent, asked) = run(&dir, &[], true, &web);
        assert!(sent.len() == 1 && asked.is_empty() && !blocks(&sent[0], "cookies.test") && blocks(&sent[0], "builtin.test"));
        assert!(names(&dir).iter().all(|n| !n.starts_with("extra-")));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn changes_apply_even_after_a_crash() {
        let dir = folder("crash");
        let web = [(COOKIES, "||cookies.test^")];
        run(&dir, &[COOKIES], false, &web);
        // The list was removed, but Ember ended before it could do anything about that.
        let (sent, _) = run(&dir, &[], false, &[]);
        assert!(!blocks(sent.last().unwrap(), "cookies.test"));
        // The user's rules changed while Ember wasn't running.
        fs::write(rules_file(&dir), "||mine.test^").unwrap();
        assert!(blocks(run(&dir, &[], false, &[]).0.last().unwrap(), "mine.test"));
        assert_eq!(run(&dir, &[], false, &[]).0.len(), 1); // and now all is up to date
        // The new engine was written, but not its key; and the other way round.
        let (engine, key) = (dir.join("filters/engine.dat"), dir.join("filters/engine.key"));
        let old = fs::read(&engine).unwrap();
        fs::write(rules_file(&dir), "||second.test^").unwrap();
        run(&dir, &[], false, &[]);
        fs::write(&engine, old).unwrap();
        let (sent, _) = run(&dir, &[], false, &[]);
        assert!(sent.len() == 2 && blocks(&sent[1], "second.test") && !blocks(&sent[1], "mine.test"));
        fs::remove_file(&key).unwrap();
        assert_eq!(run(&dir, &[], false, &[]).0.len(), 2);
        // A list was replaced, but Ember ended before compiling it.
        fs::write(dir.join("filters/easylist.txt"), "||replaced.test^").unwrap();
        assert!(blocks(run(&dir, &[], false, &[]).0.last().unwrap(), "replaced.test"));
        // Damaged.
        fs::write(&engine, b"rubbish").unwrap();
        assert!(blocks(run(&dir, &[], false, &[]).0.last().unwrap(), "replaced.test"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn bad_answers_do_not_replace_a_good_list() {
        let dir = folder("bad");
        let file = dir.join("filters").join(&all_lists(&[COOKIES.into()]).last().unwrap().file);
        run(&dir, &[COOKIES], false, &[(COOKIES, "||cookies.test^")]);
        let huge = format!("||cookies.test^\n{}", "! filling\n".repeat(MAX_SIZE as usize / 10));
        for bad in ["\n<!DOCTYPE html><html>\n||x.test^", "<html>", "{\"error\":1}", "Not Found", "404: Not Found", "\u{feff} ", "! Title: Empty\n", "||a.test^\0", &huge] {
            make_old(&file);
            let (sent, asked) = run(&dir, &[COOKIES], false, &[(COOKIES, bad)]);
            assert!(asked == [COOKIES] && blocks(sent.last().unwrap(), "cookies.test"));
            assert_eq!(fs::read_to_string(&file).unwrap(), "||cookies.test^");
        }
        assert!(names(&dir).iter().all(|n| !n.ends_with(".part")));
        for good in ["##.ad", "-banner-ad.", "# hosts\n127.0.0.1 a.test", "[Adblock Plus 2.0]\n||a.test^", "\u{feff}! Title\n~b.test##div > p", "a.test"] {
            fs::write(&file, good).unwrap();
            assert!(is_good(&file, false), "{good}");
        }
        fs::write(&file, "[]").unwrap();
        assert!(!is_good(&file, true));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn only_built_in_lists_are_trusted() {
        let dir = folder("trust");
        let rule = |site: &str| format!("{site}##+js(trusted-rpfr, a, b)\n{site}##+js(set, ads.on, false)");
        fs::write(rules_file(&dir), rule("mine.test")).unwrap();
        let (sent, _) = run(&dir, &[COOKIES], false, &[(COOKIES, &rule("extra.test")), (LISTS[2].1, &rule("ubo.test"))]);
        let script = |site: &str| sent.last().unwrap().early_script(&format!("https://{site}/")).unwrap();
        for (site, trusted) in [("mine.test", false), ("extra.test", false), ("ubo.test", true)] {
            assert_eq!(script(site).contains("trustedReplaceFetchResponse("), trusted, "{site}");
            assert!(script(site).contains("setConstant("), "{site}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn own_rules_file() {
        let dir = std::env::temp_dir().join(format!("ember-shields-{}-own", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = make_rules_file(&dir).unwrap();
        assert_eq!(file, rules_file(&dir));
        // The explanation alone is not a rule, so offline there is still nothing to install.
        assert!(run(&dir, &[], true, &LISTS.offline()).0.is_empty());
        fs::write(&file, "\u{feff}mine.test\r\nnews.test##.promo\r\n").unwrap();
        make_rules_file(&dir).unwrap();
        let (sent, _) = run(&dir, &[], true, &LISTS.offline());
        assert!(blocks(&sent[0], "mine.test") && sent[0].page_script(PAGE).unwrap().contains(".promo"));
        let _ = fs::remove_dir_all(dir);
    }

    trait Offline {
        fn offline(&self) -> Vec<(&'static str, &'static str)>;
    }

    impl Offline for &'static [(&'static str, &'static str, bool)] {
        fn offline(&self) -> Vec<(&'static str, &'static str)> {
            self.iter().map(|l| (l.1, "")).chain([(RESOURCES.1, "")]).collect()
        }
    }

    #[test]
    fn the_newest_load_wins() {
        static TURNS: Turns = Turns::new();
        let dir = folder("turns");
        let (tx, rx) = std::sync::mpsc::channel();
        let (began, wait) = std::sync::mpsc::channel();
        let begin = |lists: &[&str], again, slow: bool| {
            let (tx, began) = (tx.clone(), began.clone());
            start(&TURNS, &dir, lists.iter().map(|l| l.to_string()).collect(), again, move |jobs, stop| {
                let _ = began.send(());
                // A slow server: the first list arrives, the rest only if nobody is in a hurry.
                jobs.iter().enumerate().map(|(n, (url, part))| {
                    while slow && n > 0 && !stop() {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    let text = if url == COOKIES { Some("||cookies.test^".into()) } else { answer(url, &[]) };
                    fs::write(part, text.unwrap()).is_ok() && (n == 0 || !slow)
                }).collect()
            }, move |c| {
                let s = Shields::default();
                s.install(c);
                let _ = tx.send(["cookies.test", "builtin.test"].map(|h| blocks(&s, h)));
            });
        };
        begin(&[COOKIES], false, true);
        wait.recv().unwrap();
        for n in 0..5 {
            begin(if n % 2 == 0 { &[COOKIES] } else { &[] }, true, false);
        }
        begin(&[], true, false);
        begin(&[COOKIES], true, false);
        drop((tx, began));
        // All threads have ended when the channel closes.
        let mut last = None;
        while let Ok(got) = rx.recv_timeout(Duration::from_secs(60)) {
            last = Some(got);
            if got == [true, true] && TURNS.busy.try_lock().is_ok() {
                break;
            }
        }
        assert_eq!(last, Some([true, true]));
        let _busy = TURNS.busy.lock().unwrap();
        assert!(rx.try_recv().is_err());
        assert!(names(&dir).iter().all(|n| !n.ends_with(".part") && !n.ends_with(".tmp")), "{:?}", names(&dir));
        let (sent, asked) = run(&dir, &[COOKIES], false, &[]);
        assert!(sent.len() == 1 && asked.is_empty() && blocks(&sent[0], "cookies.test"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_download_can_be_stopped() {
        // Nothing listens on this proxy port, so no request can leave this computer.
        let dir = folder("stop");
        let jobs = [("https://lists.test/a.txt".to_string(), dir.join("a.part"))];
        assert_eq!(download(&jobs, Some(9), &|| true), [false]);
        assert_eq!(download(&jobs, Some(9), &|| false), [false]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn list_addresses() {
        let ok = |s: &str| valid_list_url(s);
        assert_eq!(ok(" HTTPS://Lists.Test/A.txt#top ").as_deref(), Some("https://lists.test/A.txt"));
        assert_eq!(ok("https://lists.test").as_deref(), Some("https://lists.test/"));
        assert_eq!(ok("https://lists.test:443/ä?x=1&y=[2]").as_deref(), Some("https://lists.test/%C3%A4?x=1&y=[2]"));
        assert_eq!(ok("https://lists.test:8443/a").as_deref(), Some("https://lists.test:8443/a"));
        for bad in ["", "http://lists.test/a", "lists.test/a", "https://", "https:///a", "https://me@lists.test/", "https://a b.test/",
            "https://lists.test/a b", "https://lists.test/\"", "https://lists.test:x/", "https://localhost/", "file:///C:/a.txt", "-o", "ääääääää"] {
            assert_eq!(ok(bad), None, "{bad}");
        }
        let mut seen = BTreeSet::new();
        for e in EXTRAS {
            assert!(valid_list_url(e.url).as_deref() == Some(e.url) && seen.insert(e.url) && seen.insert(e.name), "{}", e.url);
        }
    }

    #[test]
    fn odd_lists_do_no_harm() {
        // The release build ends on a panic, so no list may cause one.
        let dir = folder("odd");
        let odd = "#\n##\n#@#\n||\n$\n|\n/\n//\n/(/\n*\n^\n!#if x\n[\n##+js(\n##+js()\na##+js(,)\nä##ä\n##:has(\n$domain=\n||a^$x=\n0.0.0.0\n::1 \n.\na..b\n$removeparam=/(/\n\u{fffd}\n##a{}b\n||a.test^$all\n";
        fs::write(rules_file(&dir), [odd.as_bytes(), b"\xff\xfe\x80##\xc3\n||fine.test^"].concat()).unwrap();
        let (sent, _) = run(&dir, &[COOKIES], false, &[(COOKIES, odd)]);
        assert!(blocks(sent.last().unwrap(), "fine.test") && blocks(sent.last().unwrap(), "a.test"));
        let _ = fs::remove_dir_all(dir);
    }
}
