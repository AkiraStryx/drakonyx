//! Settings, bookmarks and the open-tab session, kept in one small JSON file.

use crate::{bookmarks::Bookmark, nord::Account};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, path::{Path, PathBuf}};

#[derive(Serialize, Deserialize, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Page {
    pub title: String,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<u32>,
    #[serde(skip_serializing_if = "is_first")]
    pub workspace: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
}
fn is_first(n: &usize) -> bool {
    *n == 0
}

/// Tabs that belong together, with a name and a colour.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Group {
    pub id: u32,
    pub name: String,
    pub color: u32,
    pub collapsed: bool,
}

/// A website in the sidebar.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct SideApp {
    pub name: String,
    pub url: String,
}

/// What a site may use, as last reported by the web engine.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Permission {
    pub site: String,
    pub kind: i32,
    pub allow: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Seconds in the background before a tab is suspended. 0 = never.
    pub sleep_secs: u64,
    /// Seconds in the background before a tab's memory is freed. 0 = never.
    pub discard_secs: u64,
    pub search: String,
    pub shields_off: BTreeSet<String>,
    /// Block ads and trackers, and windows that pages open by themselves.
    pub block_ads: bool,
    pub block_popups: bool,
    /// Sites that may open windows by themselves.
    pub popup_sites: BTreeSet<String>,
    /// Whether videos may start by themselves: one of the rules in autoplay.rs, and the sites where they always may.
    pub autoplay: u8,
    pub autoplay_sites: BTreeSet<String>,
    /// The web engine's own tracking protection at its highest level.
    pub strict_tracking: bool,
    /// Go straight to where a link leads, without the tracker or copied page in between.
    pub skip_detours: bool,
    /// Sites that are forgotten when their last tab closes, and those whose data is still to be deleted.
    pub forget_sites: BTreeSet<String>,
    pub forget_pending: crate::forget::Due,
    /// Open the tabs from last time. Pinned ones always come back.
    pub restore_tabs: bool,
    /// Install a downloaded update before Drakonyx opens.
    pub auto_update: bool,
    pub bookmarks: Vec<Bookmark>,
    /// The strip under the address bar, which shows only when there are bookmarks.
    pub bookmarks_bar: bool,
    /// Site data is to be deleted as soon as the web engine next starts.
    pub clear_pending: bool,
    /// Still true at the start if Drakonyx didn't end properly last time.
    pub running: bool,
    /// Open sites with HTTPS, and ask before opening one that doesn't have it.
    pub https: bool,
    pub permissions: Vec<Permission>,
    /// Changes the web engine is still to be told: (site, kind, new state).
    pub permission_changes: Vec<(String, i32, i32)>,
    /// Kinds of permission that no site gets.
    pub refused: BTreeSet<i32>,
    pub nord: Option<Account>,
    pub theme: usize,
    /// A colour of the user's own in place of the theme's.
    pub accent: Option<u32>,
    pub sounds: bool,
    pub sidebar: bool,
    pub side_apps: Vec<SideApp>,
    pub speed_dial: bool,
    pub dials: Vec<Page>,
    pub vertical_tabs: bool,
    pub groups: Vec<Group>,
    pub workspaces: Vec<String>,
    pub workspace: usize,
    /// Show every site dark, except these.
    pub dark_pages: bool,
    pub light_sites: BTreeSet<String>,
    /// In MB, percent of the whole PC, and KB per second. 0 = no limit.
    pub ram_limit: u64,
    pub cpu_limit: u32,
    pub net_limit: u64,
    #[serde(deserialize_with = "whole_ones")]
    pub extensions: Vec<crate::extensions::Extension>,
    /// The extension whose page new tabs show in place of Drakonyx's own.
    pub new_tab: Option<String>,
    /// When updates for them were last looked for, in seconds since 1970.
    pub extensions_checked: u64,
    /// Addresses of block lists the user added.
    pub lists: Vec<String>,
    /// Make this PC harder to recognise from its graphics, sound and hardware.
    pub disguise: bool,
    pub clear_on_exit: bool,
    pub offer_passwords: bool,
    /// Ask where to save each download.
    pub ask_where: bool,
    /// Where downloads go, if not to Windows' folder for them, and where the user last saved one when asked.
    pub download_dir: Option<PathBuf>,
    pub save_dir: Option<PathBuf>,
    pub window: Option<[i32; 4]>,
    pub maximized: bool,
    pub tabs: Vec<Page>,
    pub active: usize,
}

impl Default for State {
    fn default() -> Self {
        Self {
            sleep_secs: 30,
            discard_secs: 5 * 60,
            search: crate::address::ENGINES[0].1.into(),
            shields_off: BTreeSet::new(),
            block_ads: true,
            block_popups: true,
            popup_sites: BTreeSet::new(),
            autoplay: crate::autoplay::ALLOW,
            autoplay_sites: BTreeSet::new(),
            strict_tracking: false,
            skip_detours: true,
            forget_sites: BTreeSet::new(),
            forget_pending: Default::default(),
            restore_tabs: true,
            auto_update: true,
            bookmarks: vec![],
            bookmarks_bar: true,
            clear_pending: false,
            running: false,
            https: true,
            permissions: vec![],
            permission_changes: vec![],
            refused: BTreeSet::new(),
            nord: None,
            theme: 0,
            accent: None,
            sounds: false,
            sidebar: false,
            side_apps: [("Discord", "https://discord.com/app"), ("WhatsApp", "https://web.whatsapp.com/"), ("Twitch", "https://www.twitch.tv/"), ("YouTube Music", "https://music.youtube.com/")]
                .map(|(name, url)| SideApp { name: name.into(), url: url.into() }).into(),
            speed_dial: true,
            dials: vec![],
            vertical_tabs: false,
            groups: vec![],
            workspaces: vec!["Main".into()],
            workspace: 0,
            dark_pages: false,
            light_sites: BTreeSet::new(),
            ram_limit: 0,
            cpu_limit: 0,
            net_limit: 0,
            extensions: vec![],
            new_tab: None,
            extensions_checked: 0,
            lists: vec![],
            disguise: false,
            clear_on_exit: false,
            offer_passwords: true,
            ask_where: true,
            download_dir: None,
            save_dir: None,
            window: None,
            maximized: false,
            tabs: vec![],
            active: 0,
        }
    }
}

/// The extensions that make sense. One that doesn't, perhaps from another version of Drakonyx, must not cost the user the rest of the file.
fn whole_ones<'a, D: serde::Deserializer<'a>>(d: D) -> Result<Vec<crate::extensions::Extension>, D::Error> {
    use crate::extensions::Extension;
    let whole = |e: &Extension| e.id.len() == 32 && e.id.bytes().all(|b| (b'a'..=b'p').contains(&b)) && e.folder.starts_with(&e.id) && !e.folder.contains(['/', '\\', ':']);
    let mut all: Vec<Extension> = vec![];
    for mut v in serde_json::Value::deserialize(d)?.as_array_mut().into_iter().flatten().map(serde_json::Value::take) {
        let waiting = v.as_object_mut().and_then(|o| o.remove("waiting"));
        let Ok(mut e) = serde_json::from_value::<Extension>(v) else { continue };
        e.waiting = waiting.and_then(|w| serde_json::from_value(w).ok()).filter(|w: &Box<Extension>| whole(w) && w.id == e.id);
        if whole(&e) && !all.iter().any(|o| o.id == e.id) {
            all.push(e);
        }
    }
    Ok(all)
}

/// `EMBER_DATA_DIR` overrides the profile location (used for testing).
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("EMBER_DATA_DIR") {
        return d.into();
    }
    data_dir_in(&PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_else(|| ".".into())))
}

/// The browser was called Ember until 0.12. What it kept stays where it is: the web engine knows its extensions by their full
/// path, and moving everything while something still has a file open could cost the user their sign-ins.
fn data_dir_in(local: &Path) -> PathBuf {
    let (new, old) = (local.join("Drakonyx"), local.join("Ember"));
    // Up to 0.13.0, passwords stayed when someone deleted the rest. A damaged file is set aside until the next one is written.
    let kept = |dir: &Path| fs::read_dir(dir).into_iter().flatten().flatten().any(|f| {
        f.file_name().to_str().is_some_and(|n| ["state.json", "logins.dat"].contains(&n) || n.starts_with("state.damaged"))
    });
    if !kept(&new) && kept(&old) { old } else { new }
}

/// The browser's own pages, as they were written when it was called Ember.
fn with_new_name(text: &[u8]) -> Vec<u8> {
    let Ok(mut text) = String::from_utf8(text.to_vec()) else { return text.to_vec() };
    for page in crate::address::OWN {
        text = text.replace(&format!("\"{}\"", page.replacen("drakonyx:", "ember:", 1)), &format!("\"{page}\""));
    }
    text.into_bytes()
}

/// Reads one of Drakonyx's own files. `None` if there is none yet.
/// If it exists but can't be read, Drakonyx stops: it would soon replace what is in it with nothing.
pub fn read(file: &Path) -> Option<Vec<u8>> {
    let mut tries = 0;
    loop {
        match fs::read(file) {
            Ok(text) => return Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            // Another program, such as a virus scanner, may have it open for a moment.
            Err(_) if tries < 20 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => stop(&format!("Drakonyx can't read one of its files, so it didn't start.\n\n{e}\n\n{}", file.display())),
        }
    }
}

fn stop(text: &str) -> ! {
    crate::app::alert(text);
    std::process::exit(1)
}

/// Drakonyx has never been used with this folder. To be asked before `load`, which can set a damaged file aside.
pub fn is_new(dir: &Path) -> bool {
    matches!(dir.join("state.json").try_exists(), Ok(false))
}

pub fn load(dir: &Path) -> State {
    let file = dir.join("state.json");
    let Some(text) = read(&file) else { return State::default() };
    let state = serde_json::from_slice(&with_new_name(&text)).map(|mut s: State| {
        // The defaults of the first version, which kept far more tabs in memory.
        if (s.sleep_secs, s.discard_secs) == (60, 900) {
            (s.sleep_secs, s.discard_secs) = (30, 300);
        }
        // What earlier versions searched with.
        if s.search.starts_with("https://search.brave.com/") {
            s.search = crate::address::ENGINES[0].1.into();
        }
        if s.workspaces.is_empty() {
            s.workspaces.push("Main".into());
        }
        let last = s.workspaces.len() - 1;
        s.workspace = s.workspace.min(last);
        s.tabs.iter_mut().for_each(|t| t.workspace = t.workspace.min(last));
        s
    });
    state.unwrap_or_else(|_| {
        // Keep the unreadable file, so bookmarks can be recovered by hand.
        let kept = (1..100).map(|n| dir.join(if n == 1 { "state.damaged.json".into() } else { format!("state.damaged{n}.json") })).find(|p| !p.exists());
        if kept.is_none_or(|p| fs::rename(&file, p).is_err()) {
            stop(&format!("Drakonyx's settings file is damaged and could not be set aside, so it didn't start.\n\n{}", file.display()));
        }
        State::default()
    })
}

/// Returns whether it is safely on disk.
pub fn save(dir: &Path, state: &State) -> bool {
    thread_local!(static LAST: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(vec![]) });
    let Ok(json) = serde_json::to_vec(state) else { return false };
    LAST.with_borrow_mut(|last| {
        if *last == json {
            return true; // some pages change their title all the time
        }
        let saved = write_atomic(&dir.join("state.json"), &json).is_ok();
        if saved {
            *last = json;
        }
        saved
    })
}

pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut file = fs::File::create(&tmp)?;
    std::io::Write::write_all(&mut file, data)?;
    // Without this, a power cut could leave the new name on an empty file.
    file.sync_all()?;
    drop(file);
    fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_ember_kept_is_still_used() {
        let local = std::env::temp_dir().join(format!("drakonyx-name-{}", std::process::id()));
        assert_eq!(data_dir_in(&local), local.join("Drakonyx"));
        fs::create_dir_all(local.join("Ember")).unwrap();
        assert_eq!(data_dir_in(&local), local.join("Drakonyx"), "nothing of ours in it");
        fs::write(local.join("Ember/state.json"), r#"{"tabs":[{"url":"ember:settings","title":"Settings"},{"url":"https://a.test/?q=ember:settings","title":"ember:x"}]}"#).unwrap();
        assert_eq!(data_dir_in(&local), local.join("Ember"));
        let tabs: Vec<String> = load(&local.join("Ember")).tabs.into_iter().map(|t| t.url).collect();
        assert_eq!(tabs, ["drakonyx:settings", "https://a.test/?q=ember:settings"]);
        for other in ["logins.dat", "state.damaged.json"] {
            fs::rename(local.join("Ember/state.json"), local.join("Ember").join(other)).unwrap();
            assert_eq!(data_dir_in(&local), local.join("Ember"), "{other}");
            fs::rename(local.join("Ember").join(other), local.join("Ember/state.json")).unwrap();
        }
        assert!(crate::app::window_class(&local.join("Ember")).to_string_lossy().starts_with("EmberWindow"));
        assert!(crate::app::window_class(&local.join("Drakonyx")).to_string_lossy().starts_with("DrakonyxWindow"));
        fs::create_dir_all(local.join("Drakonyx")).unwrap();
        fs::write(local.join("Drakonyx/state.json"), "{}").unwrap();
        assert_eq!(data_dir_in(&local), local.join("Drakonyx"));
        fs::remove_dir_all(local).unwrap();
    }

    #[test]
    fn an_old_file_skips_detours_and_forgets_nothing() {
        let s: State = serde_json::from_str(r#"{"https":false}"#).unwrap();
        assert!(s.skip_detours && s.forget_sites.is_empty() && s.forget_pending.is_empty());
    }

    #[test]
    fn broken_extensions_cost_nothing_else() {
        let id = |c: &str| c.repeat(32);
        let e = |i: &str, folder: &str, more: &str| format!(r#"{{"id":"{i}","folder":"{folder}","name":"N"{more}}}"#);
        let (a, b) = (id("a"), id("b"));
        let good = e(&a, &format!("{a}_1"), "");
        let list = [good.clone(), good.clone(), "7".into(), "null".into(), e("short", "short_1", ""), e(&b, "../..", ""), e(&b, &format!("{b}_/x"), ""), e(&b, &format!("{b}_1"), r#","store":"Later""#),
            e(&b, &format!("{b}_1"), r#","on":true,"waiting":{"id":5},"of_a_newer_version":[1]"#)].join(",");
        let s: State = serde_json::from_str(&format!(r#"{{"theme":3,"extensions":[{list}]}}"#)).unwrap();
        assert_eq!(s.extensions.iter().map(|e| (e.id.as_str(), e.on)).collect::<Vec<_>>(), [(a.as_str(), false), (b.as_str(), true)]);
        assert!(s.theme == 3 && s.extensions[1].waiting.is_none());
        for odd in ["null", "{}", "5", r#""x""#] {
            assert!(serde_json::from_str::<State>(&format!(r#"{{"theme":3,"extensions":{odd}}}"#)).is_ok_and(|s| s.theme == 3 && s.extensions.is_empty()), "{odd}");
        }
        let s: State = serde_json::from_str(&format!(r#"{{"extensions":[{}]}}"#, e(&a, &format!("{a}_1"), &format!(r#","waiting":{}"#, e(&a, &format!("{a}_2"), ""))))).unwrap();
        let again: State = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert!(again.extensions == s.extensions && s.extensions[0].waiting.is_some());
    }

    #[test]
    fn only_the_old_search_engine_is_replaced() {
        let dir = std::env::temp_dir().join(format!("ember-engine-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let with = |search: &str| {
            fs::write(dir.join("state.json"), format!(r#"{{"search":"{search}"}}"#)).unwrap();
            load(&dir).search
        };
        assert_eq!(with("https://search.brave.com/search?q="), crate::address::ENGINES[0].1);
        assert_eq!(with(crate::address::ENGINES[1].1), crate::address::ENGINES[1].1);
        assert_eq!(with("https://mine.test/?q="), "https://mine.test/?q=");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_files_from_before_a_setting() {
        let old: State = serde_json::from_str(r#"{"popup_sites":["a.com"],"theme":2}"#).unwrap();
        assert!(old.theme == 2 && old.popup_sites.contains("a.com") && old.autoplay == crate::autoplay::ALLOW && old.autoplay_sites.is_empty() && !old.strict_tracking);
        let new = State { autoplay: crate::autoplay::NEVER, autoplay_sites: ["b.com".to_string()].into(), strict_tracking: true, ..old };
        let again: State = serde_json::from_slice(&serde_json::to_vec(&new).unwrap()).unwrap();
        assert!(again.autoplay == crate::autoplay::NEVER && again.autoplay_sites.contains("b.com") && again.strict_tracking);
    }

    #[test]
    fn only_a_folder_without_settings_is_new() {
        let dir = std::env::temp_dir().join(format!("ember-new-{}", std::process::id()));
        assert!(is_new(&dir)); // no folder yet
        fs::create_dir_all(&dir).unwrap();
        assert!(is_new(&dir));
        for text in ["{}", "damaged"] {
            fs::write(dir.join("state.json"), text).unwrap();
            assert!(!is_new(&dir), "{text}");
        }
        assert!(save(&dir, &load(&dir)) && !is_new(&dir)); // the damaged file was set aside and a new one made
        let _ = fs::remove_dir_all(dir);
    }
}
