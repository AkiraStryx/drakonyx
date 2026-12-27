//! What the user sees of extensions: the button to add one, those in the toolbar, their menus and the settings.

use super::*;
use super::extras::{line, note, picture, set_picture, sub, Items};
use crate::extensions::{self, Extension, Offer, Store};
use ui::{AddonsView, Offering};
use windows::core::PWSTR;

const DAY: u64 = 24 * 3600;
pub(super) const PUZZLE: &str = "\u{EA86}";

/// What the other threads have done.
pub(super) enum News { Fetched(u32, std::result::Result<Extension, String>), Updates(Vec<Extension>) }

/// An extension being fetched for a tab. Without that tab it is no longer wanted.
struct Adding { number: u32, tab: u32, offer: Offer }

pub(super) struct Addons {
    /// What the button in the address field is about.
    offered: Option<Offer>,
    adding: Vec<Adding>,
    number: u32,
    /// How many threads are at work. Until they are done, their files don't belong to anything yet.
    busy: u32,
    looking: bool,
    /// Some folders may not be needed any more.
    untidy: bool,
    /// When to look next whether a day has passed.
    look_at: Instant,
    pictures: RefCell<HashMap<String, Option<Rc<Icon>>>>,
    news: (mpsc::Sender<News>, mpsc::Receiver<News>),
}

impl Default for Addons {
    fn default() -> Self {
        Addons { offered: None, adding: vec![], number: 0, busy: 0, looking: false, untidy: true, look_at: Instant::now() + Duration::from_secs(60), pictures: Default::default(), news: mpsc::channel() }
    }
}

fn shop(s: Store) -> &'static str {
    match s { Store::Chrome => "the Chrome Web Store", Store::Opera => "Opera add-ons" }
}

/// Whoever made the extension chose this text, so it stays on one line and in order.
fn plain(s: &str, most: usize) -> String {
    let odd = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{115f}' | '\u{1160}' | '\u{180e}' | '\u{2800}' | '\u{3164}' | '\u{ffa0}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}');
    s.replace(odd, " ").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(most).collect()
}

/// Whether a newer version waits for the user's answer.
fn asks(e: &Extension) -> bool {
    e.waiting.as_ref().is_some_and(|w| extensions::wants_more(e, w))
}

/// These say something else than what it may do from the start.
fn is_remark(may: &str) -> bool {
    may.starts_with("May ask later") || may.starts_with("Won't work")
}

/// What it may do, and below that the remarks.
fn list(may: &[&String]) -> String {
    let (remarks, may): (Vec<_>, Vec<_>) = may.iter().map(|m| plain(m, 1000)).partition(|m| is_remark(m));
    let may = may.iter().map(|m| format!("•  {m}")).collect::<Vec<_>>().join("\n");
    std::iter::once(may).filter(|m| !m.is_empty()).chain(remarks).collect::<Vec<_>>().join("\n\n")
}

/// Said in addition, if it may use all sites.
fn warning(may: &[&String]) -> &'static str {
    let all = may.iter().filter(|m| !is_remark(m)).map(|m| m.to_lowercase()).any(|m| ["all ", "every", "any "].iter().any(|w| m.contains(w)) && ["site", "page", "web"].iter().any(|w| m.contains(w)));
    if all { "\n\nThat means it can see everything you do on websites, including passwords and everything else you type. Only go ahead if you trust whoever made it." } else { "" }
}

const HELD: &str = "Off while the VPN is on";
const BROKEN: &str = "It doesn't work in Drakonyx: the web engine refused it";

/// Whether this is a PNG of a sensible size. Its maker could have put anything there, so little of it reaches Windows' decoders.
fn is_picture(data: &[u8]) -> bool {
    let size = |at: usize| data.get(at..at + 4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    data.starts_with(b"\x89PNG\r\n\x1a\n") && data.get(12..16) == Some(b"IHDR") && [size(16), size(20)].iter().all(|s| (1..=2048).contains(s))
}

/// The question before one is added.
fn question(e: &Extension) -> String {
    let all: Vec<_> = e.may.iter().collect();
    let what = Some(plain(&e.description, 200)).filter(|d| !d.is_empty()).map(|d| format!("Its maker says: “{d}”\n\n")).unwrap_or_default();
    let may = if all.iter().all(|m| is_remark(m)) { "It asks for nothing special.\n\n" } else { "What it may do:\n" };
    let signed = if e.store == Store::Opera { " Drakonyx checked that its maker signed it. Opera, unlike Chrome's store, doesn't sign its files as well." } else { "" };
    format!("{what}Version {} from {}.{signed}\n\n{}{}", e.version, shop(e.store), format!("{may}{}", list(&all)).trim_end(), warning(&all))
}

/// The settings of all extensions, for the rows of the page: (name, what is known about it, whether it is on).
pub(super) fn described(all: &[Extension]) -> impl Iterator<Item = (&str, String, bool)> {
    all.iter().map(|e| {
        let news = if asks(e) { "A newer version waits for your answer. " } else { "" };
        let may = if e.may.is_empty() { "It asks for nothing special".into() } else { e.may.iter().map(|m| plain(m, 400)).collect::<Vec<_>>().join(". ") };
        (e.name.as_str(), format!("{news}Version {} from {}. {may}", e.version, shop(e.store)), e.on)
    })
}

/// The newer version takes the place of the old one. What the user chose stays.
fn replace(e: &mut Extension) {
    if let Some(w) = e.waiting.take() {
        *e = Extension { on: e.on, pinned: e.pinned, store: e.store, slug: std::mem::take(&mut e.slug), waiting: None, ..*w };
    }
}

/// Notes newer versions. A later one takes the place of one that still waits. Returns those that nobody needs.
fn note_updates(all: &mut [Extension], found: Vec<Extension>) -> Vec<Extension> {
    let mut left = vec![];
    for mut new in found {
        (new.name, new.waiting) = (plain(&new.name, 60), None);
        match all.iter_mut().find(|e| e.id == new.id && e.version != new.version) {
            Some(e) => e.waiting = Some(Box::new(new)),
            None => left.push(new),
        }
    }
    left
}

impl App {
    /// Work for another thread. `Ev::Addons` tells when it is done.
    fn addons_work(&mut self, work: impl FnOnce() -> News + Send + 'static) {
        self.addons.busy += 1;
        let (tx, target) = (self.addons.news.0.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            let _ = tx.send(work());
            unsafe { let _ = PostMessageW(Some(HWND(target as _)), WM_ADDONS, WPARAM(0), LPARAM(0)); }
        });
    }

    /// Nothing is fetched while the VPN is on without a connection.
    fn may_fetch(&self) -> bool {
        !matches!(self.vpn_status(), Some(Status::Connecting | Status::Failing))
    }

    /// Those with a button of their own in the toolbar.
    fn pinned(&self) -> Vec<usize> {
        self.state.extensions.iter().enumerate().filter(|(_, e)| e.on && e.pinned).map(|(i, _)| i).collect()
    }

    fn addon_picture(&self, e: &Extension) -> Option<Rc<Icon>> {
        self.addons.pictures.borrow_mut().entry(e.folder.clone()).or_insert_with(|| {
            let path = Path::new(e.icon.as_ref()?.trim_start_matches('/'));
            // Only from its own folder.
            if !path.components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir)) {
                return None;
            }
            let file = extensions::folder(&self.dir, e).join(path);
            let small = std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() < 2_000_000);
            let data = if small { std::fs::read(file).ok()? } else { return None };
            Icon::from_png(&ui::small_png(Some(&data).filter(|d| is_picture(d))?)?)
        }).clone()
    }

    /// What the toolbar shows of extensions.
    pub(super) fn addons_view(&mut self) -> AddonsView {
        let tabs = &self.tabs;
        self.addons.adding.retain(|a| tabs.iter().any(|t| t.id == a.tab)); // closing the tab ends it
        let t = &self.tabs[self.active];
        self.addons.offered = if t.live().is_some() { extensions::offered(&t.url) } else { None };
        let all = &self.state.extensions;
        let shown = |i: usize| self.extension_button(&all[i].id).filter(|_| !self.held_for_vpn(&all[i]));
        let named = |i: usize| match shown(i) {
            _ if self.held_for_vpn(&all[i]) => format!("{} (off while the VPN is on)", all[i].name),
            // With its own name, so that none can pass for another.
            Some(b) if !b.title.is_empty() && b.title != all[i].name => format!("{}: {}", all[i].name, b.title),
            _ => all[i].name.clone(),
        };
        let badge = |i: usize| shown(i).map(|b| (b.text.clone(), 0xff00_0000 | (b.color[0] as u32) << 16 | (b.color[1] as u32) << 8 | b.color[2] as u32)).unwrap_or_default();
        AddonsView {
            badges: if t.private { vec![] } else { self.pinned().into_iter().map(badge).collect() },
            any: !all.is_empty(),
            news: all.iter().any(asks),
            private: t.private,
            pinned: if t.private { vec![] } else { self.pinned().into_iter().map(|i| (named(i), self.addon_picture(&all[i]))).collect() },
            offer: self.addons.offered.as_ref().map(|o| if self.addons.adding.iter().any(|a| a.offer == *o) { Offering::Adding }
                else if self.added(o).is_some() { Offering::Added } else { Offering::Add }),
        }
    }

    fn added(&self, o: &Offer) -> Option<usize> {
        self.state.extensions.iter().position(|e| e.store == o.store && e.slug == o.slug)
    }

    /// The button in the address field: adds the extension on this page, stops that, or removes it again.
    fn offer_clicked(&mut self) {
        let Some(offer) = self.addons.offered.clone() else { return };
        let t = &self.tabs[self.active];
        if let Some(i) = self.added(&offer) {
            return self.command(Cmd::RemoveAddon(i));
        }
        if self.addons.adding.iter().any(|a| a.offer == offer) {
            return self.addons.adding.retain(|a| a.offer != offer);
        }
        if t.private {
            return alert("Extensions aren't used in private tabs, so that they can't see what you do there.\n\nTo add this one, open its page in an ordinary tab.");
        }
        if !self.may_fetch() {
            return alert("The VPN isn't connected right now, so nothing can be fetched.\n\nWait until it is connected, or turn it off, and try again.");
        }
        self.addons.number += 1;
        let (number, dir, proxy) = (self.addons.number, self.dir.clone(), self.proxy().filter(|p| p.1).map(|p| p.0));
        self.addons.adding.push(Adding { number, tab: t.id, offer: offer.clone() });
        self.addons_work(move || News::Fetched(number, extensions::fetch(&dir, &offer, proxy)));
    }

    pub(super) fn addons_news(&mut self) {
        while let Ok(n) = self.addons.news.1.try_recv() {
            self.addons.busy -= 1;
            self.addons.untidy = true;
            match n {
                News::Fetched(number, result) => {
                    let Some(at) = self.addons.adding.iter().position(|a| a.number == number && self.index(a.tab).is_some()) else {
                        result.iter().for_each(|e| self.discard(e));
                        continue;
                    };
                    let offer = self.addons.adding.remove(at).offer;
                    match result {
                        Ok(e) => self.ask_to_add(e, offer),
                        Err(text) => alert(&format!("The extension could not be added.\n\n{text}")),
                    }
                }
                News::Updates(found) => {
                    self.addons.looking = false;
                    self.state.extensions_checked = history::now();
                    self.changed = true;
                    let left = note_updates(&mut self.state.extensions, found);
                    left.iter().for_each(|e| self.discard(e));
                    self.settle_updates();
                }
            }
        }
    }

    /// Deletes one that was fetched for nothing, unless the same version is installed already.
    fn discard(&self, e: &Extension) {
        if !self.state.extensions.iter().flat_map(|o| std::iter::once(o).chain(o.waiting.as_deref())).any(|o| o.folder == e.folder) {
            extensions::discard(&self.dir, e);
        }
    }

    fn ask_to_add(&mut self, mut e: Extension, offer: Offer) {
        e.name = plain(&e.name, 60);
        (e.store, e.slug, e.on, e.pinned, e.waiting) = (offer.store, offer.slug, true, true, None);
        if !dialog::agree(self.hwnd, "Add an extension", &format!("Add “{}” to Drakonyx?", e.name), &question(&e), "Add") {
            return self.discard(&e);
        }
        match self.state.extensions.iter_mut().find(|o| o.id == e.id) {
            Some(old) => *old = e.clone(),
            None => self.state.extensions.push(e.clone()),
        }
        if e.new_tab_page().is_some() && self.state.new_tab.as_ref() != Some(&e.id) {
            let text = "It has a page of its own to show whenever you open a new tab. That page needs more memory than Drakonyx's, which is drawn without the web engine.\n\nYou can change this later in the extension's menu, or in the settings under Appearance.";
            if dialog::either(self.hwnd, "New tab page", &format!("Use the new tab page of “{}”?", e.name), text, "Use it", "Keep Drakonyx's") {
                self.state.new_tab = Some(e.id);
            }
        }
        self.addons_changed();
    }

    fn addons_changed(&mut self) {
        self.addons.untidy = true;
        self.close_popup();
        self.settle_new_tabs();
        self.save();
        if self.env.is_some() {
            self.sync_extensions();
        }
    }

    /// Newer versions that want nothing more take over while nobody is looking: before the first page, or when the window
    /// is minimised. The others wait for an answer.
    pub(super) fn settle_updates(&mut self) {
        if !self.minimized && self.env.is_some() {
            return;
        }
        let mut any = false;
        // A page of its own that the user has typed into would be loaded anew.
        let typed: Vec<_> = self.tabs.iter().filter(|t| t.live().is_some() && t.shared.typed.get()).filter_map(|t| address::extension(&t.url)).map(String::from).collect();
        for e in self.state.extensions.iter_mut().filter(|e| e.waiting.is_some() && !asks(e) && !typed.contains(&e.id)) {
            replace(e);
            any = true;
        }
        if any {
            self.addons_changed();
        }
    }

    /// Now and then: looks for updates once a day, and deletes what is no longer needed.
    pub(super) fn look_after_addons(&mut self) {
        self.settle_updates();
        if self.addons.busy > 0 {
            return;
        }
        // The engine still needs the files of a version until it has the next one, and to delete what a removed one saved.
        let in_use = || self.plugins.is_busy() || webext::loaded(&self.dir).keys().any(|id| !self.state.extensions.iter().any(|e| e.id == *id));
        if self.addons.untidy && !in_use() {
            self.addons.untidy = false;
            let all = &self.state.extensions;
            self.addons.pictures.borrow_mut().retain(|folder, _| all.iter().any(|e| e.folder == *folder));
            extensions::tidy(&self.dir, all);
        }
        // A time in the future means that the clock was wrong once.
        let recent = history::now().checked_sub(self.state.extensions_checked).is_some_and(|t| t < DAY);
        if recent || self.addons.looking || self.state.extensions.is_empty() || Instant::now() < self.addons.look_at || !self.may_fetch() {
            return;
        }
        self.addons.looking = true;
        let (all, dir, proxy) = (self.state.extensions.clone(), self.dir.clone(), self.proxy().filter(|p| p.1).map(|p| p.0));
        self.addons_work(move || News::Updates(extensions::updates(&dir, &all, proxy)));
    }

    // Menus and commands

    /// What is still being fetched isn't wanted any more.
    pub(super) fn stop_adding(&mut self) {
        self.addons.adding.clear();
    }

    pub(super) fn addon_clicked(&mut self, h: Hit) {
        match h {
            Hit::Offer => self.offer_clicked(),
            Hit::Addon(n) => if let Some(&i) = self.pinned().get(n) {
                let e = &self.state.extensions[i];
                // One without a pop-up does its work by itself.
                if (e.popup.is_some() || e.clickable) && !self.held_for_vpn(e) { self.command(Cmd::UseAddon(i)) } else { self.menu_below(h) }
            },
            _ => self.menu_below(h),
        }
    }

    /// The menu of one extension, or of all.
    pub(super) fn addon_options(&mut self, h: Hit, at: POINT) {
        let one = match h {
            Hit::Addon(n) => self.pinned().get(n).copied(),
            Hit::Offer => match self.addons.offered.as_ref().and_then(|o| self.added(o)) { None => return, i => i },
            Hit::RowMenu(n) => match self.list_items.get(n) { Some(&Item::Do(Cmd::SwitchAddon(i))) => Some(i), _ => return },
            _ => None,
        };
        self.pop_up(at, TPM_LEFTALIGN, |app, menu, item| match one {
            Some(i) => {
                note(menu, &app.state.extensions[i].name.replace('&', "&&"));
                line(menu);
                app.fill_addon(i, menu, item);
            }
            None => app.fill_addons(menu, item),
        });
    }

    pub(super) fn fill_addons(&self, menu: HMENU, item: Items) {
        let all = &self.state.extensions;
        if self.tabs[self.active].private && !all.is_empty() {
            note(menu, "Extensions aren't used in private tabs");
            line(menu);
        }
        let mut news = false;
        for (i, e) in all.iter().enumerate().filter(|(_, e)| asks(e)) {
            item(menu, &format!("Update {}: it wants to do more…", e.name), Cmd::UpdateAddon(i), false);
            picture(menu, "\u{E7BA}");
            news = true;
        }
        if news {
            line(menu);
        }
        let size = 16 * VIEW.with_borrow(|v| v.as_ref().map_or(96, |v| v.dpi)) as i32 / 96;
        for (i, e) in all.iter().enumerate() {
            // Its picture is where the tick would be, so that is also said in words.
            sub(menu, &format!("{}{}", e.name, match (e.on, e.pinned) { (false, _) => " (off)", _ if self.held_for_vpn(e) => " (off while the VPN is on)", (_, true) => " (pinned)", _ => "" }), |m| self.fill_addon(i, m, item));
            match self.addon_picture(e).and_then(|p| p.menu_bitmap(size)) {
                Some(p) => set_picture(menu, p),
                None => picture(menu, PUZZLE),
            }
            if e.pinned {
                unsafe { CheckMenuItem(menu, (GetMenuItemCount(Some(menu)) - 1).max(0) as u32, (MF_BYPOSITION | MF_CHECKED).0); }
            }
        }
        if !all.is_empty() {
            line(menu);
        }
        item(menu, "Get more extensions (Chrome Web Store)", Cmd::ChromeStore, false);
        item(menu, "Opera add-ons", Cmd::OperaStore, false);
        if !all.is_empty() {
            item(menu, "Manage extensions", Cmd::AddonsPage, false);
        }
    }

    fn fill_addon(&self, i: usize, menu: HMENU, item: Items) {
        let e = &self.state.extensions[i];
        if asks(e) {
            item(menu, "Update: it wants to do more…", Cmd::UpdateAddon(i), false);
        }
        let held = e.on && self.held_for_vpn(e);
        if held {
            note(menu, HELD);
        } else if e.on && self.extension_broken(&e.id) {
            note(menu, BROKEN);
        }
        if e.on && !held && (e.popup.is_some() || e.clickable) && !self.tabs[self.active].private {
            item(menu, "Open", Cmd::UseAddon(i), false);
        }
        if e.on && !held && self.has_side(&e.id) && !self.tabs[self.active].private {
            item(menu, if self.side_of(&e.id).is_some() { "Close side panel" } else { "Open side panel" }, Cmd::AddonPanel(i), false);
        }
        item(menu, "On", Cmd::SwitchAddon(i), e.on);
        item(menu, "Pin to toolbar", Cmd::PinAddon(i), e.pinned);
        if e.new_tab_page().is_some() {
            let chosen = self.state.new_tab.as_ref() == Some(&e.id);
            item(menu, "Use its new tab page", Cmd::NewTabPage(Some(i).filter(|_| !chosen)), chosen);
        }
        if e.on && !held && e.options.is_some() {
            item(menu, "Its settings", Cmd::AddonSettings(i), false);
        }
        item(menu, "What it may do…", Cmd::AddonRights(i), false);
        line(menu);
        item(menu, "Remove…", Cmd::RemoveAddon(i), false);
    }

    pub(super) fn addon_command(&mut self, c: Cmd) {
        let (Cmd::UseAddon(i) | Cmd::AddonPanel(i) | Cmd::SwitchAddon(i) | Cmd::PinAddon(i) | Cmd::AddonSettings(i) | Cmd::AddonRights(i) | Cmd::RemoveAddon(i) | Cmd::UpdateAddon(i)) = c else {
            return match c {
                Cmd::ChromeStore => self.open_store("https://chromewebstore.google.com/"),
                Cmd::NewTabPage(i) => {
                    self.state.new_tab = i.and_then(|i| self.state.extensions.get(i)).filter(|e| e.new_tab_page().is_some()).map(|e| e.id.clone());
                    self.settle_new_tabs();
                    self.save();
                }
                Cmd::OperaStore => self.open_store("https://addons.opera.com/extensions/"),
                Cmd::Addons if !self.state.extensions.is_empty() => self.menu_below(Hit::Addons),
                _ => self.open_section(settings::EXTENSIONS),
            };
        };
        let pinned = self.pinned();
        let Some(e) = self.state.extensions.get_mut(i) else { return };
        let id = e.id.clone();
        match c {
            Cmd::UseAddon(_) => {
                let own = pinned.iter().position(|&p| p == i).map(Hit::Addon);
                let (x, y) = VIEW.with_borrow(|v| v.as_ref().map(|v| v.corner(own.filter(|h| { let r = v.hit_rect(*h); r.right > r.left }).unwrap_or(Hit::Addons)))).unwrap_or_default();
                self.use_extension(&id, x, y);
            }
            Cmd::AddonPanel(_) => self.use_side(&id),
            Cmd::SwitchAddon(_) => {
                e.on = !e.on;
                self.addons_changed();
            }
            Cmd::PinAddon(_) => {
                e.pinned = !e.pinned;
                self.changed = true;
            }
            Cmd::AddonSettings(_) => self.extension_options(&id),
            Cmd::AddonRights(_) => alert(&format!("{}\n\n{}", e.name, question(e))),
            Cmd::RemoveAddon(_) => {
                if dialog::agree(self.hwnd, "Remove an extension", &format!("Remove “{}” from Drakonyx?", e.name), "What it has saved, such as its settings, is deleted too.", "Remove") {
                    self.state.extensions.remove(i);
                    self.state.new_tab.take_if(|n| *n == id);
                    // Added again, it starts with what it asks for then.
                    let mut granted = webext::granted(&self.dir);
                    if granted.remove(&id).is_some() {
                        webext::keep_granted(&self.dir, &granted);
                    }
                    self.addons_changed();
                }
            }
            _ => {
                let Some(w) = &e.waiting else { return };
                let mut new: Vec<_> = w.may.iter().filter(|m| !e.may.contains(m)).collect();
                if new.is_empty() {
                    new = w.may.iter().collect();
                }
                let text = format!("The version you have is {}. The newer one also wants this:\n{}{}\n\nIf you cancel, the version you have stays.", e.version, list(&new), warning(&new));
                if dialog::agree(self.hwnd, "Update an extension", &format!("Update “{}” to version {}?", e.name, w.version), &text, "Update") {
                    replace(e);
                    self.addons_changed();
                }
            }
        }
    }

    fn open_store(&mut self, url: &str) {
        let at = self.add_tab(url.into(), String::new(), false);
        self.activate(at);
    }

    /// Gives the rows of the settings their pictures, and says which are off because of the VPN.
    pub(super) fn picture_rows(&self, rows: &mut [(String, Row, Item)]) {
        for (_, row, item) in rows {
            if let Item::Do(Cmd::SwitchAddon(i)) = item {
                let Some(e) = self.state.extensions.get(*i) else { continue };
                row.icon = self.addon_picture(e);
                if e.on && self.held_for_vpn(e) {
                    row.detail = format!("{HELD}. {}", row.detail);
                } else if e.on && self.extension_broken(&e.id) {
                    row.detail = format!("{BROKEN}. {}", row.detail);
                }
            }
        }
    }
}

/// Shows the name of a button that is only a picture, once the mouse rests on it.
pub(super) fn tip(hwnd: HWND, h: Hit) {
    thread_local!(static TIP: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) });
    let found = VIEW.with_borrow(|v| v.as_ref().and_then(|v| v.tip(h)));
    unsafe {
        let mut tip = TIP.get();
        if tip.is_invalid() {
            if found.is_none() {
                return;
            }
            let style = WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX);
            let Ok(new) = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TRANSPARENT, TOOLTIPS_CLASSW, PCWSTR::null(), style, 0, 0, 0, 0, Some(hwnd), None, None, None) else { return };
            let _ = SetWindowTheme(new, w!("DarkMode_Explorer"), PCWSTR::null());
            TIP.set(new);
            tip = new;
        }
        let send = |msg: u32, t: &TTTOOLINFOW| { SendMessageW(tip, msg, None, Some(LPARAM(t as *const _ as isize))); };
        let mut t = TTTOOLINFOW { cbSize: size_of::<TTTOOLINFOW>() as u32, uFlags: TTF_SUBCLASS, hwnd, uId: 1, ..Default::default() };
        send(TTM_DELTOOLW, &t);
        let Some((text, at)) = found else { return };
        let mut text: Vec<u16> = text.encode_utf16().chain([0]).collect();
        (t.rect, t.lpszText) = (at, PWSTR(text.as_mut_ptr()));
        send(TTM_ADDTOOLW, &t);
        // The mouse may already rest, so nothing else would tell the tip that it is there.
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = ScreenToClient(hwnd, &mut p);
        let moved = MSG { hwnd, message: WM_MOUSEMOVE, lParam: LPARAM((p.y << 16 | p.x & 0xffff) as isize), ..Default::default() };
        SendMessageW(tip, TTM_RELAYEVENT, None, Some(LPARAM(&moved as *const _ as isize)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(version: &str, may: &[&str]) -> Extension {
        Extension { id: "a".repeat(32), slug: "s".into(), name: "One".into(), version: version.into(), folder: format!("one_{version}"), on: true, may: may.iter().map(|m| m.to_string()).collect(), asks: may.iter().map(|m| m.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn updates_that_want_more_wait() {
        let mut all = [Extension { pinned: true, on: false, ..one("1", &["Read a.com"]) }];
        let left = note_updates(&mut all, vec![one("1", &["Everything"]), Extension { id: "b".repeat(32), ..one("2", &[]) }]);
        assert_eq!(left.len(), 2);
        assert!(all[0].waiting.is_none()); // the same version, and another extension
        note_updates(&mut all, vec![Extension { slug: "other".into(), ..one("2", &["Read a.com", "Read b.com"]) }]);
        assert!(asks(&all[0]));
        note_updates(&mut all, vec![one("3", &["Read a.com"])]); // the next one no longer does
        assert!(all[0].waiting.is_some() && !asks(&all[0]));
        replace(&mut all[0]);
        assert_eq!(all[0], Extension { pinned: true, on: false, ..one("3", &["Read a.com"]) });
        replace(&mut all[0]);
        assert_eq!(all[0].version, "3");
    }

    #[test]
    fn only_sensible_pictures() {
        let png = |w: u32, h: u32| [b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".as_slice(), &w.to_be_bytes(), &h.to_be_bytes()].concat();
        assert!(is_picture(&png(128, 128)) && !is_picture(&png(0, 5)) && !is_picture(&png(60000, 60000)));
        assert!(!is_picture(&png(16, 16)[..20]) && !is_picture(b"") && !is_picture(b"BM") && !is_picture(b"<svg/>"));
    }

    #[test]
    fn says_what_it_may_do() {
        assert!(question(&one("1", &["See and change all websites"])).contains("passwords"));
        assert!(question(&one("1", &["Read and change your data on every site"])).contains("passwords"));
        assert!(!question(&one("1", &["See and change a.com", "Show notifications"])).contains("passwords"));
        assert!(question(&one("1", &[])).contains("nothing special"));
        let later = question(&one("1", &["May ask later to: read and change everything on all websites", "Won't work in Drakonyx: a reading list"]));
        assert!(later.contains("nothing special") && later.ends_with("websites\n\nWon't work in Drakonyx: a reading list"), "{later}");
        // The words that the store's side uses.
        assert!(question(&one("1", &["Read and change everything on all websites"])).contains("passwords"));
        assert!(question(&one("1", &["Take full control of every page, and of files"])).contains("passwords"));
        assert!(question(&Extension { store: Store::Opera, ..one("1", &[]) }).contains("Opera, unlike") && !question(&one("1", &[])).contains("signed"));
        assert_eq!(plain("A\n\n\u{202e}B\t C", 60), "A B C");
        assert_eq!(plain(&"x".repeat(99), 60).len(), 60);
    }
}
