//! Extensions in the engine: loading them, their pop-ups, and what they expect a browser to do for them.

use super::*;
use crate::{extensions::{self, Extension}, webext::{self, Found, Granted, Ready, Shortcut, Step}};
use serde_json::Value;
use std::collections::BTreeMap;

/// The timer for what must not wait for ever.
pub(super) const TIMER: usize = 79;
/// Asks workers what they have to say while the engine has a window of its own.
pub(super) const ASK: usize = 94;
/// How long pages wait at most until the extensions are in place.
const HOLD: Duration = Duration::from_millis(2000);
/// A press with this command opens or closes the side panel.
const SIDE: &str = "_execute_side_panel";
/// How many seconds a pop-up without a page of its own stays.
const STAY: u64 = 5;

pub enum News {
    /// What the engine has; it loaded one, under the id it gave it; it did something else.
    Has(Vec<Found>), Loaded(String, Option<String>), Did,
    /// A message from an extension, and the tab if it came from a page in one.
    Says { id: String, tab: Option<u32>, text: String },
    /// The service worker answered. `Err(true)`: ask again.
    Told(u32, std::result::Result<Value, bool>),
    /// Signing in for an extension ended with this address, in this tab. The extension has been told how it ended.
    Signed { tab: u32, id: String, ticket: String, url: String }, Answered(u32, bool),
    /// The item for giving an extension the page was in the menu, and was picked.
    Picked,
    Shortcut(Shortcut),
    /// The pop-up with this number: its controller, that its page can open, a window it opens, and its end (0: whichever is open).
    Controller(u32, Result<ICoreWebView2Controller>), Dressed(u32), Opens { id: String, url: String, background: bool }, Close(u32),
    /// It lost the focus.
    Left(u32),
    /// Tabs of extensions that are gone are to be closed.
    Tidy,
    Time,
    /// The engine has shown a window of its own, or a second has passed with the developer tools open. Meanwhile service workers can't call.
    Windows,
}

/// What the button of an extension shows, as far as it changed that itself.
#[derive(Clone, PartialEq, Default, Debug)]
pub(super) struct Button {
    pub text: String,
    /// Red, green, blue, and how solid it is.
    pub color: [u8; 4],
    pub title: String,
    /// Its picture, in the folder of the extension.
    pub icon: Option<PathBuf>,
    /// The whole address, or empty if a click is only told to the extension.
    popup: String,
}

/// The window below the button. Without a `path` it stays unseen, and only gives the engine a page to work with.
struct Bubble {
    n: u32,
    id: String,
    path: Option<String>,
    /// The address of the tab in front.
    over: String,
    hwnd: HWND,
    at: (i32, i32),
    live: Option<Live>,
    /// Drakonyx's script is in place; the extension has been given the page; its own page is opening.
    dressed: bool,
    granted: bool,
    went: bool,
    size: Option<(i32, i32)>,
    since: Instant,
    /// How many seconds an unseen one stays without a click to work on.
    stay: u64,
    born: u32,
}

/// How signing in ended, on its way to the extension. The tab closes once it is there.
struct Answer { n: u32, id: String, js: String, tab: Option<u32>, tries: u32, waits: bool, done: bool, asked: Instant, since: Instant }

#[derive(PartialEq, Clone, Copy)]
enum Stage { Offer, Pick, Take, Last }

/// A click on a button or a shortcut, on its way to the extension.
struct Press { n: u32, id: String, command: Option<String>, stage: Stage, js: String, tries: u32, waits: bool, asked: Instant, since: Instant, item: String, over: String }

#[derive(Default)]
pub(super) struct Plugins {
    /// Those that may run now.
    ready: BTreeMap<String, Ready>,
    granted: BTreeMap<String, Granted>,
    /// Those that the engine refused, with the stamp of what it was given.
    broken: BTreeMap<String, String>,
    /// Pages wait until then, and nothing else is started while the engine is `busy`.
    until: Option<Instant>,
    busy: Option<Instant>,
    again: bool,
    /// The engine starts again after that.
    restart: bool,
    found: Vec<Found>,
    steps: VecDeque<Step>,
    buttons: BTreeMap<String, Button>,
    bubble: Option<Bubble>,
    press: Option<Press>,
    answers: Vec<Answer>,
    /// The tab for signing in that is shown once it has a page.
    next: Option<u32>,
    counter: u32,
    births: u32,
    /// The pop-up that closed last, as a click on its button takes the focus from it first.
    left: Option<(String, Instant)>,
    /// The side panel that was told which page is in front, and what it was told.
    front: Option<(u32, (i64, usize, u32))>,
    /// Where the button of each was last.
    places: BTreeMap<String, (i32, i32)>,
}

impl Plugins {
    pub(super) fn holding(&self) -> bool { self.until.is_some() }
    pub(super) fn is_busy(&self) -> bool { self.busy.is_some() }

    /// Nothing that the old engine was asked will be answered.
    pub(super) fn engine_gone(&mut self) {
        (self.busy, self.until, self.again, self.restart) = (None, None, false, false);
        self.steps.clear();
        self.found.clear();
    }
}

impl App {
    /// Makes the engine's extensions match `state.extensions`: after a start and after every change.
    pub(super) fn sync_extensions(&mut self) {
        self.ready_extensions();
        if self.state.extensions.is_empty() && webext::loaded(&self.dir).is_empty() {
            return;
        }
        if self.plugins.busy.is_some() {
            self.plugins.again = true;
            return;
        }
        // Without a page, this is done when the next one opens.
        if self.closing.is_none() && self.extension_view().is_some_and(|v| webext::find(&v).is_ok()) {
            self.plugins.until = Some(Instant::now() + HOLD);
            self.plugins.busy = Some(Instant::now() + Duration::from_secs(20));
            self.tick_soon();
        }
    }

    /// The button of an extension was clicked: opens its pop-up below (x, y) of the window, in pixels, or tells it.
    /// The right edge of the pop-up is at x, as with menus.
    pub(super) fn use_extension(&mut self, id: &str, x: i32, y: i32) {
        self.plugins.places.insert(id.into(), (x, y));
        self.press(id, None);
    }

    /// Closes the pop-up. Returns whether there was one.
    pub(super) fn close_popup(&mut self) -> bool {
        let Some(b) = self.plugins.bubble.take() else { return false };
        if self.plugins.press.as_ref().is_some_and(|p| p.id == b.id) {
            self.drop_press();
        }
        self.plugins.left = Some((b.id.clone(), Instant::now()));
        drop(b.live);
        unsafe { let _ = DestroyWindow(b.hwnd); }
        true
    }

    /// Another tab is in front now. A page that only keeps an extension at work stays.
    pub(super) fn leave_popup(&mut self) {
        if self.plugins.bubble.as_ref().is_some_and(|b| b.stay <= STAY) {
            self.close_popup();
        }
    }

    pub(super) fn extension_options(&mut self, id: &str) {
        let Some(path) = self.extension(id).and_then(|e| e.options.clone()) else { return };
        let url = page_of(id, &path);
        match self.tabs.iter().position(|t| address::without_fragment(&t.url) == url && t.side.is_none()) {
            Some(i) => self.activate(i),
            None => {
                let at = self.add_tab(url, String::new(), false);
                self.activate(at);
            }
        }
    }

    /// What it shows on its button. `None` if it never changed anything.
    pub(super) fn extension_button(&self, id: &str) -> Option<&Button> {
        self.plugins.buttons.get(id)
    }

    /// Whether the engine refused it.
    pub(super) fn extension_broken(&self, id: &str) -> bool {
        self.plugins.broken.contains_key(id)
    }

    /// It could send pages around the VPN, so it is off while that is wanted, connected or not.
    pub(super) fn held_for_vpn(&self, e: &Extension) -> bool {
        self.state.nord.as_ref().is_some_and(|n| n.on) && self.finds_ways(e)
    }

    fn finds_ways(&self, e: &Extension) -> bool {
        e.asks.iter().any(|a| a == webext::ROUTE) || self.plugins.granted.get(&e.id).is_some_and(|g| g.permissions.contains(webext::ROUTE))
    }

    fn extension(&self, id: &str) -> Option<&Extension> {
        self.state.extensions.iter().find(|e| e.id == id && e.on && !self.held_for_vpn(e))
    }

    /// Any page that the engine's extensions belong to. Private ones don't have them.
    fn extension_view(&self) -> Option<ICoreWebView2> {
        self.tabs.iter().filter(|t| !t.private).find_map(Tab::live).or(self.plugins.bubble.as_ref().and_then(|b| b.live.as_ref())).map(|l| l.view.clone())
    }

    fn tick_soon(&self) {
        unsafe { SetTimer(Some(self.hwnd), TIMER, 60, None); }
    }

    // New tabs

    /// The page that new tabs show in place of Drakonyx's own, if the user chose one and it can be shown.
    pub(super) fn new_tab_page(&self) -> Option<String> {
        let e = self.extension(self.state.new_tab.as_ref()?)?;
        // Before the engine starts, nothing is ready yet. `ready_extensions` looks again then.
        let there = self.env.is_none() && !self.env_pending || self.plugins.ready.contains_key(&e.id);
        e.new_tab_page().filter(|_| there && !self.extension_broken(&e.id)).map(|p| page_of(&e.id, p))
    }

    /// New tabs whose page can't be shown any more, or isn't wanted, get Drakonyx's own.
    pub(super) fn settle_new_tabs(&mut self) {
        let page = self.new_tab_page();
        for i in 0..self.tabs.len() {
            let t = &self.tabs[i];
            if t.new_tab.is_none() || t.new_tab == page {
                continue;
            }
            let new = t.is_new();
            if new {
                self.empty(i);
            }
            let t = &mut self.tabs[i];
            t.new_tab = None;
            if new {
                (t.crashed, t.icon, t.icon_from, t.packed, t.resting) = (false, None, Default::default(), None, None);
                t.url.clear();
                t.title.clear();
                t.past.clear();
                t.future.clear();
                if i == self.active && !self.composing() {
                    self.show_address();
                    self.focus_page();
                }
            }
        }
    }

    // The VPN

    /// Changes something about the VPN. Extensions that could go around it are off before that counts.
    pub(super) fn switch_vpn(&mut self, on: bool, change: impl FnOnce(&mut Account)) {
        let stops = on && self.state.nord.as_ref().is_some_and(|n| !n.on) && self.state.extensions.iter().any(|e| e.on && self.finds_ways(e));
        // They may have connections open that don't use the VPN. Only the engine's end is sure to be theirs as well.
        if stops && self.env.is_some() && self.loses_something() && !dialog::confirm(self.hwnd, "NordVPN",
            "An extension that could go around the VPN is switched off for this, and open pages will reload once. Downloads stop, a few sites may ask you to sign in again, private tabs lose their data, and so does text you have typed but not sent.\n\nGo ahead?") {
            return;
        }
        let Some(n) = &mut self.state.nord else { return };
        change(n);
        self.save();
        self.apply_vpn();
        if stops { self.restart_without_held() } else { self.sync_extensions() }
    }

    fn loses_something(&self) -> bool {
        !self.fetching.is_empty() || self.tabs.iter().any(|t| t.live().is_some())
    }

    /// Starts the engine again. Extensions that must not run with the VPN are switched off before, so that they don't start with it.
    pub(super) fn restart_without_held(&mut self) {
        if self.state.extensions.iter().any(|e| e.on && self.held_for_vpn(e)) {
            self.sync_extensions();
            if self.plugins.busy.is_some() {
                self.plugins.busy = Some(Instant::now() + Duration::from_secs(3));
                self.plugins.restart = true; // `synced` continues
                return;
            }
        }
        self.restart_engine();
    }

    // Loading

    /// Gets their files ready, before the engine starts or is told of them.
    pub(super) fn ready_extensions(&mut self) {
        self.plugins.granted = if self.state.extensions.is_empty() { Default::default() } else { webext::granted(&self.dir) };
        let mut ready = BTreeMap::new();
        for e in self.state.extensions.iter().filter(|e| e.on) {
            let held = self.held_for_vpn(e);
            let done = webext::prepare(&extensions::folder(&self.dir, e), &e.id, self.plugins.granted.get(&e.id).unwrap_or(&Granted::default()), held);
            if held {
                // The engine may read that before Drakonyx can switch it off, and has to load it anew afterwards.
                let mut loaded = webext::loaded(&self.dir);
                if loaded.get(&e.id).is_some_and(|s| !s.is_empty()) {
                    loaded.insert(e.id.clone(), String::new());
                    webext::keep_loaded(&self.dir, &loaded);
                }
            } else if let Ok(r) = done {
                ready.insert(e.id.clone(), r);
            }
        }
        let p = &mut self.plugins;
        p.ready = ready;
        p.broken.retain(|id, stamp| p.ready.get(id).is_some_and(|r| r.stamp == *stamp));
        p.buttons.retain(|id, _| p.ready.contains_key(id));
        *self.guard.extensions.borrow_mut() = p.ready.keys().cloned().collect();
        *self.guard.workers.borrow_mut() = p.ready.iter().filter(|r| r.1.worker).map(|(id, r)| (r.key.clone(), id.clone())).collect();
        *self.guard.shortcuts.borrow_mut() = p.ready.values().flat_map(|r| r.shortcuts.clone()).collect();
        self.settle_new_tabs();
        if self.tabs.iter().any(|t| self.is_orphan(t)) {
            post(Ev::Plugins(News::Tidy));
        }
        if self.plugins.bubble.as_ref().is_some_and(|b| !self.plugins.ready.contains_key(&b.id)) {
            self.close_popup();
        }
    }

    fn is_orphan(&self, t: &Tab) -> bool {
        address::is_extension(&t.url) && !address::extension(&t.url).is_some_and(|id| self.plugins.ready.contains_key(id))
    }

    fn next_step(&mut self) {
        let Some(view) = self.extension_view() else { return self.synced() };
        while let Some(step) = self.plugins.steps.pop_front() {
            let did = |_: bool| post(Ev::Plugins(News::Did));
            let item = |id: &str| self.plugins.found.iter().find(|f| f.id == id);
            let started = match &step {
                Step::Load(id) => self.extension(id).is_some_and(|e| {
                    let id = id.clone();
                    webext::load(&view, &extensions::folder(&self.dir, e), move |got| post(Ev::Plugins(News::Loaded(id.clone(), got)))).is_ok()
                }),
                Step::Turn(id, on) => item(id).is_some_and(|f| f.turn(*on, did).is_ok()),
                Step::Remove(id) => {
                    let started = item(id).is_some_and(|f| f.remove(did).is_ok());
                    let (mut loaded, mut granted) = (webext::loaded(&self.dir), webext::granted(&self.dir));
                    loaded.remove(id);
                    webext::keep_loaded(&self.dir, &loaded);
                    if granted.remove(id).is_some() {
                        webext::keep_granted(&self.dir, &granted);
                    }
                    started
                }
            };
            if started {
                return;
            }
        }
        self.synced();
    }

    /// The engine has them all, or can't be asked any more.
    fn synced(&mut self) {
        let p = &mut self.plugins;
        (p.busy, p.until) = (None, None);
        p.steps.clear();
        p.found.clear();
        let (again, restart) = (std::mem::take(&mut p.again), std::mem::take(&mut p.restart));
        self.held.drain(..).for_each(|id| post(Ev::Ready(id)));
        if restart {
            return self.restart_engine();
        }
        if again {
            return self.sync_extensions();
        }
        self.open_bubble();
    }

    fn loaded(&mut self, id: String, got: Option<String>) {
        let Some(stamp) = self.plugins.ready.get(&id).map(|r| r.stamp.clone()) else { return };
        let mut loaded = webext::loaded(&self.dir);
        if got.as_ref() == Some(&id) {
            loaded.insert(id.clone(), stamp);
            webext::keep_loaded(&self.dir, &loaded);
            // Its pages went with the old version, or were opened too early.
            for t in self.tabs.iter().filter(|t| address::extension(&t.url) == Some(&id) && t.shared.ready.get()) {
                if let Some(l) = t.live() { l.navigate(&t.url) }
            }
            return;
        }
        self.plugins.broken.insert(id.clone(), stamp);
        self.settle_new_tabs();
        // Another than what was asked for: away with it.
        if let Some(other) = got {
            loaded.insert(other, String::new());
            webext::keep_loaded(&self.dir, &loaded);
            self.plugins.again = true;
        }
    }

    // News

    pub(super) fn plugin_news(&mut self, news: News) {
        match news {
            News::Has(found) => if self.plugins.busy.is_some() {
                let has: Vec<_> = found.iter().map(|f| (f.id.clone(), f.on)).collect();
                let ready = self.plugins.ready.iter().filter(|r| !self.plugins.broken.contains_key(r.0)).map(|(id, r)| (id.clone(), r.stamp.clone())).collect();
                let wanted: Vec<_> = self.state.extensions.iter().map(|e| (e.id.clone(), e.on && !self.held_for_vpn(e))).collect();
                let mut loaded = webext::loaded(&self.dir);
                self.plugins.steps = webext::plan(&wanted, &has, &loaded, &ready).into();
                // Removed ones that the engine no longer knows either.
                let before = loaded.len();
                loaded.retain(|id, _| wanted.iter().any(|w| w.0 == *id) || has.iter().any(|h| h.0 == *id));
                if loaded.len() < before {
                    webext::keep_loaded(&self.dir, &loaded);
                }
                self.plugins.found = found;
                self.next_step();
            },
            News::Loaded(id, got) => {
                self.loaded(id, got);
                self.next_step();
            }
            News::Did => self.next_step(),
            News::Says { id, tab, text } => if let (Ok(m), true) = (serde_json::from_str::<Value>(&text), self.extension(&id).is_some()) {
                self.asked_by(&id, tab, &m);
            },
            News::Told(n, r) => if let Some(p) = self.plugins.press.as_mut().filter(|p| p.n == n) {
                match r {
                    Err(true) if p.tries < 40 => p.waits = true, // `News::Time` asks again
                    r => self.press_on(r.ok()),
                }
            },
            News::Signed { tab, id, ticket, url } => {
                // With its last page the engine would end, and the extension still has to do something with this.
                if self.plugins.bubble.is_none() && !self.tabs.iter().any(|t| t.id != tab && !t.private && t.live().is_some()) {
                    self.open_popup(&id, None, true);
                    if let Some(b) = &mut self.plugins.bubble { b.stay = 30 }
                }
                self.answer(&id, &ticket, Ok(&url), Some(tab));
            }
            News::Answered(n, there) => if let Some(a) = self.plugins.answers.iter_mut().find(|a| a.n == n) {
                (a.done, a.waits) = (there, !there); // `News::Time` asks again
                self.end_answers();
            },
            News::Picked => if self.plugins.press.as_ref().is_some_and(|p| p.stage == Stage::Pick) {
                self.press_on(None);
            },
            News::Shortcut(s) => match s.command.as_str() {
                SIDE | "_execute_sidebar_action" => self.use_side(&s.id),
                c if c.starts_with("_execute_") => self.press(&s.id, None),
                _ => self.press(&s.id, Some(s.command)),
            },
            News::Controller(n, r) => self.bubble_ready(n, r),
            News::Dressed(n) => if let Some(b) = self.plugins.bubble.as_mut().filter(|b| b.n == n) {
                b.dressed = true;
                self.open_bubble();
            },
            News::Opens { id, url, background } => self.open_for(&id, &url, background),
            News::Close(n) => if self.plugins.bubble.as_ref().is_some_and(|b| b.n == n || n == 0) {
                self.close_popup();
            },
            News::Left(n) => if let Some(b) = self.plugins.bubble.as_ref().filter(|b| b.n == n && b.size.is_some()) {
                // A window of its own, such as for choosing a file, may be in front.
                let mut front = unsafe { GetForegroundWindow() };
                while !front.is_invalid() && front != b.hwnd {
                    front = unsafe { GetWindow(front, GW_OWNER) }.unwrap_or_default();
                }
                if front.is_invalid() {
                    self.close_popup();
                }
            },
            News::Tidy => {
                let ids: Vec<u32> = self.tabs.iter().filter(|t| self.is_orphan(t)).map(|t| t.id).collect();
                for id in ids {
                    if let Some(i) = self.index(id) { self.close_tab(i) }
                }
            }
            News::Time => self.plugin_time(),
            News::Windows => self.ask_workers(),
        }
    }

    fn ask_workers(&mut self) {
        // Also once more after the last one closed: something may have been said just before.
        let view = self.extension_view();
        unsafe {
            if view.is_some() && webext::tools_open() { SetTimer(Some(self.hwnd), ASK, 1000, None); } else { let _ = KillTimer(Some(self.hwnd), ASK); }
        }
        if let Some(view) = view {
            self.plugins.ready.iter().filter(|r| r.1.worker).for_each(|(id, _)| webext::collect(&view, id));
        }
    }

    fn plugin_time(&mut self) {
        let now = Instant::now();
        if self.plugins.busy.is_some_and(|t| now >= t) {
            self.synced();
        }
        if self.plugins.until.take_if(|t| now >= *t).is_some() {
            self.held.drain(..).for_each(|id| post(Ev::Ready(id)));
        }
        if let Some(p) = &mut self.plugins.press {
            // It can fall asleep again while it is being asked, and then never answers.
            if std::mem::take(&mut p.waits) || p.stage != Stage::Pick && p.asked.elapsed().as_millis() > 900 {
                p.tries += 1;
                p.asked = now;
                self.tell_worker();
            } else if p.since.elapsed().as_millis() > if p.stage == Stage::Pick { 600 } else { 5000 } {
                self.press_on(None);
            }
        }
        for i in 0..self.plugins.answers.len() {
            let a = &mut self.plugins.answers[i];
            if !a.done && (std::mem::take(&mut a.waits) || a.asked.elapsed().as_millis() > 900) {
                (a.tries, a.asked) = (a.tries + 1, now);
                self.tell_answer(i);
            }
        }
        self.end_answers();
        if let Some(b) = &self.plugins.bubble {
            let idle = self.plugins.press.is_none();
            if b.path.is_none() && idle && b.since.elapsed().as_secs() >= b.stay {
                self.close_popup();
            } else if b.path.is_some() && b.went && b.size.is_none() && b.since.elapsed().as_secs() >= 3 {
                self.place_bubble(400, 300); // it never said how large it is
            }
        }
        let p = &self.plugins;
        if p.busy.is_none() && p.until.is_none() && p.press.is_none() && p.answers.is_empty() && p.bubble.as_ref().is_none_or(|b| b.size.is_some()) {
            unsafe { let _ = KillTimer(Some(self.hwnd), TIMER); }
        }
    }

    // What they ask for

    /// The engine says which extension it is from. `tab` if it came from a page in a tab.
    fn asked_by(&mut self, id: &str, tab: Option<u32>, m: &Value) {
        let text = |name: &str| m[name].as_str().unwrap_or_default().to_string();
        let in_popup = tab.is_none() && self.plugins.bubble.as_ref().is_some_and(|b| b.id == id && b.path.is_some());
        match m["do"].as_str().unwrap_or_default() {
            "open" => self.open_for(id, &text("url"), m["back"] == true),
            "signin" => self.sign_in(id, &text("n"), text("url")),
            "options" => self.extension_options(id),
            "search" => {
                let url = format!("{}{}", self.state.search, address::encode(&text("text")));
                if m["here"] == true && !self.tabs[self.active].private { self.go(url) } else { self.open_for(id, &url, false) }
            }
            "show" => {
                let n = |name: &str| m[name].as_u64().unwrap_or(u64::MAX) as usize;
                if let Some(i) = self.tab_at(n("at"), n("of"), &text("url")) {
                    self.activate(i);
                }
            }
            // Not over what the user does in another program.
            "popup" => if unsafe { GetForegroundWindow() } == self.hwnd && self.plugins.bubble.is_none() && !self.tabs[self.active].private {
                // The user hasn't clicked, so this doesn't give it the page.
                let Some(e) = self.extension(id) else { return };
                let popup = self.plugins.buttons.get(id).map(|b| b.popup.clone()).unwrap_or_else(|| e.popup.clone().unwrap_or_default());
                if !popup.is_empty() {
                    self.drop_press();
                    self.open_popup(id, Some(popup), true);
                }
            },
            // `kept`: what an open one shows changes, or it closes. To open one, the user has to be here.
            "panel" => {
                let (path, open) = (text("path"), self.side_of(id));
                if m["kept"] == true {
                    if open.is_some() {
                        if path.is_empty() { self.end_side() } else { self.show_side(id, &path) }
                    }
                } else if self.in_front() && !self.tabs[self.active].private && !self.busy_in_other_side(id) {
                    self.show_side(id, &path);
                }
            }
            "front" if tab.is_some() && tab == self.side_of(id).map(|i| self.tabs[i].id) => {
                self.plugins.front = None;
                self.tell_front();
            }
            "typed" => if let Some(tab) = tab { self.with(tab, |t| t.shared.typed.set(true)) },
            "close" if in_popup => { self.close_popup(); }
            "size" if in_popup => {
                let n = |name: &str, max| m[name].as_i64().unwrap_or(0).clamp(25, max) as i32;
                self.place_bubble(n("width", 800), n("height", 600));
            }
            // Only from a page, where the user has clicked something.
            "permit" if in_popup || tab.is_some() => {
                let list = |name: &str| m[name].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).take(50).collect::<Vec<_>>();
                self.permit(id, list("permissions"), list("origins"));
            }
            "button" => {
                let short = |s: String, n: usize| s.chars().filter(|c| !c.is_control()).take(n).collect::<String>();
                let color: Vec<u8> = m["color"].as_array().into_iter().flatten().filter_map(|c| c.as_u64().map(|c| c.min(255) as u8)).collect();
                let own = format!("chrome-extension://{id}/");
                let icon = text("icon").strip_prefix(&own).map(|p| p.split(['?', '#']).next().unwrap_or_default().to_string())
                    .filter(|p| crate::crx::is_safe(p))
                    .and_then(|p| Some(extensions::folder(&self.dir, self.extension(id)?).join(p)));
                let popup = Some(text("popup")).filter(|p| p.starts_with(&own)).unwrap_or_default();
                self.plugins.buttons.insert(id.into(), Button { text: short(text("text"), 8), color: color.try_into().unwrap_or([0; 4]), title: short(text("title"), 200), icon, popup });
            }
            _ => {}
        }
    }

    /// Whether the user is in Drakonyx's window, or the pop-up over it. No window is in front for a moment when that closes.
    fn in_front(&self) -> bool {
        let front = unsafe { GetForegroundWindow() };
        front.is_invalid() || front == self.hwnd || self.plugins.bubble.as_ref().is_some_and(|b| b.hwnd == front)
    }

    // The side panel

    pub(super) fn has_side(&self, id: &str) -> bool {
        self.plugins.ready.get(id).is_some_and(|r| r.panel.is_some())
    }

    /// Its panel, if that is open.
    pub(super) fn side_of(&self, id: &str) -> Option<usize> {
        self.side_open.and_then(|s| self.index(s)).filter(|&i| self.tabs[i].shared.panel.borrow().as_deref() == Some(id))
    }

    /// The user wants it open, or closed if it is.
    pub(super) fn use_side(&mut self, id: &str) {
        if self.side_of(id).is_some() {
            return self.command(Cmd::PanelClose);
        }
        self.press(id, Some(SIDE.into()));
    }

    /// The extension closes its panel by itself. That must not take the keyboard from what the user is typing elsewhere.
    fn end_side(&mut self) {
        if let Some(i) = self.side_open.take().and_then(|s| self.index(s)) {
            self.close_tab(i);
        }
        if self.in_front() && !self.editing() {
            self.focus_page();
        }
    }

    /// Whether the panel of another extension is open, with something in it that the user typed.
    fn busy_in_other_side(&self, id: &str) -> bool {
        self.side_open.and_then(|s| self.index(s)).is_some_and(|i| {
            let shared = &self.tabs[i].shared;
            shared.typed.get() && shared.panel.borrow().as_deref().is_some_and(|p| p != id)
        })
    }

    /// Opens a page of an extension in the panel of the sidebar.
    fn show_side(&mut self, id: &str, path: &str) {
        let (Some(e), Some(ready)) = (self.extension(id), self.plugins.ready.get(id)) else { return };
        let (url, name) = (page_of(id, path), e.name.clone());
        if !ready.side || !own_file(&url, id).is_some_and(|f| extensions::folder(&self.dir, e).join(f).is_file()) {
            return;
        }
        let Some(i) = self.side_of(id) else {
            let at = self.add_tab(url.clone(), name, false);
            (self.tabs[at].side, self.tabs[at].new_tab) = (Some(url), None);
            *self.tabs[at].shared.panel.borrow_mut() = Some(id.into());
            return self.open_panel(self.tabs[at].id);
        };
        let t = &mut self.tabs[i];
        if t.side.as_ref() != Some(&url) {
            (t.side, t.url) = (Some(url.clone()), url.clone());
            match t.live() {
                Some(l) if t.shared.ready.get() => l.navigate(&url),
                Some(_) => {} // opens the new address when ready
                None => self.load(i),
            }
        }
    }

    /// Tells the side panel of an extension which page is in front, as the engine takes the panel for that.
    /// Only its place among the pages: the extension may not be allowed to know its address.
    pub(super) fn tell_front(&mut self) {
        let Some(i) = self.side_open.and_then(|s| self.index(s)).filter(|&i| self.tabs[i].shared.panel.borrow().is_some()) else { return };
        let all = self.pages();
        let at = if self.tabs[self.active].private { Some(-1) } else { all.iter().position(|p| p.1 == Some(self.active)).map(|n| n as i64) };
        let now = (self.tabs[i].id, (at.unwrap_or(i64::MIN), all.len(), self.tabs[self.active].shared.born.get()));
        let Some(l) = self.tabs[i].live().filter(|_| self.plugins.front != Some(now)) else { return };
        let m = serde_json::json!({ "ember": "front", "at": at, "of": all.len() }).to_string();
        if unsafe { l.view.PostWebMessageAsJson(&HSTRING::from(m)) }.is_ok() {
            self.plugins.front = Some(now);
        }
    }

    /// Opens a tab for an extension: websites, and its own pages. Never files.
    fn open_for(&mut self, id: &str, url: &str, background: bool) {
        let url = match url {
            "" | "about:blank" | "chrome://newtab" | "chrome://newtab/" => String::new(),
            u if address::host(u).is_some() || address::extension(u) == Some(id) => u.into(),
            _ => return,
        };
        let at = self.add_tab(url, String::new(), false);
        if background { self.load(at) } else { self.activate(at) }
    }

    // Signing in

    /// Opens a website where the user signs in for an extension, in a tab, so that they see which one it is.
    fn sign_in(&mut self, id: &str, ticket: &str, url: String) {
        if !self.plugins.ready.get(id).is_some_and(|r| r.signs_in) || ticket.len() > 50 {
            return;
        }
        // One at a time. The last one may be of a page that is gone, so the new one counts.
        if let Some(old) = self.tabs.iter().position(|t| t.shared.sign_in.borrow().as_ref().is_some_and(|s| s.id == id)) {
            // What the user is busy with stays, and is an ordinary tab from now on.
            let shared = self.tabs[old].shared.clone();
            if !shared.typed.get() {
                self.close_tab(old);
            } else if let Some(s) = shared.sign_in.take() {
                self.sign_in_ended(s);
            }
        }
        let from = &self.tabs[self.active];
        if address::host(&url).is_none() || from.private {
            return self.answer(id, ticket, Err("User interaction required."), None);
        }
        let from = from.id;
        let at = self.add_tab(url, String::new(), false);
        self.tabs[at].opener = Some(from);
        *self.tabs[at].shared.sign_in.borrow_mut() = Some(web::SignIn { id: id.into(), ticket: Some(ticket.into()) });
        // Showing it closes the pop-up. If that is the only page, the extension's worker would end with it, so the tab gets its own first.
        if self.plugins.bubble.is_some() && !self.tabs.iter().any(|t| !t.private && t.live().is_some()) {
            self.plugins.next = Some(self.tabs[at].id);
            self.load(at);
        } else {
            self.activate(at);
        }
    }

    /// A tab has its page now, or can't have one.
    pub(super) fn show_sign_in(&mut self, tab: u32) {
        if self.plugins.next.take_if(|n| *n == tab).is_some() {
            if let Some(i) = self.index(tab) {
                self.activate(i);
            }
        }
    }

    /// The tab closed, or the user went elsewhere in it.
    pub(super) fn sign_in_ended(&mut self, s: web::SignIn) {
        if let Some(ticket) = s.ticket {
            self.answer(&s.id, &ticket, Err("The user did not approve access."), None);
        }
    }

    /// Only the worker of that extension hears this. It knows by the ticket who asked.
    fn answer(&mut self, id: &str, ticket: &str, how: std::result::Result<&str, &str>, tab: Option<u32>) {
        let js = format!("ember.signed({},{},{})", Value::from(ticket), Value::from(how.ok()), Value::from(how.err()));
        self.plugins.counter += 1;
        self.plugins.answers.push(Answer { n: self.plugins.counter, id: id.into(), js, tab, tries: 0, waits: false, done: false, asked: Instant::now(), since: Instant::now() });
        self.tell_answer(self.plugins.answers.len() - 1);
        self.tick_soon();
    }

    fn tell_answer(&self, i: usize) {
        let a = &self.plugins.answers[i];
        if let Some(view) = self.extension_view() {
            let n = a.n;
            webext::tell(&view, &a.id, &a.js, a.tries % 10 == 0, move |r| post(Ev::Plugins(News::Answered(n, r != Err(true)))));
        }
    }

    fn end_answers(&mut self) {
        // The unseen page has to be there before the last tab goes.
        let coming = self.plugins.bubble.as_ref().is_some_and(|b| b.live.is_none() && b.since.elapsed().as_secs() < 5);
        let gone = self.extension_view().is_none();
        while let Some(i) = self.plugins.answers.iter().position(|a| (a.done || gone || a.since.elapsed().as_secs() > 8) && !(coming && a.tab.is_some())) {
            if let Some(i) = self.plugins.answers.remove(i).tab.and_then(|t| self.index(t)) {
                self.close_tab(i);
            }
        }
    }

    /// The engine's pages that extensions know of, in the order they were made, with the tab of each.
    fn pages(&self) -> Vec<(u32, Option<usize>)> {
        let mut all: Vec<(u32, Option<usize>)> = self.tabs.iter().enumerate().filter(|t| !t.1.private && t.1.live().is_some()).map(|(i, t)| (t.shared.born.get(), Some(i))).collect();
        all.extend(self.plugins.bubble.iter().filter(|b| b.live.is_some()).map(|b| (b.born, None)));
        all.extend(self.fetching.iter().filter(|f| !f.2).map(|f| (f.1.born.get(), None)));
        all.sort_unstable();
        all
    }

    /// The tab of the engine's page number `at` of `of`, whose address is `url` if the extension may know it.
    fn tab_at(&self, at: usize, of: usize, url: &str) -> Option<usize> {
        let usable = |i: &usize| !self.tabs[*i].private && self.tabs[*i].side.is_none() && self.tabs[*i].live().is_some();
        let fits = |i: &usize| url.is_empty() || self.tabs[*i].live().is_some_and(|l| l.source() == url);
        let all = self.pages();
        if all.len() == of {
            if let Some(i) = all.get(at).and_then(|a| a.1).filter(fits).filter(usable) {
                return Some(i);
            }
        }
        // There are more than Drakonyx knows of, so only the address can tell, if no other has the same.
        let mut same = (0..self.tabs.len()).filter(|i| !url.is_empty() && usable(i) && fits(i));
        same.next().filter(|_| same.next().is_none())
    }

    /// The engine has made a page.
    pub(super) fn birth(&mut self) -> u32 {
        self.plugins.births += 1;
        self.plugins.births
    }

    /// Asks the user for what an extension wants on top of what it has. It starts anew with that.
    fn permit(&mut self, id: &str, permissions: Vec<String>, origins: Vec<String>) {
        let Some(e) = self.extension(id) else { return };
        let Some(more) = webext::may_ask(&extensions::folder(&self.dir, e), &permissions, &origins) else { return };
        let asks: Vec<String> = more.permissions.iter().chain(&more.origins).filter_map(|p| extensions::ask(p)).collect();
        let wants = extensions::meanings(&asks);
        let list = if wants.is_empty() { "Use more of what the browser offers it".into() } else { wants.join("\n– ") };
        if !dialog::confirm(self.hwnd, "Extension", &format!("{} wants to do more:\n\n– {list}\n\nAllow it? The extension starts again for that.", e.name)) {
            return;
        }
        let mut all = webext::granted(&self.dir);
        let g = all.entry(id.into()).or_default();
        g.permissions.extend(more.permissions);
        g.origins.extend(more.origins);
        webext::keep_granted(&self.dir, &all);
        self.sync_extensions();
    }

    // Clicks and shortcuts

    fn press(&mut self, id: &str, command: Option<String>) {
        let open = self.plugins.bubble.as_ref().is_some_and(|b| b.id == id);
        let left = self.plugins.left.take().is_some_and(|(l, t)| l == id && t.elapsed().as_millis() < 300);
        self.close_popup();
        self.plugins.left = None;
        let (Some(e), Some(ready)) = (self.extension(id), self.plugins.ready.get(id)) else { return };
        if command.is_none() && (open || left) {
            return; // the second click closes it
        }
        let t = &self.tabs[self.active];
        if t.private {
            return alert("Extensions don't work in private tabs, so that they can't keep anything of them.");
        }
        let popup = self.plugins.buttons.get(id).map(|b| b.popup.clone()).unwrap_or_else(|| e.popup.clone().unwrap_or_default());
        let web = address::host(&t.url).is_some() && t.live().is_some() && t.shared.ready.get();
        let side = command.as_deref() == Some(SIDE);
        if side && !ready.worker {
            let path = ready.panel.clone().unwrap_or_default();
            return self.show_side(id, &path);
        }
        let (asks, worker, over) = (ready.asks_page && web && !side, ready.worker, t.url.clone());
        self.drop_press();
        self.plugins.counter += 1;
        let n = self.plugins.counter;
        let shows = command.is_none() && !popup.is_empty();
        if shows || self.extension_view().is_none() {
            self.open_popup(id, Some(popup).filter(|_| shows), !(shows && asks));
        }
        if !worker || shows && !asks {
            return;
        }
        self.plugins.press = Some(Press { n, id: id.into(), command, stage: Stage::Offer, js: String::new(), tries: 0, waits: false, asked: Instant::now(), since: Instant::now(), item: format!("Drakonyx {}", webext::new_key()), over });
        self.tick_soon();
        if self.plugins.bubble.as_ref().is_some_and(|b| b.path.is_none()) {
            return; // `open_bubble` continues
        }
        if asks { self.offer_page() } else { self.act() }
    }

    fn drop_press(&mut self) {
        self.plugins.press = None;
        self.tabs.iter().for_each(|t| drop(t.shared.offered.take()));
    }

    fn ask_worker(&mut self, stage: Stage, js: String) {
        if let Some(p) = &mut self.plugins.press {
            (p.stage, p.js, p.tries, p.waits, p.since, p.asked) = (stage, js, 0, false, Instant::now(), Instant::now());
            self.tell_worker();
        }
    }

    fn tell_worker(&self) {
        if let (Some(p), Some(view)) = (&self.plugins.press, self.extension_view()) {
            let n = p.n;
            webext::tell(&view, &p.id, &p.js, p.tries % 10 == 0, move |r| post(Ev::Plugins(News::Told(n, r))));
        }
    }

    fn offer_page(&mut self) {
        let Some(js) = self.plugins.press.as_ref().map(|p| format!("ember.offer({})", Value::from(p.item.as_str()))) else { return };
        self.ask_worker(Stage::Offer, js);
    }

    /// The next part of a click, after an answer or too long without one.
    fn press_on(&mut self, answer: Option<Value>) {
        let Some(p) = &mut self.plugins.press else { return };
        match p.stage {
            Stage::Offer => {
                let t = &self.tabs[self.active];
                match t.live().filter(|_| answer == Some(true.into()) && t.url == p.over) {
                    Some(l) => {
                        (p.stage, p.since) = (Stage::Pick, Instant::now());
                        *t.shared.offered.borrow_mut() = Some(p.item.clone());
                        t.shared.quiet.set(Some(Instant::now() + Duration::from_millis(500)));
                        webext::right_click(&l.view);
                    }
                    None => self.act(),
                }
            }
            Stage::Pick => {
                self.tabs.iter().for_each(|t| drop(t.shared.offered.take()));
                self.ask_worker(Stage::Take, "ember.taken()".into());
            }
            Stage::Take => self.act(),
            Stage::Last => {
                let (id, side) = (p.id.clone(), p.command.as_deref() == Some(SIDE));
                self.drop_press();
                if let Some(path) = answer.as_ref().and_then(|a| a["panel"].as_str()) {
                    return match self.side_of(&id) {
                        Some(_) => self.command(Cmd::PanelClose),
                        None if path.is_empty() && side => alert("This extension has nothing to show in a side panel right now."),
                        None => self.show_side(&id, path),
                    };
                }
                if let Some(url) = answer.as_ref().and_then(Value::as_str).filter(|u| !u.is_empty() && address::extension(u) == Some(&id)) {
                    self.close_popup();
                    self.open_popup(&id, Some(url.into()), true);
                }
            }
        }
    }

    /// The extension has the page now, if it may, and is told.
    fn act(&mut self) {
        let Some(p) = &self.plugins.press else { return };
        if let Some(b) = self.plugins.bubble.as_mut().filter(|b| b.path.is_some()) {
            b.granted = true;
            self.drop_press();
            return self.open_bubble();
        }
        let over = Value::from(p.over.as_str());
        let js = match &p.command {
            Some(c) if c == SIDE => format!("ember.panel({over})"),
            Some(c) => format!("ember.key({},{over})", Value::from(c.as_str())),
            None => format!("ember.click({over})"),
        };
        self.ask_worker(Stage::Last, js);
    }

    // The pop-up

    fn open_popup(&mut self, id: &str, path: Option<String>, granted: bool) {
        if self.closing.is_some() || self.ending.is_some() || self.quitting || self.leaving {
            return;
        }
        let at = self.plugins.places.get(id).copied().unwrap_or_else(|| VIEW.with_borrow(|v| v.as_ref().map(View::menu_anchor)).unwrap_or_default());
        self.plugins.counter += 1;
        let n = self.plugins.counter;
        let Ok(hwnd) = bubble_window(self.hwnd, n) else { return };
        self.plugins.bubble = Some(Bubble { n, id: id.into(), path, over: self.tabs[self.active].url.clone(), hwnd, at, live: None, dressed: false, granted, went: false, size: None, since: Instant::now(), stay: STAY, born: 0 });
        self.tick_soon();
        if self.env.is_some() {
            self.start_bubble();
        } else if !std::mem::replace(&mut self.env_pending, true) {
            self.start_engine();
        }
    }

    /// The engine runs.
    pub(super) fn start_bubble(&mut self) {
        if let (Some(env), Some(b)) = (&self.env, self.plugins.bubble.as_ref().filter(|b| b.live.is_none())) {
            let n = b.n;
            if let Err(e) = web::controller(env, b.hwnd, false, move |r| post(Ev::Plugins(News::Controller(n, r)))) {
                post(Ev::Plugins(News::Controller(n, Err(e))));
            }
        }
    }

    fn bubble_ready(&mut self, n: u32, r: Result<ICoreWebView2Controller>) {
        let (alone, born) = (self.extension_view().is_none(), self.birth());
        let Some(b) = self.plugins.bubble.as_mut().filter(|b| b.n == n) else {
            if let Ok(c) = r { // closed meanwhile
                unsafe { let _ = c.Close(); }
            }
            return;
        };
        match r.and_then(|c| webext::dress(c, n, &b.id, &b.over, self.guard.clone())) {
            Ok(live) => {
                unsafe { let _ = live.controller.SetBounds(RECT { left: 0, top: 0, right: 25, bottom: 25 }); }
                tools::prefers_dark(&live.view, self.state.dark_pages);
                (b.live, b.born) = (Some(live), born);
                if alone {
                    self.sync_extensions(); // the engine has only just started
                }
            }
            Err(_) => { self.close_popup(); }
        }
    }

    /// Opens its page once everything is there for it.
    fn open_bubble(&mut self) {
        let busy = self.plugins.busy.is_some();
        let Some(b) = self.plugins.bubble.as_mut().filter(|b| b.dressed && b.granted && !b.went && !busy) else { return };
        (b.went, b.since) = (true, Instant::now());
        match (&b.path, &b.live) {
            (Some(p), Some(l)) => l.navigate(&page_of(&b.id, p)),
            _ => self.act(),
        }
    }

    /// Gives it the size of what is in it, in units of 1/96 inch, and shows it.
    fn place_bubble(&mut self, width: i32, height: i32) {
        let Some(b) = self.plugins.bubble.as_mut().filter(|b| b.went) else { return };
        let first = b.size.replace((width, height)).is_none();
        unsafe {
            let mut p = POINT { x: b.at.0, y: b.at.1 };
            let _ = ClientToScreen(self.hwnd, &mut p);
            let dpi = GetDpiForWindow(self.hwnd).max(96) as i32;
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut m);
            let r = within((p.x, p.y), ((width * dpi + 95) / 96, (height * dpi + 95) / 96), m.rcWork);
            let _ = SetWindowPos(b.hwnd, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, if first { SWP_SHOWWINDOW } else { SWP_NOACTIVATE });
            if let Some(l) = &b.live {
                let _ = l.controller.SetBounds(RECT { left: 0, top: 0, right: r.right - r.left, bottom: r.bottom - r.top });
                if first {
                    // Made while its window was hidden, so the engine takes it for hidden.
                    let _ = l.controller.SetIsVisible(false);
                    let _ = l.controller.SetIsVisible(true);
                    let _ = l.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
            }
        }
    }

    /// False if the focus isn't for the pop-up.
    pub(super) fn focus_bubble(&self) -> bool {
        let b = self.plugins.bubble.as_ref().filter(|b| unsafe { GetActiveWindow() } == b.hwnd);
        if let Some(l) = b.and_then(|b| b.live.as_ref()) {
            unsafe { let _ = l.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC); }
        }
        b.is_some()
    }

    // The address field

    /// An address of an extension that is there, as it may be typed.
    pub(super) fn extension_address(&self, text: &str) -> Option<String> {
        let text = text.trim();
        address::extension(text).filter(|id| self.plugins.ready.contains_key(*id)).map(|_| text.into())
    }

    /// What the address field shows for the tab in front: for pages of extensions, whose they are.
    pub(super) fn shown_address(&self) -> String {
        let t = &self.tabs[self.active];
        if t.is_new() {
            return String::new();
        }
        let url = &t.url;
        address::extension(url).and_then(|id| self.extension(id)).map_or_else(|| address::without_login(url), |e| format!("Extension: {}", e.name))
    }
}

fn page_of(id: &str, path: &str) -> String {
    if address::extension(path) == Some(id) {
        return path.into();
    }
    let mut path = path.trim_start_matches('/');
    while let Some(p) = path.strip_prefix("./") {
        path = p.trim_start_matches('/');
    }
    // As the engine writes it, so that the two can be compared.
    let mut url = format!("chrome-extension://{id}/");
    for b in path.bytes() {
        if b.is_ascii_graphic() && !b"\"<>`{}".contains(&b) { url.push(b.into()) } else { url += &format!("%{b:02X}") }
    }
    url
}

/// The file in the folder of the extension `id` that has this address.
fn own_file(url: &str, id: &str) -> Option<String> {
    let path = url.strip_prefix("chrome-extension://")?.strip_prefix(id)?.strip_prefix('/')?;
    let path = path.split(['?', '#']).next()?;
    let mut parts = path.split('%');
    let mut bytes = parts.next()?.as_bytes().to_vec();
    for p in parts {
        bytes.push(u8::from_str_radix(p.get(..2).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))?, 16).ok()?);
        bytes.extend(&p.as_bytes()[2..]);
    }
    String::from_utf8(bytes).ok().filter(|p| crate::crx::is_safe(p) && !webext::is_reserved(p))
}

/// A window of this size with its upper right corner here, moved as far as needed to be on the screen.
fn within((x, y): (i32, i32), (w, h): (i32, i32), screen: RECT) -> RECT {
    let (w, h) = (w.min(screen.right - screen.left), h.min(screen.bottom - screen.top));
    let left = (x - w).clamp(screen.left, screen.right - w);
    let top = y.clamp(screen.top, screen.bottom - h);
    RECT { left, top, right: left + w, bottom: top + h }
}

fn bubble_window(owner: HWND, n: u32) -> Result<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW { style: CS_DROPSHADOW, lpfnWndProc: Some(bubble_proc), hInstance: instance, lpszClassName: w!("DrakonyxExtension"), hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() };
        RegisterClassW(&class); // fails if it is there already
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, w!("DrakonyxExtension"), PCWSTR::null(), WS_POPUP | WS_CLIPCHILDREN, 0, 0, 25, 25, Some(owner), None, Some(instance), None)?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, n as isize);
        Ok(hwnd)
    }
}

unsafe extern "system" fn bubble_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let n = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32;
    match msg {
        WM_ACTIVATE if wp.0 & 0xffff == 0 => post(Ev::Plugins(News::Left(n))),
        WM_SETFOCUS => post(Ev::FocusPage),
        WM_CLOSE => post(Ev::Plugins(News::Close(n))),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pop_ups_stay_on_the_screen() {
        let screen = RECT { left: 0, top: 0, right: 1000, bottom: 700 };
        assert_eq!(within((900, 80), (300, 200), screen), RECT { left: 600, top: 80, right: 900, bottom: 280 });
        assert_eq!(within((100, 80), (300, 200), screen), RECT { left: 0, top: 80, right: 300, bottom: 280 });
        assert_eq!(within((900, 600), (300, 200), screen), RECT { left: 600, top: 500, right: 900, bottom: 700 });
        assert_eq!(within((900, 80), (300, 2000), screen), RECT { left: 600, top: 0, right: 900, bottom: 700 });
    }

    #[test]
    fn addresses_of_pages() {
        let id = "eimadpbcbfnmbkopoojfekhnkhdbieeh";
        assert_eq!(page_of(id, "/a/b.html"), format!("chrome-extension://{id}/a/b.html"));
        assert_eq!(page_of(id, &format!("chrome-extension://{id}/c.html")), format!("chrome-extension://{id}/c.html"));
        assert_eq!(page_of(id, "https://a.test/"), format!("chrome-extension://{id}/https://a.test/"));
        let file = |path: &str| own_file(&page_of(id, path), id);
        assert_eq!((file("/a/b.html?c=../d#e"), file(&format!("chrome-extension://{id}/c.html"))), (Some("a/b.html".into()), Some("c.html".into())));
        assert_eq!((page_of(id, "./New Tab.html?a=1"), file("././a/New Tab é.html")), (format!("chrome-extension://{id}/New%20Tab.html?a=1"), Some("a/New Tab é.html".into())));
        for no in ["%2e%2e/a.html", "a%5c..%5cb.html", "a%", "a%+1.html", "a%00.html", "ember%2Dbackground.html", "", "https://a.test/", "../a.html", "a/../../b.html", "..\\a.html", "C:/a.html", "ember-background.html", "chrome-extension://other/a.html"] {
            assert_eq!(file(no), None, "{no}");
        }
    }
}
