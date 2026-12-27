//! Ad and tracker blocking, using the `adblock` engine.

use crate::{address, security, store::write_atomic};
use adblock::{lists::{FilterSet, ParseOptions}, request::Request, resources::{PermissionMask, Resource}, Engine};
use std::{cell::RefCell, collections::{BTreeSet, VecDeque}, fs, io::{self, Write}, os::windows::process::CommandExt,
    path::{Path, PathBuf}, process::{Child, Command}, rc::Rc, sync::{atomic::{AtomicU64, Ordering::SeqCst}, mpsc::Sender, Mutex},
    time::{Duration, UNIX_EPOCH}};

/// (file name, address, may use trusted scriptlets)
const LISTS: &[(&str, &str, bool)] = &[
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt", false),
    ("easyprivacy.txt", "https://easylist.to/easylist/easyprivacy.txt", false),
    ("ubo-filters.txt", "https://ublockorigin.github.io/uAssets/filters/filters.min.txt", true),
    ("ubo-privacy.txt", "https://ublockorigin.github.io/uAssets/filters/privacy.min.txt", true),
    ("ubo-unbreak.txt", "https://ublockorigin.github.io/uAssets/filters/unbreak.min.txt", true),
    // Where uBlock Origin puts what can't wait, above all for YouTube, which changes its ads every few days.
    (QUICK_FIXES, "https://ublockorigin.github.io/uAssets/filters/quick-fixes.min.txt", true),
    ("ubo-badware.txt", "https://ublockorigin.github.io/uAssets/filters/badware.min.txt", true),
    ("ember.txt", "https://raw.githubusercontent.com/brave/adblock-lists/master/brave-lists/brave-specific.txt", true),
];
const QUICK_FIXES: &str = "ubo-quick-fixes.txt";
/// Bing's ads in its present layout, for which the lists have none yet. Out of sight, because it notices hidden ones.
const OWN: &str = "bing.com##li.b_ad:is(.b_adTop, .b_adBottom):style(position: absolute !important; top: -9999px !important;)\nbing.com##li:has(> #b_rrat_cont .va_gc_slug_badge)\n";
const RESOURCES: (&str, &str) =
    ("ember-helpers.json", "https://raw.githubusercontent.com/brave/adblock-resources/master/dist/resources.json");
const REFRESH: Duration = Duration::from_secs(4 * 24 * 3600);
/// How long that list says it is good for.
const REFRESH_QUICK: Duration = Duration::from_secs(8 * 3600);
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
! Save this file, then have Drakonyx load the block lists again.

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
    /// Sites on the block lists that the user opened anyway, until Drakonyx closes.
    pub passed: RefCell<BTreeSet<String>>,
    /// The latest early scripts, by host. The engine puts their parts in a different order each time it is asked,
    /// and a page must get the very same one again to notice that it has it already.
    early: RefCell<VecDeque<(String, Option<Rc<str>>)>>,
    /// Tells the filters in use from others.
    installed: std::cell::Cell<u128>,
}

/// Compiled filters, built on a worker thread.
pub struct Compiled {
    rules: Vec<u8>,
    /// The rules' hash, made on the worker thread: it takes longer than all the rest of installing them.
    print: u128,
    resources: Vec<Resource>,
}

impl Shields {
    pub fn install(&self, c: Compiled) {
        // A list that can't be reached has the others looked at again and again.
        if self.installed.replace(c.print) == c.print && self.ready() {
            return;
        }
        let mut engine = Engine::default();
        if engine.deserialize(&c.rules).is_ok() {
            engine.use_resources(c.resources);
            *self.engine.borrow_mut() = Some(engine);
            self.early.borrow_mut().clear();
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

    #[cfg(test)]
    fn check(&self, url: &str, page: &str, kind: &str) -> Verdict {
        self.check_from(url, page, page, kind, "get")
    }

    /// `page` is what the address bar shows, and `from` the document that asks: that page, or a frame in it.
    pub fn check_from(&self, url: &str, page: &str, from: &str, kind: &str, method: &str) -> Verdict {
        let engine = self.engine.borrow();
        let Some(engine) = engine.as_ref().filter(|_| self.enabled_for(page)) else { return Verdict::Allow };
        let Ok(req) = Request::new(url, from, kind, method) else { return Verdict::Allow };
        if !req.is_third_party && security::signing_in(page) {
            return Verdict::Allow;
        }
        // A listed site that the user opened anyway needs its own files. Others stay blocked on it.
        if !req.is_third_party && address::host(page).is_some_and(|h| self.passed.borrow().contains(&h)) {
            return Verdict::Allow;
        }
        // Google's question about cookies only goes on once its log has been taken.
        if address::host(page).is_some_and(|h| h.starts_with("consent.google.") || h == "consent.youtube.com") && url.starts_with("https://play.google.com/log?") {
            return Verdict::Allow;
        }
        let r = engine.check_network_request(&req);
        if !r.should_block() {
            return Verdict::Allow;
        }
        // Facebook sends these logs again every second for as long as they fail. An empty answer ends that.
        if !req.is_third_party && address::host(url).is_some_and(|h| h.ends_with(".facebook.com")) && (url.contains(".facebook.com/ajax/bz?") || url.contains(".facebook.com/ajax/qm/")) {
            return Verdict::Replace("text/plain".into(), vec![]);
        }
        r.redirect.as_deref().and_then(decode_data_url).map_or(Verdict::Block, |(m, b)| Verdict::Replace(m, b))
    }

    /// Script that hides the ad boxes in `doc`: the page `page` or a frame in it. `send` is what the script calls
    /// to report the names it finds, which are then for `generic_script`.
    pub fn page_script(&self, doc: &str, page: &str, send: &str) -> Option<String> {
        let engine = self.engine.borrow();
        let engine = engine.as_ref().filter(|_| self.enabled_for(page) && address::host(doc).is_some() && !security::signing_in(doc))?;
        let r = engine.url_cosmetic_resources(doc);
        let (mut hide, mut styles) = (String::new(), String::new());
        let mut special: Vec<[String; 3]> = vec![];
        for s in r.hide_selectors.into_iter().filter(|s| harmless(s)) {
            if needs_script(&s) {
                special.push([s, "hide".into(), String::new()]);
            } else if closed(&s) {
                hide.push_str(&s);
                hide.push_str("{display:none!important}\n");
            }
        }
        for rule in &r.procedural_actions {
            let Ok(rule) = serde_json::from_str::<serde_json::Value>(rule) else { continue };
            let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
            let (selector, action, arg) = (text(&rule["selector"][0]["arg"]), text(&rule["action"]["type"]), text(&rule["action"]["arg"]));
            if selector.is_empty() || !harmless(&selector) || action == "style" && !harmless_style(&arg) {
                continue;
            }
            if action == "style" && !needs_script(&selector) {
                if !closed(&selector) || !closed(&arg) {
                    continue;
                }
                styles += &format!("{selector}{{{arg}}}\n");
            } else {
                special.push([selector, action, arg]);
            }
        }
        let json = |v: serde_json::Value| v.to_string();
        Some(format!("({})({},{},{},{},{send})", cosmetic_js(!special.is_empty()), json(mark().into()), json(vec![hide, styles].into()),
            !r.generichide, serde_json::to_string(&special).ok()?))
    }

    /// Script that disarms known ad code. It must run before the page's own scripts,
    /// and does nothing in documents from another host (such as embedded frames).
    pub fn early_script(&self, page: &str) -> Option<Rc<str>> {
        self.frame_early_script(page, page)
    }

    /// The same for a frame in `page`, such as an embedded player. Whether the shield is on goes by the page.
    pub fn frame_early_script(&self, doc: &str, page: &str) -> Option<Rc<str>> {
        if !self.enabled_for(page) || security::signing_in(doc) {
            return None;
        }
        self.disarm(doc)
    }

    /// Script for the lists' content policy for `doc`, the page or a frame in it. It does no harm twice.
    /// A policy can't be added to an answer that is on its way, but the document can bring one along.
    pub fn policy(&self, doc: &str, page: &str) -> Option<String> {
        let engine = self.engine.borrow();
        let policy = engine.as_ref().filter(|_| self.enabled_for(page))?.get_csp_directives(&Request::new(doc, doc, "document", "get").ok()?)?;
        let policies: Vec<&str> = policy.split(',').collect();
        // Other pages of that host may have none.
        let url = serde_json::to_string(doc).ok()?;
        Some(format!("if(location.origin+location.pathname===(u=>u.origin+u.pathname)(new URL({url}))){{const o=new MutationObserver(()=>add()),add=()=>{{const h=document.head;if(!h)return;o.disconnect();\
            for(const p of {}){{const m=document.createElement('meta');m.httpEquiv='Content-Security-Policy';m.content=p;h.prepend(m)}}}};\
            o.observe(document,{{childList:true,subtree:true}});add()}}", serde_json::to_string(&policies).ok()?))
    }

    fn disarm(&self, url: &str) -> Option<Rc<str>> {
        let engine = self.engine.borrow();
        let engine = engine.as_ref()?;
        let host = address::host(url)?;
        let mut known = self.early.borrow_mut();
        if let Some((_, js)) = known.iter().find(|k| k.0 == host) {
            return js.clone();
        }
        let code = engine.url_cosmetic_resources(url).injected_script;
        let name = serde_json::to_string(&host).ok()?;
        let js: Option<Rc<str>> = (!code.is_empty()).then(|| {
            // `scriptletGlobals` is the shared state uBlock's scriptlets expect to find.
            format!("if(location.hostname==={name})(()=>{{const scriptletGlobals={{}};try{{\n{code}\n}}catch{{}}}})()").into()
        });
        known.truncate(7);
        known.push_front((host, js.clone()));
        js
    }

    /// Hides generic ad boxes, given the `[classes, ids]` JSON that the page script sent.
    pub fn generic_script(&self, doc: &str, page: &str, names: &str) -> Option<String> {
        let engine = self.engine.borrow();
        let engine = engine.as_ref().filter(|_| self.enabled_for(page))?;
        let of = |kind: char| names.lines().filter_map(|n| n.strip_prefix(kind)).map(str::to_string).collect::<Vec<_>>();
        let (classes, ids) = (of('.'), of('#'));
        let r = engine.url_cosmetic_resources(doc);
        if r.generichide {
            return None;
        }
        let mut found = engine.hidden_class_id_selectors(classes, ids, &r.exceptions);
        found.retain(|s| closed(s) && !needs_script(s));
        (!found.is_empty()).then(|| format!("window.{}?.({})", mark(), serde_json::to_string(&found).unwrap_or_default()))
    }
}

/// Hides the box of a frame that was blocked.
pub fn collapse_script(url: &str) -> String {
    format!("window.{}?.([],{})", mark(), serde_json::to_string(url).unwrap_or_default())
}

/// Names what Drakonyx adds to a page. It is random, so that websites can't block it by its name. A page that searches
/// for something like it can find it.
fn mark() -> &'static str {
    use std::hash::{BuildHasher, RandomState};
    static MARK: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    MARK.get_or_init(|| format!("_{:x}", RandomState::new().hash_one(4)))
}

/// The function in assets/cosmetic.js without its notes, and without the part that few pages need.
fn cosmetic_js(special: bool) -> &'static str {
    static JS: std::sync::OnceLock<[String; 2]> = std::sync::OnceLock::new();
    &JS.get_or_init(|| {
        let mut out = [String::new(), String::new()];
        let mut within = false;
        for line in include_str!("../assets/cosmetic.js").lines().map(str::trim) {
            within |= line.ends_with("// <special>");
            if !line.is_empty() && !line.starts_with("//") {
                let line = line.trim_end_matches("// <special>");
                for out in out.iter_mut().skip(within as usize) {
                    out.push_str(line);
                    out.push('\n');
                }
            }
            within &= line != "// </special>";
        }
        out
    })[special as usize]
}

/// Has a part that CSS doesn't know, so assets/cosmetic.js has to find what is meant.
fn needs_script(selector: &str) -> bool {
    selector.contains(':') && [":has-text(", ":-abp-", ":contains(", ":upward(", ":nth-ancestor(", ":xpath(", ":matches-", ":min-text-length(", ":others(",
        ":watch-attr(", ":if(", ":if-not("].iter().any(|s| selector.contains(s))
}

/// It can't end its rule and start another.
/// Nothing in a piece of CSS stays open, which would take everything after it along.
fn closed(css: &str) -> bool {
    let (mut open, mut quote, mut chars) = (vec![], None, css.chars());
    while let Some(c) = chars.next() {
        match (c, quote) {
            ('\\', _) => if chars.next().is_none() { return false },
            (_, Some(q)) => if c == q { quote = None },
            ('"' | '\'', _) => quote = Some(c),
            ('(', _) => open.push(')'),
            ('[', _) => open.push(']'),
            (')' | ']', _) => if open.pop() != Some(c) { return false },
            _ => {}
        }
    }
    quote.is_none() && open.is_empty() && harmless(css)
}

fn harmless(selector: &str) -> bool {
    !selector.contains(['{', '}']) && !selector.contains("/*")
}

/// It can't do that either, nor load anything.
fn harmless_style(style: &str) -> bool {
    let style = style.to_ascii_lowercase();
    harmless(&style) && !style.contains('\\') && !["url(", "image(", "image-set(", "@"].iter().any(|s| style.contains(s))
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

/// Whether a built-in or added list is due to be fetched again. Only looks at the files' dates.
pub fn outdated(dir: &Path, lists: &[String]) -> bool {
    all_lists(lists).iter().any(|l| !is_fresh(&dir.join("filters").join(&l.file)))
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
    let send = |rules, print| send(Compiled { rules, print, resources: read_resources(dir) });
    let engine = dir.join("engine.dat");
    let saved = fs::read(&engine).ok().filter(|r| Engine::default().deserialize(r).is_ok());
    let print = saved.as_ref().map(|r| hash(r));
    let current = print.is_some_and(|p| fs::read_to_string(dir.join("engine.key")).is_ok_and(|k| k == key(dir, lists, p)));
    // Even outdated filters are better than none while the browser starts.
    if let Some((rules, print)) = saved.zip(print).filter(|_| !again) {
        send(rules, print);
    }
    // Compiles before anything is downloaded, so a removed list or a new rule doesn't have to wait for that.
    let build = || {
        let print = fingerprint(dir, lists);
        let Some(rules) = compile(dir, lists).filter(|_| !stop()) else { return };
        // The key names this exact engine, so after a crash between the two it doesn't fit and all is done again.
        let made = hash(&rules);
        if write_atomic(&engine, &rules).is_ok() {
            let _ = write_atomic(&dir.join("engine.key"), format!("{print:x} {made:x}").as_bytes());
        }
        send(rules, made);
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
    // Earlier versions had one date for all lists, and other names for two files.
    let _ = fs::remove_file(dir.join("updated"));
    for (old, new) in [("brave.txt", "ember.txt"), ("resources.json", RESOURCES.0)] {
        if fs::rename(dir.join(old), dir.join(new)).is_err() {
            let _ = fs::remove_file(dir.join(old));
        }
    }
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(name) = entry.file_name().into_string() else { continue };
        let removed = name.starts_with("extra-") && name.ends_with(".txt") && lists.iter().all(|l| l.file != name);
        // Recent ones may belong to another Drakonyx that is running.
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
    let quick = file.file_name().is_some_and(|n| n == QUICK_FIXES);
    age(file).is_some_and(|a| a < if quick { REFRESH_QUICK } else { REFRESH })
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

fn key(dir: &Path, lists: &[List], engine: u128) -> String {
    format!("{:x} {engine:x}", fingerprint(dir, lists))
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
    let more = fs::read(dir.join(RESOURCES.0)).ok().and_then(|b| serde_json::from_slice::<Vec<Resource>>(&b).ok());
    all.extend(more.unwrap_or_default());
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
            let mut text = for_this_browser(&text);
            if l.trusted {
                let more: String = text.lines().filter_map(as_scriptlets).collect();
                text += &more;
            }
            set.add_filter_list(text, ParseOptions { permissions, ..Default::default() });
            any = true;
        }
    }
    set.add_filter_list(OWN.to_string(), ParseOptions::default());
    if let Ok(data) = fs::read(dir.join("my-rules.txt")) {
        let text = with_hosts(&String::from_utf8_lossy(&data));
        any |= text.lines().any(|l| !l.trim().is_empty() && !l.starts_with('!'));
        set.add_filter_list(text, ParseOptions::default());
    }
    any.then(|| Engine::new_with_filter_set(set).serialize())
}

/// Leaves out what a list has for other browsers only, between lines like `!#if env_firefox` and `!#endif`.
/// The engine takes those for notes, and so would use the rules for all browsers at once.
/// Also writes options that the engine doesn't know in a way it does.
fn for_this_browser(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // For each open `!#if`: whether its rules count, and whether those around it do.
    let mut open: Vec<(bool, bool)> = vec![];
    for line in text.lines() {
        let on = open.last().is_none_or(|o| o.0 && o.1);
        if let Some(condition) = line.strip_prefix("!#if ") {
            open.push((holds(condition), on));
        } else if line.starts_with("!#else") {
            if let Some(o) = open.last_mut() { o.0 = !o.0 }
        } else if line.starts_with("!#endif") {
            open.pop();
        } else if on {
            match line.rsplit_once('$').filter(|(rule, _)| !rule.starts_with('!') && !rule.contains("##")).and_then(|(rule, options)| Some((rule, other_options(options)?))) {
                Some((rule, options)) => { out.push_str(rule); out.push('$'); out.push_str(&options) }
                None => out.push_str(line),
            }
            out.push('\n');
        }
    }
    out
}

/// Drakonyx can do what uBlock Origin can in Chrome. As there, `&&` and `||` are taken from left to right,
/// and a condition nobody knows holds.
fn holds(condition: &str) -> bool {
    let condition = condition.trim();
    let condition = condition.strip_prefix('(').and_then(|c| c.strip_suffix(')')).unwrap_or(condition);
    let mut words = condition.split_whitespace();
    let one = |word: &str| {
        let name = word.trim_start_matches('!');
        let is = match name {
            "ext_ublock" | "env_chromium" | "cap_user_stylesheet" => true,
            "ext_ubol" | "ext_abp" | "ext_devbuild" | "env_edge" | "env_firefox" | "env_legacy" | "env_mobile" | "env_mv3" | "env_safari"
            | "cap_html_filtering" | "cap_ipaddress" | "false" => false,
            _ if name.starts_with("adguard") => false,
            _ => return None,
        };
        Some(is != word.starts_with('!'))
    };
    let mut result = words.next().and_then(one);
    while let (Some(so_far), Some(operator)) = (result, words.next()) {
        result = words.next().and_then(one).and_then(|next| match operator {
            "&&" => Some(so_far && next),
            "||" => Some(so_far || next),
            _ => None,
        });
    }
    result.unwrap_or(true)
}

/// Rules that change what a site answers, like `||site.test/api?$xhr,1p,replace=/"ads"/"none"/`, are not known to the
/// engine, and WebView2 can't do that to an answer on its way. For the simple ones, uBlock Origin's own
/// scriptlets do the same inside the page.
fn as_scriptlets(rule: &str) -> Option<String> {
    let (address, change) = rule.strip_prefix("||")?.split_once("$xhr,1p,replace=/")?;
    let (host, path) = address.split_at(address.find('/')?);
    let (old, new) = change.strip_suffix('/')?.split_once('/')?;
    let simple = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"\"_:-".contains(&b));
    let plain = host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && path.len() > 1 && !path.ends_with('/') && path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/?=_.-".contains(&b));
    (plain && simple(old) && simple(new)).then(|| format!("{host}##+js(trusted-replace-fetch-response, /{old}/, '{new}', {path})\n\
        {host}##+js(trusted-replace-xhr-response, /{old}/, '{new}', {path})\n"))
}

/// The options of a rule for requests, if they have to be put differently.
fn other_options(options: &str) -> Option<String> {
    if !["denyallow=", "strict3p", "csp=", "_"].iter().any(|s| options.contains(s)) || ["replace=", "header=", "removeparam=/"].iter().any(|s| options.contains(s)) {
        return None;
    }
    let all: Vec<&str> = options.split(',').collect();
    let has = |names: &[&str]| all.iter().any(|o| names.contains(o) || names.iter().any(|n| n.ends_with('=') && o.starts_with(n)));
    let new: Vec<String> = all.iter().filter_map(|o| match *o {
        _ if o.starts_with('_') && o.bytes().all(|b| b == b'_') => None, // only there to keep options apart
        "strict3p" if !has(&["1p", "first-party"]) => (!has(&["3p", "third-party"])).then(|| "3p".into()),
        "doc" | "document" if has(&["csp="]) => None, // which is for documents anyway
        _ => match o.strip_prefix("denyallow=") {
            Some(hosts) if !has(&["to="]) => Some(format!("to={}", hosts.split('|').map(|h| format!("~{h}")).collect::<Vec<_>>().join("|"))),
            _ => Some(o.to_string()),
        },
    }).collect();
    let new = new.join(",");
    (new != options && !new.is_empty()).then_some(new)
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

    fn compiled(rules: Vec<u8>, resources: Vec<Resource>) -> Compiled {
        Compiled { print: hash(&rules), rules, resources }
    }

    fn shields(rules: &str) -> Shields {
        let s = Shields::default();
        let rules = Engine::new_with_list_text(rules).serialize();
        s.install(compiled(rules, vec![]));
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
        assert!(s.page_script("https://news.test/", "https://news.test/", "0").is_none());
    }

    #[test]
    fn can_be_turned_off_everywhere() {
        let s = shields("||ads.test^\n||ads.test^$popup\nnews.test##.promo\n##.ad-box");
        s.all_off.set(true);
        assert!(!s.enabled_for(PAGE) && !s.enabled_for("about:blank"));
        assert!(matches!(s.check("https://ads.test/a.js", PAGE, "script"), Verdict::Allow));
        assert!(s.page_script(PAGE, PAGE, "0").is_none() && s.early_script(PAGE).is_none() && s.generic_script(PAGE, PAGE, ".ad-box\n").is_none());
        assert!(!s.ad_window("https://ads.test/", PAGE) && !s.stops("https://ads.test/"));
        s.all_off.set(false);
        assert!(s.page_script(PAGE, PAGE, "0").is_some() && s.ad_window("https://ads.test/", PAGE) && s.stops("https://ads.test/"));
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
        assert!(s.page_script("https://news.test/", "https://news.test/", "0").unwrap().contains(".promo"));
        let js = s.generic_script("https://news.test/", "https://news.test/", ".ad-box\n.text\n").unwrap();
        assert!(js.contains(".ad-box") && !js.contains(".text"));
    }

    #[test]
    fn rules_beyond_css() {
        let s = shields("news.test##.ad\nnews.test#@#.ad\nnews.test##.ad:style(top: -9999px !important;)\nnews.test##p:has-text(Ad)\nnews.test##.gone:remove()\n\
            news.test##.x:style(background: url(//evil.test))\nnews.test##.y{}z{color:red}\nnews.test##li:upward(2):style(height: 0)");
        let js = s.page_script(PAGE, PAGE, "0").unwrap();
        assert!(js.contains(r".ad{top: -9999px !important;}") && !js.contains(".ad{display"), "{js}");
        for rule in [r#"["p:has-text(Ad)","hide",""]"#, r#"[".gone","remove",""]"#, r#"["li:upward(2)","style","height: 0"]"#] {
            assert!(js.contains(rule), "{rule}");
        }
        assert!(!js.contains("evil.test") && !js.contains("color:red") && js.contains("matches-path"));
        // Without such rules, their part is left out.
        assert!(!shields("news.test##.ad").page_script(PAGE, PAGE, "0").unwrap().contains("matches-path"));
    }

    #[test]
    fn frames_follow_the_page() {
        let s = shields("player.test##.promo\n||ads.test^$domain=player.test\n||post.test^$method=post\n||player.test^$csp=script-src 'none'");
        let (page, frame) = (PAGE, "https://player.test/embed");
        assert!(s.page_script(frame, page, "0").unwrap().contains(".promo"));
        assert!(s.policy(frame, page).unwrap().contains("[\"script-src 'none'\"]") && s.policy(page, page).is_none() && s.early_script(page).is_none());
        assert!(matches!(s.check_from("https://ads.test/a.js", page, frame, "script", "GET"), Verdict::Block));
        assert!(matches!(s.check("https://ads.test/a.js", page, "script"), Verdict::Allow));
        assert!(matches!(s.check_from("https://post.test/", page, page, "xmlhttprequest", "POST"), Verdict::Block));
        assert!(matches!(s.check("https://post.test/", page, "xmlhttprequest"), Verdict::Allow));
        s.off.borrow_mut().insert("news.test".into());
        assert!(s.page_script(frame, page, "0").is_none() && s.policy(frame, page).is_none());
        assert!(matches!(s.check_from("https://ads.test/a.js", page, frame, "script", "GET"), Verdict::Allow));
    }

    #[test]
    fn adapts_options() {
        for (rule, new) in [("*$script,denyallow=a.test|b.test,domain=c.test", "*$script,to=~a.test|~b.test,domain=c.test"), ("||a^$strict3p,script", "||a^$3p,script"),
            ("||a^$doc,csp=x 'none'", "||a^$csp=x 'none'"), ("||a^$script,_____", "||a^$script"), ("||a^$1p,strict3p", "||a^$1p,strict3p"),
            ("a.test##a[href$=\"_\"]", "a.test##a[href$=\"_\"]"), ("/a_b$image", "/a_b$image")] {
            assert_eq!(for_this_browser(rule).trim_end(), new);
        }
        let s = shields(&for_this_browser("*$script,3p,denyallow=good.test,domain=news.test"));
        assert!(blocks(&s, "bad.test") && !blocks(&s, "good.test") && !blocks(&s, "x.good.test"));
        assert!(matches!(s.check("https://bad.test/a.js", "https://other.test/", "script"), Verdict::Allow));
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
        s.install(compiled(Engine::new_with_filter_set(set).serialize(), read_resources(Path::new("none"))));
        let js = s.early_script("https://news.test/").unwrap();
        assert!(js.contains(r#"setConstant("ads.on", "false")"#) && js.contains("function safeSelf"), "{js}");
        assert!(js.contains("trustedReplaceFetchResponse("));
        assert!(matches!(s.check("https://ads.test/a.js", "https://news.test/", "script"), Verdict::Replace(..)));
        assert!(s.early_script("https://other.test/").is_none());
    }

    const PAGE: &str = "https://news.test/";
    const COOKIES: &str = "https://lists.test/cookies.txt";

    /// A new empty folder, as Drakonyx's data folder.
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

    #[test]
    fn css_left_open_is_refused() {
        for ok in [".ad", "a[href*=\"(\"]", "div:not([id='x']):has(> .ad)", "a\\:b", "display:none!important"] {
            assert!(closed(ok), "{ok}");
        }
        for bad in ["div[foo", ".a)", "a[b='c]", ":not(.a", "a\\", "a{b", "[a(b])"] {
            assert!(!closed(bad), "{bad}");
        }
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
        // The list was removed, but Drakonyx ended before it could do anything about that.
        let (sent, _) = run(&dir, &[], false, &[]);
        assert!(!blocks(sent.last().unwrap(), "cookies.test"));
        // The user's rules changed while Drakonyx wasn't running.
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
        // A list was replaced, but Drakonyx ended before compiling it.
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
        assert!(blocks(&sent[0], "mine.test") && sent[0].page_script(PAGE, PAGE, "0").unwrap().contains(".promo"));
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

    /// EMBER_FILTERS=folder cargo test --release -- --ignored --nocapture time_of_loading
    #[test]
    #[ignore]
    fn time_of_loading() {
        let dir = PathBuf::from(std::env::var("EMBER_FILTERS").unwrap());
        for _ in 0..4 {
            let t = std::time::Instant::now();
            let mut last = 0.0;
            let mut lap = |what: &str| { let now = t.elapsed().as_secs_f64() * 1000.0; print!("{what} {:.1}  ", now - last); last = now; };
            let rules = fs::read(dir.join("engine.dat")).unwrap(); lap("read");
            let mut e = Engine::default(); e.deserialize(&rules).unwrap(); lap("deserialize");
            std::hint::black_box(hash(&rules)); lap("hash");
            std::hint::black_box(ring::digest::digest(&ring::digest::SHA256, &rules)); lap("sha256");
            let r = read_resources(&dir); lap("resources");
            e.use_resources(r); lap("use_resources");
            std::hint::black_box(fingerprint(&dir, &all_lists(&[]))); lap("fingerprint");
            drop(e); lap("drop"); println!();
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

    #[test]
    fn rules_for_other_browsers_are_left_out() {
        let text = "a\n!#if env_firefox\nb\n!#if env_chromium\nc\n!#endif\n!#else\nd\n!#if !cap_html_filtering\ne\n!#else\nf\n!#endif\n!#endif\ng\n! note\n!#if new_thing\nh\n!#endif\n!#endif\ni";
        assert_eq!(for_this_browser(text), "a\nd\ne\ng\n! note\nh\ni\n");
        for (condition, yes) in [("env_chromium && !env_mobile", true), ("env_mv3 || env_chromium", true), ("(ext_ublock && env_safari)", false),
            ("!ext_ubol", true), ("env_firefox || cap_html_filtering", false), ("adguard", false), ("", true), ("env_chromium nonsense env_safari", true)] {
            assert_eq!(holds(condition), yes, "{condition}");
        }
    }

    #[test]
    fn changes_to_answers_become_scriptlets() {
        let js = as_scriptlets(r#"||video.test/api/watch?$xhr,1p,replace=/"ads"/"no_ads"/"#).unwrap();
        assert!(js.starts_with("video.test##+js(trusted-replace-fetch-response, /\"ads\"/, '\"no_ads\"', /api/watch?)\n"), "{js}");
        for no in [r"||a.test/x$xhr,1p,replace=/a(b|c)/d/", r"||a.test/x$xhr,1p,replace=/a/b/g", "||a.test/x/$xhr,1p,replace=/a/b/", "||a.*/x$xhr,1p,replace=/a/b/",
            "@@||a.test/x$xhr,1p,replace=/a/b/", "||a.test$xhr,1p,replace=/a/b/", "||a.test/x$xhr,1p", "||a.test/x$xhr,3p,replace=/a/b/", "##.ad"] {
            assert_eq!(as_scriptlets(no), None, "{no}");
        }
        let dir = folder("answers");
        let rule = r#"||video.test/api?$xhr,1p,replace=/"ads"/"no_ads"/"#;
        let (sent, _) = run(&dir, &[COOKIES], false, &[(LISTS[2].1, rule), (COOKIES, &rule.replace("video.test", "extra.test"))]);
        let js = sent.last().unwrap().early_script("https://www.video.test/").unwrap();
        assert!(js.contains(r#"trustedReplaceFetchResponse("/\"ads\"/", "\"no_ads\"", "/api?")"#) && js.contains("trustedReplaceXhrResponse("), "{js}");
        assert!(sent.last().unwrap().early_script("https://extra.test/").is_none()); // only trusted lists may do this
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn early_scripts_stay_the_same_and_reach_frames() {
        let mut set = FilterSet::new(false);
        let rules: String = (0..20).map(|n| format!("player.test##+js(set, ads.n{n}, false)\nplayer.test##.box{n}\n")).collect();
        set.add_filter_list(rules + "news.test##.promo", ParseOptions::default());
        let s = Shields::default();
        let rules = Engine::new_with_filter_set(set).serialize();
        s.install(compiled(rules.clone(), read_resources(Path::new("none"))));
        let first = s.early_script("https://player.test/a").unwrap();
        for n in 0..5 {
            assert_eq!(s.early_script(&format!("https://player.test/{n}")).unwrap(), first);
        }
        let frame = s.frame_early_script("https://player.test/embed/1", PAGE).unwrap();
        assert!(frame == first && s.frame_early_script("https://player.test/", PAGE).unwrap() == frame);
        assert!(s.frame_early_script("https://other.test/", PAGE).is_none() && s.frame_early_script("about:blank", PAGE).is_none());
        s.off.borrow_mut().insert("player.test".into()); // counts for the site itself, not for its frames elsewhere
        assert!(s.early_script("https://player.test/").is_none() && s.frame_early_script("https://player.test/", PAGE).is_some());
        s.off.borrow_mut().insert("news.test".into());
        assert!(s.frame_early_script("https://player.test/", PAGE).is_none());
        // Newer filters replace what was kept.
        s.off.borrow_mut().clear();
        s.install(compiled(Engine::new_with_list_text("player.test##.x").serialize(), vec![]));
        assert!(s.early_script("https://player.test/").is_none());
    }

    #[test]
    fn quick_fixes_are_fetched_more_often() {
        let dir = folder("quick");
        run(&dir, &[], false, &[]);
        assert!(!outdated(&dir, &[]) && outdated(&dir, &[COOKIES.into()]));
        let day_old = std::time::SystemTime::now() - Duration::from_secs(24 * 3600);
        for l in LISTS {
            fs::File::options().write(true).open(dir.join("filters").join(l.0)).unwrap().set_modified(day_old).unwrap();
        }
        assert!(outdated(&dir, &[]));
        let (_, asked) = run(&dir, &[], false, &[]);
        assert!(asked.len() == 1 && asked[0].ends_with("/quick-fixes.min.txt") && !outdated(&dir, &[]));
        let _ = fs::remove_dir_all(dir);
    }
}
