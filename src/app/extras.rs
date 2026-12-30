//! Groups, workspaces, split view, the sidebar, page tools, limits and saved passwords.

use super::*;
use std::time::SystemTime;
use windows::Win32::{Foundation::HANDLE, System::{DataExchange::*, Memory::*}, UI::Controls::Dialogs::*};

/// Sites offered for the sidebar.
const SIDE_APPS: &[(&str, &str)] = &[
    ("Discord", "https://discord.com/app"), ("WhatsApp", "https://web.whatsapp.com/"), ("Telegram", "https://web.telegram.org/"), ("Messenger", "https://www.messenger.com/"),
    ("Twitch", "https://www.twitch.tv/"), ("YouTube", "https://www.youtube.com/"), ("TikTok", "https://www.tiktok.com/"), ("Instagram", "https://www.instagram.com/"), ("X", "https://x.com/"), ("Reddit", "https://www.reddit.com/"),
    ("YouTube Music", "https://music.youtube.com/"), ("Spotify", "https://open.spotify.com/"), ("Apple Music", "https://music.apple.com/"), ("SoundCloud", "https://soundcloud.com/"),
    ("Claude", "https://claude.ai/"), ("ChatGPT", "https://chatgpt.com/"), ("Gemini", "https://gemini.google.com/"),
];
const VOLUME: u32 = 40;
/// How long a copied password stays on the clipboard.
const ON_CLIPBOARD: Duration = Duration::from_secs(60);

pub(super) type Items<'a> = &'a mut dyn FnMut(HMENU, &str, Cmd, bool);

pub fn changed_at(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).and_then(|m| m.modified()).ok()
}

pub(super) fn line(menu: HMENU) {
    unsafe { let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()); }
}
pub(super) fn note(menu: HMENU, text: &str) {
    unsafe { let _ = AppendMenuW(menu, MF_GRAYED, 0, &HSTRING::from(text)); }
}
/// A submenu. Names from the user may hold characters that mean something in menus.
pub(super) fn sub(menu: HMENU, text: &str, fill: impl FnOnce(HMENU)) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        fill(m);
        let _ = AppendMenuW(menu, MF_POPUP, m.0 as usize, &HSTRING::from(text.replace('&', "&&").replace('\t', " ")));
    }
}

/// Puts the members of each group next to each other, where its first one is.
fn arranged(groups: &[Option<u32>]) -> Vec<usize> {
    let mut order: Vec<usize> = vec![];
    for (i, g) in groups.iter().enumerate() {
        let last = g.and_then(|g| order.iter().rposition(|&o| groups[o] == Some(g)));
        order.insert(last.map_or(order.len(), |l| l + 1), i);
    }
    order
}

/// What decides where a tab is in the strip. `here`: it is in the strip of this workspace.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Spot { id: u32, group: Option<u32>, pinned: bool, here: bool }

/// All tabs after a drag, or `None` if it changes nothing or what it is about has gone. `fresh` is the number for a new group.
/// Only tabs of this workspace change places, and only with each other.
fn moved(all: &[Spot], held: Held, to: Landing, fresh: u32) -> Option<Vec<Spot>> {
    let old: Vec<Spot> = all.iter().filter(|s| s.here).copied().collect();
    let is_held = |s: &Spot| match held { Held::Tab(id) => s.id == id, Held::Group(g) => s.group == Some(g) };
    let (mut taken, mut rest): (Vec<Spot>, Vec<Spot>) = old.iter().copied().partition(is_held);
    if taken.is_empty() {
        return None;
    }
    let (at, group, pinned) = match to {
        Landing::Onto(id) => {
            // Pinned tabs have no groups, and a group doesn't go into another one.
            let t = rest.iter().position(|s| s.id == id && !s.pinned).filter(|_| matches!(held, Held::Tab(_)))?;
            let group = *rest[t].group.get_or_insert(fresh);
            (t + 1, Some(group), false)
        }
        Landing::Slot { before, group, pinned } => {
            let from = match before { Some(b) => old.iter().position(|s| s.id == b)?, None => old.len() };
            // Before itself is before what follows it.
            let mut at = old[..from].iter().filter(|s| !is_held(s)).count();
            let pinned = pinned && matches!(held, Held::Tab(_));
            let group = group.filter(|_| !pinned && matches!(held, Held::Tab(_)));
            if group.is_some() && !old.iter().any(|s| s.group == group) {
                return None;
            }
            let pins = rest.iter().filter(|s| s.pinned).count();
            at = if pinned { at.min(pins) } else { at.max(pins) };
            let first = rest.iter().position(|s| group.is_some() && s.group == group);
            if let Some(first) = first {
                at = at.clamp(first, first + rest.iter().filter(|s| s.group == group).count());
            } else {
                // Not into the middle of another group, but after it.
                while at > 0 && rest.get(at).is_some_and(|s| s.group.is_some() && s.group == rest[at - 1].group) {
                    at += 1;
                }
            }
            (at, group, pinned)
        }
    };
    if let Held::Tab(_) = held {
        taken.iter_mut().for_each(|s| (s.group, s.pinned) = (group, pinned));
    }
    rest.splice(at..at, taken);
    if rest == old {
        return None;
    }
    let mut next = rest.into_iter();
    Some(all.iter().map(|s| if s.here { next.next().unwrap_or(*s) } else { *s }).collect())
}

/// One step to the right or left for a tab of this strip: past its neighbour, or into or out of a group.
/// It goes past a folded group (`folded`), and a tab that is alone in its group takes the group along.
fn stepped(strip: &[Spot], id: u32, right: bool, folded: &[u32]) -> Option<(Held, Landing)> {
    let i = strip.iter().position(|s| s.id == id)?;
    let t = strip[i];
    let next = if right { i + 1 } else { i.wrapping_sub(1) };
    let n = strip.get(next).filter(|n| n.pinned == t.pinned);
    let size = |g: Option<u32>| strip.iter().filter(|s| s.group == g).count();
    let slot = |before: usize, group| Landing::Slot { before: strip.get(before).map(|s| s.id), group, pinned: t.pinned };
    let past = |by: usize| if right { i + 1 + by } else { i - by };
    let own = t.group.filter(|_| size(t.group) > 1);
    if own.is_some() && t.group.is_some_and(|g| folded.contains(&g)) {
        // Its place among the hidden ones can't be seen, so it leaves at once.
        let end = if right { strip.iter().rposition(|s| s.group == own)? + 1 } else { strip.iter().position(|s| s.group == own)? };
        return Some((Held::Tab(id), slot(end, None)));
    }
    if own.is_some() {
        let inside = n.is_some_and(|n| n.group == own);
        return Some((Held::Tab(id), if inside { slot(past(1), own) } else { slot(i + 1, None) }));
    }
    let n = n?;
    let whole = t.group.is_some() || n.group.is_some_and(|g| folded.contains(&g));
    let to = match n.group {
        Some(_) if whole => slot(past(size(n.group)), None),
        Some(g) => slot(i + 1, Some(g)),
        None => slot(past(1), None),
    };
    Some((t.group.map_or(Held::Tab(id), Held::Group), to))
}

/// The first colour that no group has, or the one that the fewest have.
fn free_color(used: &[u32]) -> u32 {
    ui::GROUP_COLORS.iter().map(|c| c.1).min_by_key(|c| used.iter().filter(|u| *u == c).count()).unwrap_or_default()
}

impl App {
    /// The tabs of this workspace, in the order of the strip.
    pub(super) fn strip(&self) -> Vec<usize> {
        (0..self.tabs.len()).filter(|&i| self.tabs[i].side.is_none() && !self.tabs[i].unseen && self.tabs[i].workspace == self.state.workspace).collect()
    }
    /// The tab behind an entry of the strip as it was drawn.
    pub(super) fn from_strip(&self, i: usize) -> Option<usize> {
        self.index(*self.strip_shown.get(i)?)
    }
    /// The tab shown next to the active one.
    pub(super) fn partner(&self) -> Option<u32> {
        let (a, b) = self.split?;
        let active = self.tabs.get(self.active)?.id;
        if active == a { Some(b) } else if active == b { Some(a) } else { None }
    }

    pub(super) fn sound(&self, s: Sound) {
        if self.state.sounds {
            sounds::play(s, VOLUME);
        }
    }

    /// Copies everything that decides where things go into the view.
    pub(super) fn shape(&mut self) {
        let strip = self.strip();
        self.strip_shown = strip.iter().map(|&i| self.tabs[i].id).collect();
        self.groups_shown = self.state.groups.iter().map(|g| g.id).collect();
        let t = &self.tabs[self.active];
        let private = t.private;
        let partner = self.partner().and_then(|p| self.index(p));
        // Asked before the view is borrowed, in case the engine lets a message through meanwhile.
        let playing: Vec<bool> = self.tabs.iter().map(|t| t.live().is_some_and(Live::playing_audio)).collect();
        let addons = self.addons_view();
        let t = &self.tabs[self.active];
        let open = self.side_open.and_then(|s| self.index(s));
        VIEW.with_borrow_mut(|v| {
            let Some(v) = v else { return };
            v.tabs = strip.iter().map(|&i| {
                let t = &self.tabs[i];
                TabView {
                    id: t.id,
                    title: title(t),
                    icon: t.icon.clone(),
                    private: t.private,
                    loading: t.loading,
                    asleep: t.asleep || matches!(t.content, Content::Empty) && !t.url.is_empty() && !address::is_own_page(&t.url),
                    muted: t.muted,
                    playing: playing[i],
                    pinned: t.pinned,
                    group: t.group.and_then(|g| self.state.groups.iter().position(|o| o.id == g)),
                }
            }).collect();
            v.active = strip.iter().position(|&i| i == self.active).unwrap_or(0);
            v.partner = partner.and_then(|p| strip.iter().position(|&i| i == p));
            v.split = self.split.filter(|_| partner.is_some()).map(|(left, _)| left == t.id);
            v.partner_blank = partner.map(|p| &self.tabs[p]).filter(|p| p.live().is_none()).map(|p| if p.loading { (String::new(), String::new()) }
                else { (if p.crashed { page::STOPPED.into() } else { title(p) }, "Click here to use this side".into()) });
            v.groups = self.state.groups.iter().map(|g| GroupView { id: g.id, name: g.name.clone(), color: g.color, collapsed: g.collapsed }).collect();
            v.vertical = self.state.vertical_tabs;
            v.addons = addons;
            v.workspace = (self.state.workspaces.len() > 1).then(|| self.state.workspaces[self.state.workspace].clone());
            v.side_on = self.state.sidebar;
            v.side_open = open.map(|o| self.side_name(&self.tabs[o]));
            v.side_blank = open.map(|o| &self.tabs[o]).filter(|o| o.live().is_none())
                .map(|o| if o.crashed { page::STOPPED } else { "Loading…" }.into());
            v.side = if self.state.sidebar { &self.state.side_apps[..] } else { &[] }.iter().map(|a| {
                let at = self.tabs.iter().position(|t| t.side.as_ref() == Some(&a.url));
                let page = at.map(|i| &self.tabs[i]);
                SideView {
                    name: a.name.clone(),
                    glyph: "",
                    color: ui::GROUP_COLORS[a.name.bytes().map(usize::from).sum::<usize>() % ui::GROUP_COLORS.len()].1,
                    icon: self.icons.get(&a.url),
                    open: page.is_some_and(|p| Some(p.id) == self.side_open),
                    live: page.is_some_and(|p| p.live().is_some()),
                    playing: at.is_some_and(|i| playing[i]),
                }
            }).collect();
            v.dials = if self.state.speed_dial && !private {
                self.state.dials.iter().map(|d| DialView { title: d.title.clone(), icon: self.icons.get(&d.url) }).collect()
            } else { vec![] };
            v.dial_add = self.state.speed_dial && !private;
            v.key = t.live().is_some() && !self.vault.for_page(&t.url).is_empty();
        });
    }

    fn side_name(&self, t: &Tab) -> String {
        // Its own name, whatever its page calls itself.
        if let Some(e) = t.shared.panel.borrow().as_ref().and_then(|id| self.state.extensions.iter().find(|e| e.id == *id)) {
            return e.name.clone();
        }
        self.state.side_apps.iter().find(|a| Some(&a.url) == t.side.as_ref()).map_or_else(|| title(t), |a| a.name.clone())
    }

    /// Everything whose site icon is kept.
    pub(super) fn kept_icons(&self) -> Vec<Bookmark> {
        let extra = self.state.dials.iter().map(|d| &d.url).chain(self.state.side_apps.iter().map(|a| &a.url));
        self.state.bookmarks.iter().cloned().chain(extra.map(|u| Bookmark { title: String::new(), url: u.clone(), folder: vec![] })).collect()
    }

    pub(super) fn set_group(&mut self, id: u32, group: Option<u32>) {
        self.with(id, |t| {
            t.group = group;
            t.pinned &= group.is_none(); // the pinned tabs are a group of their own
        });
        self.arrange();
    }

    fn pin(&mut self, id: u32, on: bool) {
        self.with(id, |t| {
            t.pinned = on;
            t.group = t.group.filter(|_| !on);
        });
        self.arrange();
        self.layout();
    }

    /// Moves a dragged tab or group to where it was let go.
    pub(super) fn land(&mut self, held: Held, to: Landing) {
        let fresh = self.next_group();
        let Some(all) = moved(&self.spots(), held, to, fresh) else { return };
        if all.iter().any(|s| s.group == Some(fresh)) {
            self.new_group(String::new());
        }
        let active = self.tabs[self.active].id;
        self.tabs.sort_by_cached_key(|t| all.iter().position(|s| s.id == t.id));
        self.active = self.index(active).unwrap_or(0);
        for (t, s) in self.tabs.iter_mut().zip(all) {
            (t.group, t.pinned) = (s.group, s.pinned);
        }
        self.arrange();
        self.layout();
    }

    fn in_group(&self, g: u32) -> Vec<u32> {
        self.tabs.iter().filter(|t| t.group == Some(g)).map(|t| t.id).collect()
    }

    fn spots(&self) -> Vec<Spot> {
        self.tabs.iter().map(|t| Spot { id: t.id, group: t.group, pinned: t.pinned, here: t.side.is_none() && !t.unseen && t.workspace == self.state.workspace }).collect()
    }

    /// Closed tabs remember their group, so a number isn't used again while they might come back.
    fn next_group(&self) -> u32 {
        self.state.groups.iter().map(|g| g.id).chain(self.closed.iter().filter_map(|p| p.group)).max().unwrap_or(0) + 1
    }

    /// Without tabs so far.
    fn new_group(&mut self, name: String) -> u32 {
        let id = self.next_group();
        let used: Vec<u32> = self.state.groups.iter().filter(|g| self.tabs.iter().any(|t| t.group == Some(g.id))).map(|g| g.color).collect();
        self.state.groups.push(Group { id, name, color: free_color(&used), collapsed: false });
        id
    }

    fn arrange(&mut self) {
        let active = self.tabs[self.active].id;
        let order = arranged(&self.tabs.iter().map(|t| t.group).collect::<Vec<_>>());
        let (mut order, rest): (Vec<usize>, _) = order.into_iter().partition(|&i| self.tabs[i].pinned);
        order.extend::<Vec<usize>>(rest);
        let mut old: Vec<Option<Tab>> = self.tabs.drain(..).map(Some).collect();
        self.tabs = order.into_iter().filter_map(|i| old[i].take()).collect();
        self.active = self.index(active).unwrap_or(0);
        // Closed tabs may come back to a group, but a group without any tabs is over.
        self.state.groups.retain(|g| self.tabs.iter().any(|t| t.group == Some(g.id)));
        self.changed = true;
    }

    pub(super) fn reopen(&mut self, i: usize) {
        if i >= self.closed.len() {
            return;
        }
        let p = self.closed.remove(i);
        let at = self.add_tab(p.url, p.title, false);
        let id = self.tabs[at].id;
        self.tabs[at].workspace = p.workspace.min(self.state.workspaces.len() - 1);
        self.set_group(id, p.group.filter(|g| self.state.groups.iter().any(|o| o.id == *g)));
        if p.pinned {
            self.pin(id, true);
        }
        if let Some(at) = self.index(id) {
            self.activate(at);
        }
    }

    /// The user clicked into a page. In a split view, that makes it the active tab.
    pub(super) fn focused(&mut self, id: u32) {
        if self.partner() == Some(id) && !self.minimized {
            if let Some(i) = self.index(id) {
                self.active = i;
                self.changed = true;
                self.last_in.insert(self.state.workspace, id);
                self.show_address();
                self.layout();
                self.ask_https(id);
            }
        }
    }

    /// Asks now about a site without HTTPS that tried to open while it was out of sight.
    fn ask_https(&mut self, id: u32) {
        self.with(id, |t| if let Some(url) = t.no_https.take() { post(Ev::NoHttps { id, url }) });
    }

    /// In the panel of the sidebar, shortcuts for a page mean the page there.
    pub(super) fn page_key(&mut self, id: u32, c: Cmd) {
        // In the other half of a split view, as after a click there.
        if let Some(i) = self.index(id).filter(|_| self.partner() == Some(id)) {
            self.activate(i);
        }
        let Some(i) = self.index(id).filter(|_| self.side_open == Some(id)) else { return self.command(c) };
        match c {
            Cmd::CloseTab => self.command(Cmd::PanelClose),
            Cmd::Reload => self.command(Cmd::PanelReload),
            Cmd::ReloadFresh => if let Some(l) = self.tabs[i].live() { tools::reload_fresh(&l.view) },
            Cmd::Back => self.tabs[i].go(true),
            Cmd::Forward => self.tabs[i].go(false),
            _ => self.command(c),
        }
    }

    /// Entries of the speed dial that don't fit in the window.
    pub(super) fn hidden_dials(&self) -> usize {
        self.state.dials.len() - VIEW.with_borrow(|v| v.as_ref().map_or(0, |v| v.dials_shown())).min(self.state.dials.len())
    }

    /// The name the user types, without what would upset a menu.
    fn ask_name(&self, title: &str, label: &str, now: &str) -> Option<String> {
        let name = dialog::ask(self.hwnd, title, label, now, false)?;
        Some(name.replace(char::is_control, " ").trim().chars().take(50).collect())
    }

    pub(super) fn open_panel(&mut self, id: u32) {
        // That of an extension only lives while it is open, and doesn't need the bar.
        let last = self.side_open.replace(id).filter(|&l| l != id).and_then(|l| self.index(l));
        if let Some(l) = last.filter(|&l| self.tabs[l].shared.panel.borrow().is_some()) {
            self.close_tab(l);
        }
        self.state.sidebar |= self.index(id).is_some_and(|i| self.tabs[i].shared.panel.borrow().is_none());
        let Some(i) = self.index(id) else { return };
        self.load(i);
        self.layout();
        self.ask_https(id);
        if let Some(l) = self.tabs[i].live() {
            unsafe { let _ = l.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC); }
        }
    }

    fn open_workspace(&mut self, w: usize) {
        if w >= self.state.workspaces.len() {
            return;
        }
        self.state.workspace = w;
        let last = self.last_in.get(&w).and_then(|&id| self.index(id)).filter(|&i| self.tabs[i].workspace == w && self.tabs[i].side.is_none());
        let at = last.or(self.strip().first().copied()).unwrap_or_else(|| self.add_tab(String::new(), String::new(), false));
        self.activate(at);
    }

    /// Moves tabs elsewhere. If the active one is among them, a neighbour takes its place.
    fn move_to_workspace(&mut self, mut ids: Vec<u32>, w: usize) {
        ids.retain(|&id| self.index(id).is_some_and(|i| self.tabs[i].workspace != w));
        if ids.is_empty() || w >= self.state.workspaces.len() {
            return;
        }
        let active = self.tabs[self.active].id;
        let was_active = ids.contains(&active);
        if self.split.is_some_and(|(a, b)| ids.contains(&a) != ids.contains(&b)) {
            self.split = None;
        }
        let strip: Vec<u32> = self.strip().into_iter().map(|i| self.tabs[i].id).collect();
        let (before, after) = strip.split_at(strip.iter().position(|&s| s == active).unwrap_or(0));
        let next = after.iter().chain(before.iter().rev()).find(|s| !ids.contains(s)).copied();
        self.tabs.iter_mut().filter(|t| ids.contains(&t.id)).for_each(|t| t.workspace = w);
        self.last_in.insert(w, if was_active { active } else { ids[0] });
        self.arrange();
        if was_active {
            let to = next.and_then(|n| self.index(n)).unwrap_or_else(|| self.add_tab(String::new(), String::new(), false));
            self.activate(to);
        }
    }

    /// Makes a tab's pages dark or not, as the settings say for the site it shows.
    pub(super) fn apply_dark(&mut self, i: usize) {
        let t = &mut self.tabs[i];
        let want = if !self.state.dark_pages { 0 } else if address::host(&t.url).is_some_and(|h| self.state.light_sites.contains(&h)) { 2 } else { 1 };
        if let (true, Content::Live(l)) = (t.dark != want, &t.content) {
            tools::dark(&l.view, want == 1, want == 2);
            t.dark = want;
        }
    }

    /// Sets what is seen of a tab until its page has drawn itself: dark where pages are, or each new one would start with a white flash.
    pub(super) fn apply_canvas(&mut self, i: usize) {
        let t = &mut self.tabs[i];
        let Content::Live(l) = &t.content else { return };
        let left_light = self.state.dark_pages && address::host(&t.url).is_some_and(|h| self.state.light_sites.contains(&h));
        // The pages of extensions often have no background, and are there at once.
        let site = t.url.is_empty() || ["http:", "https:", "about:", "file:", "data:", "blob:"].iter().any(|s| t.url.starts_with(s));
        let canvas = t.shared.canvas.get().settle();
        t.shared.canvas.set(canvas);
        let color = if canvas.white || left_light || !site || !(self.state.dark_pages || windows_dark()) { 0xffffff } else { ui::bg() };
        if !canvas.white {
            unsafe { SetTimer(Some(self.hwnd), SETTLE, 1000, None); }
        }
        if t.canvas != Some(color) {
            l.set_canvas(color);
            t.canvas = Some(color);
        }
    }

    fn apply_theme(&mut self) {
        ui::set_theme(self.state.theme, self.state.accent);
        unsafe {
            for (brush, color) in [(&FIELD_BRUSH, ui::field()), (&PANEL_BRUSH, ui::surface())] {
                let _ = DeleteObject(brush.replace(CreateSolidBrush(ui::colorref(color))).into());
            }
            let color = ui::colorref(ui::bg());
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_CAPTION_COLOR, &color as *const _ as _, 4);
            for e in [self.edit, self.find] {
                let _ = InvalidateRect(Some(e), None, true);
            }
        }
        (0..self.tabs.len()).for_each(|i| self.apply_canvas(i));
        dust::show(self.hwnd, None, false); // its background has the old colour
        self.changed = true;
    }

    // Limits

    pub(super) fn apply_limits(&mut self) {
        if self.cpu.is_none() {
            self.cpu = limits::CpuLimit::new();
        }
        let works = self.cpu.as_ref().is_some_and(|c| c.set(Some(self.state.cpu_limit).filter(|p| *p > 0)));
        if !works && self.state.cpu_limit > 0 {
            self.state.cpu_limit = 0;
            alert("Windows didn't accept the CPU limit, so it is off.");
        }
        if let Some(v) = &self.vpn {
            v.limit(Some(self.state.net_limit * 1024).filter(|b| *b > 0));
        }
    }

    /// Limits the engine's new processes, and frees memory if it uses more than the user wants, or if Windows runs low.
    pub(super) fn keep_limits(&mut self) {
        let Some(env) = &self.env else { return };
        let mut over = false;
        if self.state.ram_limit > 0 || self.state.cpu_limit > 0 {
            let pids = tools::process_ids(env);
            if let Some(c) = self.cpu.as_ref().filter(|_| self.state.cpu_limit > 0) {
                c.hold(&pids);
            }
            over = self.state.ram_limit > 0 && limits::memory(&pids) >> 20 > self.state.ram_limit;
        }
        let low = limits::windows_is_low();
        if !over && !low {
            return;
        }
        let idle = (0..self.tabs.len()).filter(|&i| self.may_unload(i)).map(|i| &self.tabs[i])
            .map(|t| limits::Idle { id: t.id, left: t.left_at.elapsed(), asleep: t.asleep, refused: Instant::now() < t.refusals.1 }).collect();
        for (id, unload) in limits::to_free(over, low, idle) {
            let Some(i) = self.index(id) else { continue };
            if unload {
                self.put_away(i);
            } else if let Some(l) = self.tabs[i].live() {
                l.prepare_sleep(id); // notes where the user was, and is unloaded next time
            }
        }
    }

    fn set_net_limit(&mut self, kb: u64) {
        // The web engine can only be pointed at the limiter when it starts.
        let broken = self.env_proxy.is_some_and(|p| p.0 == NOWHERE);
        let restart = (broken || kb > 0 && self.env_proxy.is_none()) && (self.env.is_some() || self.env_pending);
        if restart && self.tabs.iter().any(|t| t.live().is_some() && (t.private || t.shared.typed.get())) && !dialog::confirm(self.hwnd, "Network limit",
            "Open pages will reload once to change this. Private tabs lose their data, and so does text you have typed but not sent.\n\nGo ahead?") {
            return;
        }
        self.state.net_limit = kb;
        self.changed = true;
        if kb > 0 && self.vpn.is_none() {
            self.vpn = start_vpn(self.hwnd);
            self.apply_vpn();
        }
        self.apply_limits();
        if restart {
            self.restart_engine();
        }
    }

    // Blocking

    pub(super) fn reload_filters(&mut self) {
        self.load_filters(true);
    }

    /// `changed` if the user changed the lists just now, and not only time has passed.
    fn load_filters(&mut self, changed: bool) {
        let target = self.hwnd.0 as isize;
        let proxy = self.proxy().filter(|p| p.1).map(|p| p.0);
        shields::load_in_background(&self.dir, self.state.lists.clone(), proxy, changed, self.filters_to.clone(), move || unsafe {
            let _ = PostMessageW(Some(HWND(target as _)), WM_FILTERS, WPARAM(0), LPARAM(0));
        });
    }

    /// Looks for a newer version. By itself, Drakonyx asks at most every few hours.
    fn check_update(&mut self, manual: bool) {
        self.update_at = Instant::now() + Duration::from_secs(3600);
        let target = self.hwnd.0 as isize;
        update::check_in_background(&self.dir, self.proxy().filter(|p| p.1).map(|p| p.0), manual, self.updates.0.clone(), move || unsafe {
            let _ = PostMessageW(Some(HWND(target as _)), WM_UPDATE, WPARAM(0), LPARAM(0));
        });
    }

    fn install_update(&mut self) {
        let mut lost = vec![];
        for (what, any) in [("Your private tabs will be closed.", self.tabs.iter().any(|t| t.private && !t.url.is_empty())),
            ("Downloads that haven't finished will stop.", self.downloading()),
            ("Text you typed into pages may be lost.", self.tabs.iter().any(|t| t.live().is_some() && t.shared.typed.get()))] {
            if any {
                lost.push(what);
            }
        }
        if !lost.is_empty() && !dialog::confirm(self.hwnd, "Update Drakonyx", &format!("Drakonyx will close and open again.\n\n{}\n\nUpdate now?", lost.join("\n"))) {
            return;
        }
        // Tabs that would not come back by themselves.
        let links: Vec<String> = if self.state.restore_tabs { vec![] } else {
            self.tabs.iter().filter(|t| !t.private && !t.pinned && t.side.is_none()).map(|t| t.lasting_url().to_string()).filter(|u| setup::link(u).is_some()).collect()
        };
        match update::install(&self.dir, &links) {
            Ok(()) => {
                self.updating = true;
                post(Ev::Close);
            }
            Err(e) => alert(&e),
        }
    }

    /// Small things that are checked now and then.
    pub(super) fn look_after(&mut self) {
        // Drakonyx may stay open for weeks, and YouTube's ads change within days.
        if Instant::now() >= self.lists_at {
            self.lists_at = Instant::now() + Duration::from_secs(3600);
            if shields::outdated(&self.dir, &self.state.lists) {
                self.load_filters(false);
            }
        }
        if !self.held.is_empty() && !self.plugins.holding() && self.sweeping.is_none() && self.putting_back.is_none() && self.going.is_empty() {
            self.held.drain(..).for_each(|id| post(Ev::Ready(id)));
        }
        if Instant::now() >= self.update_at {
            self.check_update(false);
        }
        let now = Instant::now();
        if self.offer.as_ref().is_some_and(|o| o.2.elapsed().as_secs() >= 5) {
            self.offer_login(); // the site signed in without opening another page
        }
        if self.copied.is_some_and(|c| now >= c.1) {
            self.forget_copied();
        }
        let rules = changed_at(&shields::rules_file(&self.dir));
        if rules != self.rules_from {
            self.rules_from = rules;
            self.reload_filters();
        }
        if self.ending.is_some_and(|t| now >= t) {
            post(Ev::Cleared(false));
        }
        if self.putting_back.is_some_and(|t| now >= t) {
            post(Ev::PutBack);
        }
        if self.sweeping.is_some_and(|t| now >= t) {
            post(Ev::Swept(self.sweep, false));
        }
    }

    // Staying signed in

    /// Closes a page. If the engine would go with it, what keeps the user signed in is fetched first.
    pub(super) fn let_go(&mut self, content: Content, private: bool) {
        let Content::Live(l) = content else { return };
        if private || self.ending.is_some() || self.tabs.iter().any(|t| !t.private && t.live().is_some()) {
            return;
        }
        tools::mute(&l.view, true);
        unsafe {
            let _ = l.controller.SetIsVisible(false);
            let _ = l.view.Stop();
        }
        self.partings += 1;
        let n = self.partings;
        signin::collect(&l, move |c| post(Ev::Kept(n, c)));
        self.parting.push((l, n));
        // In case the engine doesn't answer.
        unsafe { SetTimer(Some(self.hwnd), PARTING, 2500, None); }
    }

    pub(super) fn kept(&mut self, n: u32, mut cookies: Vec<serde_json::Value>) {
        cookies.retain(|c| !forget::takes(&self.state.forget_pending, c));
        let Some(i) = self.parting.iter().position(|p| p.1 == n) else { return };
        drop(self.parting.remove(i));
        // With another page open, the engine still has them.
        if !cookies.is_empty() && !self.state.clear_pending && !self.tabs.iter().any(|t| !t.private && t.live().is_some()) {
            self.cookies = cookies;
        }
        if self.leaving && self.parting.is_empty() {
            self.finish(false);
        }
    }

    /// Asks where a download goes, unless the user doesn't want that. Cancelling stops the download.
    pub(super) fn save_where(&mut self, s: web::Save) {
        if self.gone || self.gathering.is_some() || self.quitting || self.leaving || self.ending.is_some() {
            return; // dropped, which cancels it
        }
        if !self.state.ask_where {
            return s.to(None);
        }
        self.saves.push_back(s);
        self.ask_next();
    }

    /// One question at a time. Its window has a thread of its own, so that Drakonyx can still save everything if Windows shuts down.
    fn ask_next(&mut self) {
        if self.saving.is_some() {
            return;
        }
        let Some(s) = std::iter::from_fn(|| self.saves.pop_front()).find(|s| !s.over()) else { return };
        if self.minimized {
            unsafe { let _ = ShowWindow(self.hwnd, SW_RESTORE); }
        }
        let proposed = s.path();
        let dirs: Vec<PathBuf> = self.state.save_dir.iter().cloned().chain(proposed.parent().map(Into::into)).collect();
        let (name, owner) = (proposed.file_name().unwrap_or_default().to_string_lossy().into_owned(), self.hwnd.0 as isize);
        self.saving = Some(s);
        self.in_background(move || Reply::SaveTo(dialog::save(HWND(owner as _), &dirs, &name).map_err(|_| ())));
    }

    pub(super) fn save_to(&mut self, chosen: std::result::Result<Option<PathBuf>, ()>) {
        let Some(s) = self.saving.take() else { return };
        match chosen {
            Ok(Some(path)) => {
                if !s.private {
                    self.state.save_dir = path.parent().map(Into::into);
                    self.changed = true;
                }
                s.to(Some(&path));
            }
            Ok(None) => {} // dropped, which cancels it
            Err(()) => s.to(None), // Windows can't ask, so it goes where it would without
        }
        self.ask_next();
    }

    /// Looks whether the downloads folder is there. That can take long for one on a network, so not here.
    pub(super) fn check_downloads(&self) {
        if let Some(dir) = self.state.download_dir.clone() {
            self.in_background(move || Reply::Folder(dir.is_dir(), dir));
        }
    }

    // Downloads that opened in a tab of their own

    /// Whether closing this tab, in which a download started, takes nothing from the user.
    pub(super) fn only_a_download(&self, i: usize) -> bool {
        let t = &self.tabs[i];
        t.from.is_some() && t.shared.untouched_window() && t.can_go() == (false, false) && !t.pinned && t.side.is_none()
            && !(i == self.active && self.composing()) && self.split.is_none_or(|(a, b)| a != t.id && b != t.id)
            && self.tabs.iter().any(|o| o.id != t.id && o.side.is_none() && o.workspace == t.workspace)
    }

    /// Closes a tab, but not the page behind it until its download has ended. `end_fetched` continues.
    pub(super) fn close_but_fetch(&mut self, i: usize) {
        let t = &mut self.tabs[i];
        let from = t.from;
        if let Some(o) = address::origin(t.lasting_url()).filter(|_| !t.private) {
            t.been.insert(o); // its download may have left cookies
        }
        t.opener = from; // the user goes back to where they were
        (t.wanted, t.url) = (None, "about:blank".into()); // not for "Reopen closed tab", which would fetch the file again
        self.keep_fetching(i);
        self.close_tab(i);
    }

    /// Takes the page out of a tab that closes, and keeps it unseen until its downloads have ended.
    pub(super) fn keep_fetching(&mut self, i: usize) {
        let t = &mut self.tabs[i];
        if let Content::Live(l) = std::mem::replace(&mut t.content, Content::Empty) {
            let (shared, private) = (t.shared.clone(), t.private);
            self.hold(l, shared, private);
        }
    }

    /// Whoever opened the window can still reach it, but nothing may go on in it unseen: no script, camera or call.
    pub(super) fn hold(&mut self, l: Live, shared: Rc<Shared>, private: bool) {
        l.show(false);
        tools::mute(&l.view, true);
        tools::ask(&l.view, "Emulation.setScriptExecutionDisabled", serde_json::json!({ "value": true }), |_| {});
        if !matches!(l.source().as_str(), "" | "about:blank") {
            l.wake();
            l.navigate("about:blank");
        }
        self.fetching.push((l, shared, private, Instant::now()));
    }

    pub(super) fn downloading(&self) -> bool {
        self.unfinished() || !self.fetching.is_empty() || self.tabs.iter().any(|t| t.shared.downloads.get() > 0)
    }

    pub(super) fn end_fetched(&mut self) {
        while let Some(n) = self.fetching.iter().position(|f| f.1.downloads.get() == 0 || !f.1.kept.get() && !f.1.untouched_window()
            // The user closed it, so if it doesn't leave its page, its download goes too.
            || f.3.elapsed().as_secs() >= 5 && !matches!(f.0.source().as_str(), "" | "about:blank")) {
            let (l, _, private, _) = self.fetching.remove(n);
            self.let_go(Content::Live(l), private);
        }
    }

    /// Whether what keeps the user signed in outlasts this run.
    fn stays_signed_in(&self) -> bool {
        (self.state.restore_tabs || self.updating) && !self.state.clear_on_exit && !self.state.clear_pending
    }

    /// Windows is shutting down: there is only a moment.
    pub(super) fn save_signin(&mut self, found: Vec<serde_json::Value>) {
        if self.stays_signed_in() {
            if !found.is_empty() {
                self.cookies = found;
            }
            self.cookies.retain(|c| !forget::takes(&self.state.forget_pending, c));
            signin::save(&self.dir, &self.cookies);
        }
    }
    pub(super) fn any_page(&self) -> Option<&Live> {
        self.tabs.iter().filter(|t| !t.private).find_map(Tab::live).or_else(|| self.going.iter().find_map(|g| g.page()))
            .or_else(|| self.fetching.iter().find(|f| !f.2).map(|f| &f.0)).filter(|_| self.stays_signed_in())
    }

    /// Takes a page that has no tab any more. If no tab has one, only this still knows what keeps the user signed in.
    pub(super) fn page_without_tab(&mut self) -> Option<Content> {
        if let Some(l) = self.going.iter_mut().find_map(|g| g.take_page()) {
            return Some(Content::Live(l));
        }
        let n = self.fetching.iter().position(|f| !f.2)?;
        Some(Content::Live(self.fetching.remove(n).0))
    }

    /// Asks the open pages what they stored for their tab, which some sites need to keep the user signed in.
    /// Returns whether to wait for `Ev::Stored`, or `Ev::Gathered` if a page doesn't answer.
    pub(super) fn gather_before_exit(&mut self) -> bool {
        if !self.stays_signed_in() || self.leaving {
            return false;
        }
        let ids: Vec<u32> = self.to_gather().map(|(id, l)| { l.stored(move |p| post(Ev::Stored(id, p))); id }).collect();
        if ids.is_empty() {
            return false;
        }
        self.gathering = Some(ids);
        self.offer = None;
        self.end_questions();
        self.save();
        unsafe {
            let _ = ShowWindow(self.fly, SW_HIDE); // doesn't go with the window it belongs to
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            SetTimer(Some(self.hwnd), GATHER, 1000, None);
        }
        true
    }

    /// Those that sleep were asked when they went to sleep.
    pub(super) fn to_gather(&self) -> impl Iterator<Item = (u32, &Live)> {
        self.tabs.iter().filter(|t| t.lasts() && !t.asleep && t.shared.ready.get()).filter_map(|t| Some((t.id, t.live()?)))
    }

    pub(super) fn stored(&mut self, id: u32, packed: signin::Answer) {
        if self.gathering.as_ref().is_none_or(|g| !g.contains(&id)) {
            return; // too late
        }
        self.with(id, |t| t.note_stored(packed));
        let left = self.gathering.as_mut().unwrap();
        left.retain(|i| *i != id);
        if left.is_empty() {
            unsafe { let _ = KillTimer(Some(self.hwnd), GATHER); }
            self.close_now();
        }
    }

    /// After `save`, which decides on the place of each tab.
    pub(super) fn save_tab_storage(&self) {
        if self.stays_signed_in() {
            signin::save_tabs(&self.dir, self.tabs.iter().filter(|t| t.lasts()).enumerate().filter_map(|(n, t)| Some((n, t.lasting_url(), t.packed.as_ref()?))));
        }
    }

    /// Returns whether to wait for `Ev::Kept` before closing.
    pub(super) fn keep_before_exit(&mut self) -> bool {
        if !self.stays_signed_in() || self.leaving {
            return false;
        }
        self.save();
        self.leaving = true;
        if let Some(i) = self.tabs.iter().position(|t| !t.private && t.live().is_some()) {
            let content = std::mem::replace(&mut self.tabs[i].content, Content::Empty);
            self.tabs.iter_mut().for_each(Tab::unload);
            self.let_go(content, false);
        } else {
            // One may be about to open, and would then seem to hold what keeps the user signed in.
            self.tabs.iter_mut().for_each(Tab::unload);
            if let Some(content) = self.page_without_tab().filter(|_| self.parting.is_empty()) {
                self.let_go(content, false);
            }
        }
        self.going.clear(); // what is left is deleted at the next start
        unsafe { let _ = ShowWindow(self.hwnd, SW_HIDE); }
        !self.parting.is_empty()
    }

    // Ending

    pub(super) fn end_of_session(&mut self) {
        if self.state.clear_on_exit {
            self.history.clear();
            self.state.clear_pending = true;
        }
        self.state.running = false;
        for _ in 0..10 {
            self.forget_copied();
            if self.copied.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// Returns whether to wait for `Ev::Cleared` before closing.
    pub(super) fn clear_before_exit(&mut self) -> bool {
        self.end_of_session();
        self.offer = None;
        if !self.state.clear_on_exit {
            return false;
        }
        let Some(keep) = self.tabs.iter().find(|t| !t.private && t.live().is_some()).map(|t| t.id) else { return false };
        // Pages that are still open could store something again.
        self.save();
        self.tabs.iter_mut().filter(|t| t.id != keep).for_each(Tab::unload);
        let Some(l) = self.index(keep).and_then(|i| self.tabs[i].live()) else { return false };
        unsafe { let _ = ShowWindow(self.hwnd, SW_HIDE); }
        self.ending = Some(Instant::now() + Duration::from_secs(8));
        // The page itself has to go first, or it could store something again. `emptied` continues.
        l.navigate("about:blank");
        self.emptying = Some(keep);
        true
    }

    /// A page finished loading while Drakonyx is ending.
    pub(super) fn emptied(&mut self, id: u32) {
        let Some(l) = self.index(id).filter(|_| self.emptying == Some(id)).and_then(|i| self.tabs[i].live()) else { return };
        if l.source() == "about:blank" {
            // If it doesn't work, it is done before the next page opens.
            if l.clear_data(|ok| post(Ev::Cleared(ok))).is_err() {
                post(Ev::Cleared(false));
            }
            self.emptying = None;
        }
    }

    // Page tools

    pub(super) fn keep_picture(&mut self, name: &str, png: std::result::Result<Vec<u8>, String>) {
        let mut copied = false;
        let saved = png.and_then(|png| {
            copied = tools::copy_picture(&png);
            tools::save_picture(&png, name)
        });
        match saved {
            Ok(file) => {
                let text = format!("The screenshot was {}saved as:\n\n{}\n\nOpen it now?", if copied { "copied, and " } else { "" }, file.display());
                unsafe {
                    if MessageBoxW(Some(self.hwnd), &HSTRING::from(text), w!("Screenshot"), MB_YESNO | MB_ICONINFORMATION | MB_DEFBUTTON2) == IDYES {
                        ShellExecuteW(Some(self.hwnd), w!("open"), &HSTRING::from(file.as_path()), None, None, SW_SHOWNORMAL);
                    }
                }
            }
            Err(e) if copied => alert(&format!("The screenshot was copied, but could not be saved.\n\n{e}")),
            Err(e) => alert(&format!("The screenshot could not be made.\n\n{e}")),
        }
    }

    // Passwords

    pub(super) fn signed_in(&mut self, id: u32, login: Login) {
        let known = self.vault.for_page(&login.origin).iter().any(|l| l.user == login.user && l.pass == login.pass);
        // Over an open connection, others may have read it already. It isn't worth keeping.
        if self.state.offer_passwords && !known && !self.vault.never(&login.origin) && !security::insecure(&login.origin) {
            self.offer = Some((id, login, Instant::now()));
        }
    }

    pub(super) fn offer_login(&mut self) {
        let Some((_, login, _)) = self.offer.take() else { return };
        let site = site_name(&login.origin);
        let update = self.vault.for_page(&login.origin).iter().any(|l| l.user == login.user);
        let who = if login.user.is_empty() { String::new() } else { format!(" for {}", login.user) };
        let text = if update { format!("Change the saved password{who} on {site}?") } else { format!("Save the password{who} on {site}?") }
            + "\n\nIt is encrypted for your Windows account. Choose No to never be asked for this site.";
        match unsafe { MessageBoxW(Some(self.hwnd), &HSTRING::from(text), w!("Save password"), MB_YESNOCANCEL | MB_ICONQUESTION | MB_DEFBUTTON3) } {
            IDYES => { self.vault.put(login); }
            IDNO => self.vault.set_never(&login.origin),
            _ => return,
        }
        self.passwords_changed();
    }

    fn passwords_changed(&mut self) {
        self.list_version += 1;
        if !self.vault.save(&self.dir) {
            self.changed = true; // tried again with the next save
        }
    }

    fn fill(&mut self, n: usize) {
        let t = &self.tabs[self.active];
        let Some(l) = t.live() else { return };
        // What the engine says is on screen, not what the address bar expects.
        let source = l.source();
        let Some(origin) = address::origin(&source) else { return };
        // The page may have changed while the menu was open.
        let Some((_, user)) = self.picks.get(n).filter(|p| p.0 == origin) else { return };
        let Some(login) = self.vault.for_page(&source).into_iter().find(|l| l.user == *user) else { return };
        if security::insecure(&source) && !dialog::confirm(self.hwnd, "Connection not secure",
            "The connection to this site is not encrypted, so others on the network could read this password.\n\nFill it in anyway?") {
            return;
        }
        // The question may have taken a while. The script itself checks that the page is still on this site.
        if let Some(l) = self.tabs[self.active].live() {
            web::run(&l.view, &vault::fill_script(&login, &origin));
        }
        self.vault.touch(&login.origin, &login.user, history::now());
        self.changed = true;
        self.focus_page();
    }

    fn copy(&mut self, text: &str, secret: bool) {
        unsafe {
            if OpenClipboard(Some(self.hwnd)).is_err() {
                return alert("Another program is using the clipboard. Try again.");
            }
            let _ = EmptyClipboard();
            let put = |format: u32, data: &[u16]| {
                let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2) else { return };
                let to = GlobalLock(h) as *mut u16;
                if !to.is_null() {
                    std::ptr::copy_nonoverlapping(data.as_ptr(), to, data.len());
                    let _ = GlobalUnlock(h);
                    let _ = SetClipboardData(format, Some(HANDLE(h.0)));
                }
            };
            if secret {
                // Windows' clipboard history and cloud clipboard respect these.
                for name in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("CanIncludeInClipboardHistory"), w!("CanUploadToCloudClipboard")] {
                    put(RegisterClipboardFormatW(name), &[0, 0]);
                }
            }
            put(13, &text.encode_utf16().chain([0]).collect::<Vec<_>>()); // CF_UNICODETEXT
            let _ = CloseClipboard();
            self.copied = secret.then(|| (GetClipboardSequenceNumber(), Instant::now() + ON_CLIPBOARD));
        }
    }

    /// Takes a copied password off the clipboard, unless something else was copied since.
    fn forget_copied(&mut self) {
        let Some((number, _)) = self.copied else { return };
        unsafe {
            if GetClipboardSequenceNumber() == number {
                if OpenClipboard(Some(self.hwnd)).is_err() {
                    return; // tried again soon
                }
                let _ = EmptyClipboard();
                let _ = CloseClipboard();
            }
        }
        self.copied = None;
    }

    fn import_passwords(&mut self) {
        if !dialog::confirm(self.hwnd, "Import passwords", "First export your passwords from the other browser. In Chrome: Passwords and autofill > Google Password Manager > Settings > Export passwords.\n\n\
            That file can be read by anyone who opens it, so Drakonyx offers to delete it afterwards.\n\nChoose the file now?") {
            return;
        }
        let mut name = [0u16; 1024];
        let mut ask = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: self.hwnd,
            lpstrFilter: w!("Exported passwords (*.csv)\0*.csv\0All files\0*.*\0"),
            lpstrFile: windows::core::PWSTR(name.as_mut_ptr()),
            nMaxFile: name.len() as u32,
            Flags: OFN_FILEMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR | OFN_DONTADDTORECENT,
            ..Default::default()
        };
        if !unsafe { GetOpenFileNameW(&mut ask) }.as_bool() {
            return;
        }
        let file = PathBuf::from(String::from_utf16_lossy(&name[..name.iter().position(|c| *c == 0).unwrap_or(0)]));
        let found = std::fs::read(&file).map_err(|e| e.to_string()).and_then(|b| self.vault.import_csv(&b));
        let o = match found {
            Ok(o) => o,
            Err(e) => return alert(&format!("The passwords could not be imported.\n\n{e}")),
        };
        self.list_version += 1;
        if !self.vault.save(&self.dir) {
            self.changed = true;
            return alert("The passwords were read, but could not be saved yet. Keep the file until they are listed under Passwords after a restart.");
        }
        self.show_imported(address::PASSWORDS);
        self.refresh();
        let mut text = format!("Imported {}.", count(o.added, "password"));
        for (n, what) in [(o.updated, "updated"), (o.same, "already here"), (o.skipped, "skipped, because they have no web address or no password")] {
            if n > 0 {
                text += &format!("\n{n} {what}.");
            }
        }
        text += &format!("\n\nDelete the exported file now? Anyone who opens it can read your passwords.\n\n{}", file.display());
        if unsafe { MessageBoxW(Some(self.hwnd), &HSTRING::from(text), w!("Import passwords"), MB_YESNO | MB_ICONWARNING) } == IDYES {
            if let Err(e) = std::fs::remove_file(&file) {
                alert(&format!("The file could not be deleted. Please delete it yourself.\n\n{e}"));
            }
        }
    }

    // Menus

    /// The menu under a button of the toolbar.
    pub(super) fn menu_below(&mut self, h: Hit) {
        let (x, y) = VIEW.with_borrow(|v| v.as_ref().map(|v| v.anchor(h)).unwrap_or_default());
        self.options(h, POINT { x, y });
    }

    /// What can be done with the thing that was clicked.
    pub(super) fn options(&mut self, h: Hit, at: POINT) {
        match h {
            Hit::Tab(i) | Hit::Close(i) => if let Some(i) = self.from_strip(i) {
                self.pop_up(at, TPM_LEFTALIGN, |app, menu, item| app.fill_tab(i, menu, item));
            },
            Hit::Group(i) => if let Some(&g) = self.groups_shown.get(i) {
                self.pop_up(at, TPM_LEFTALIGN, |app, menu, item| {
                    let Some(group) = app.state.groups.iter().find(|o| o.id == g) else { return };
                    item(menu, "New tab in this group", Cmd::NewTabIn(g), false);
                    line(menu);
                    item(menu, "Show only the name", Cmd::Collapse(g), group.collapsed);
                    item(menu, "Rename…", Cmd::RenameGroup(g), false);
                    sub(menu, "Colour", |m| for (name, color) in ui::GROUP_COLORS {
                        item(m, name, Cmd::GroupColor(g, *color), group.color == *color);
                    });
                    if app.state.workspaces.len() > 1 {
                        sub(menu, "Move to workspace", |m| for (w, name) in app.state.workspaces.iter().enumerate() {
                            item(m, name, Cmd::GroupToWorkspace(g, w), app.state.workspace == w);
                        });
                    }
                    line(menu);
                    item(menu, "Ungroup", Cmd::Ungroup(g), false);
                    item(menu, "Close these tabs", Cmd::CloseGroup(g), false);
                });
            },
            Hit::Workspace => self.pop_up(at, TPM_LEFTALIGN, |app, menu, item| app.fill_workspaces(menu, item)),
            Hit::SideAdd => self.pop_up(at, TPM_LEFTALIGN, |app, menu, item| app.fill_side_apps(menu, item)),
            Hit::Side(i) => self.pop_up(at, TPM_LEFTALIGN, |_, menu, item| {
                item(menu, "Open", Cmd::OpenSideApp(i), false);
                item(menu, "Remove from the sidebar", Cmd::RemoveSideApp(i), false);
                line(menu);
                item(menu, "Show the sidebar\tCtrl+Shift+E", Cmd::Sidebar, true);
            }),
            Hit::Dial(index) => self.pop_up(at, TPM_LEFTALIGN, |_, menu, item| {
                item(menu, "Open in new tab", Cmd::OpenDial { index, background: true }, false);
                item(menu, "Rename…", Cmd::RenameDial(index), false);
                item(menu, "Remove", Cmd::RemoveDial(index), false);
            }),
            Hit::DialAdd => self.pop_up(at, TPM_LEFTALIGN, |app, menu, item| {
                item(menu, "Add a website…", Cmd::AddDial, false);
                let all = &app.state.dials;
                let hidden = all.len() - app.hidden_dials()..all.len();
                if !hidden.is_empty() {
                    line(menu);
                    for index in hidden.clone() {
                        item(menu, &format!("Open {}", all[index].title.replace('\t', " ")), Cmd::OpenDial { index, background: false }, false);
                    }
                    sub(menu, "Remove", |m| for index in hidden {
                        item(m, &all[index].title.replace('\t', " "), Cmd::RemoveDial(index), false);
                    });
                }
            }),
            Hit::Engine => self.pop_up(at, TPM_LEFTALIGN, |app, menu, item| for (i, (name, url)) in address::ENGINES.iter().enumerate() {
                item(menu, name, Cmd::Search(i), app.state.search == *url);
            }),
            Hit::Shield => self.pop_up(at, TPM_LEFTALIGN, |app, menu, item| app.fill_shield(menu, item)),
            Hit::PopUps => self.pop_up(at, TPM_LEFTALIGN, |app, menu, item| app.fill_pop_ups(menu, item)),
            Hit::Offer | Hit::Addon(_) | Hit::Addons | Hit::RowMenu(_) => self.addon_options(h, at),
            Hit::Reload => self.pop_up(at, TPM_LEFTALIGN, |_, menu, item| {
                item(menu, "Reload\tCtrl+R", Cmd::Reload, false);
                item(menu, "Reload without saved files\tCtrl+Shift+R", Cmd::ReloadFresh, false);
            }),
            Hit::Key => {
                let source = self.tabs[self.active].live().map(Live::source).unwrap_or_default();
                let origin = address::origin(&source).unwrap_or_default();
                self.picks = self.vault.for_page(&source).into_iter().map(|l| (origin.clone(), l.user)).collect();
                self.pop_up(at, TPM_LEFTALIGN, |app, menu, item| {
                for (n, (_, user)) in app.picks.iter().enumerate() {
                    item(menu, &if user.is_empty() { "Fill in the password".into() } else { format!("Fill in {}", user.replace('\t', " ")) }, Cmd::Fill(n), false);
                }
                line(menu);
                item(menu, "All passwords", Cmd::Passwords, false);
                });
            }
            _ => {}
        }
    }

    fn fill_tab(&self, i: usize, menu: HMENU, item: Items) {
        let t = &self.tabs[i];
        let id = t.id;
        if self.partner().is_some() && (i == self.active || self.partner() == Some(id)) {
            item(menu, "End split view", Cmd::Unsplit, false);
        } else {
            item(menu, if i == self.active { "Split view with a new tab" } else { "Show next to the active tab" }, Cmd::Split(id), false);
        }
        item(menu, if t.pinned { "Unpin tab" } else { "Pin tab" }, if t.pinned { Cmd::Unpin(id) } else { Cmd::Pin(id) }, false);
        sub(menu, "Group", |m| {
            item(m, "New group…", Cmd::NewGroup(id), false);
            for g in self.state.groups.iter().filter(|g| self.tabs.iter().any(|o| o.group == Some(g.id) && o.workspace == t.workspace)) {
                item(m, if g.name.is_empty() { "Unnamed group" } else { &g.name }, Cmd::JoinGroup(id, g.id), t.group == Some(g.id));
            }
            if t.group.is_some() {
                line(m);
                item(m, "Take out of its group", Cmd::LeaveGroup(id), false);
            }
        });
        if self.state.workspaces.len() > 1 {
            sub(menu, "Move to workspace", |m| for (w, name) in self.state.workspaces.iter().enumerate() {
                item(m, name, Cmd::MoveToWorkspace(id, w), t.workspace == w);
            });
        }
        line(menu);
        item(menu, "Mute", Cmd::Mute(id), t.muted);
        if !t.url.is_empty() {
            item(menu, "Duplicate", Cmd::Duplicate(id), false);
            if !t.private && !t.is_new() && !address::is_own_page(&t.url) {
                item(menu, "Add to speed dial", Cmd::DialPage(id), self.state.dials.iter().any(|d| d.url == t.url));
            }
        }
        line(menu);
        item(menu, "Close\tCtrl+W", Cmd::Close(id), false);
        item(menu, "Close the others", Cmd::CloseOthers(id), false);
        item(menu, "Reopen closed tab\tCtrl+Shift+T", Cmd::Reopen, false);
    }

    /// The site of the active tab.
    fn site(&self) -> Option<String> {
        address::host(&self.tabs[self.active].url)
    }

    fn reload_page(&self) {
        if let Some(l) = self.tabs[self.active].live() {
            unsafe { let _ = l.view.Reload(); }
        }
    }

    /// What is blocked on this site, and on all of them.
    fn fill_shield(&self, menu: HMENU, item: Items) {
        let t = &self.tabs[self.active];
        if let Some(h) = self.site() {
            let (ads, pop_ups) = (t.shared.blocked.get() as usize, t.shared.popups.borrow().len());
            note(menu, &format!("Drakonyx Shield on {h}: {} and {} blocked", count(ads, "ad or tracker").replace("ad or trackers", "ads and trackers"), count(pop_ups, "pop-up")));
            line(menu);
            if self.state.block_ads {
                item(menu, "Block ads and trackers on this site", Cmd::Shields, self.shields.enabled_for(&t.url));
            }
            if self.state.block_popups {
                item(menu, "Block pop-ups on this site", Cmd::PopUpsHere, !self.guard.popup_sites.borrow().contains(&h));
            }
            if self.state.autoplay != autoplay::ALLOW {
                item(menu, "Let videos start by themselves on this site", Cmd::AutoplayHere, self.guard.autoplay_sites.borrow().contains(&h));
            }
            if pop_ups > 0 {
                sub(menu, "Open a blocked pop-up", |m| self.fill_blocked(m, item));
            }
            if t.live().is_some() {
                item(menu, "Connection and certificate…", Cmd::Certificate, false);
            }
            self.fill_forget(menu, item);
            line(menu);
        }
        item(menu, "Block ads and trackers everywhere", Cmd::BlockAds, self.state.block_ads);
        item(menu, "Block pop-ups everywhere", Cmd::BlockPopUps, self.state.block_popups);
        item(menu, "Skip tracking detours", Cmd::Detours, self.state.skip_detours);
        line(menu);
        item(menu, "All settings", Cmd::Settings, false);
    }

    fn fill_blocked(&self, menu: HMENU, item: Items) {
        for (n, url) in self.tabs[self.active].shared.popups.borrow().iter().enumerate() {
            item(menu, &format!("Open {}", history::bare(url).chars().take(60).collect::<String>()), Cmd::OpenPopUp(n), false);
        }
    }

    fn fill_pop_ups(&self, menu: HMENU, item: Items) {
        note(menu, "Drakonyx blocked these pop-ups");
        self.fill_blocked(menu, item);
        line(menu);
        if let Some(h) = self.site() {
            item(menu, &format!("Always allow pop-ups from {h}"), Cmd::PopUpsHere, self.guard.popup_sites.borrow().contains(&h));
        }
    }

    /// Everything in the main menu, from top to bottom.
    pub(super) fn fill_main(&self, menu: HMENU, sources: &[bookmarks::Source], item: Items) {
        let icon = |glyph: &str| picture(menu, glyph);
        item(menu, "New tab\tCtrl+T", Cmd::NewTab, false);
        icon("\u{E710}");
        item(menu, "New private tab\tCtrl+Shift+N", Cmd::NewPrivate, false);
        icon("\u{E727}");
        line(menu);
        item(menu, "Sidebar\tCtrl+Shift+E", Cmd::Sidebar, self.state.sidebar);
        icon("\u{E90C}");
        sub(menu, "NordVPN", |m| self.fill_vpn(m, item));
        icon("\u{E72E}");
        sub(menu, "Drakonyx Shield", |m| self.fill_shield(m, item));
        icon("\u{EA18}");
        sub(menu, "Extensions", |m| self.fill_addons(m, item));
        icon(addons::PUZZLE);
        line(menu);
        sub(menu, "Passwords", |m| {
            item(m, "All passwords", Cmd::Passwords, false);
            item(m, "Offer to save passwords", Cmd::OfferPasswords, self.state.offer_passwords);
            item(m, "Import from a file (CSV)…", Cmd::ImportPasswords, false);
        });
        icon("\u{E8D7}");
        sub(menu, "History", |m| {
            item(m, "All history\tCtrl+H", Cmd::History, false);
            item(m, "Reopen closed tab\tCtrl+Shift+T", Cmd::Reopen, false);
            item(m, "Tabs open and recently closed\tCtrl+Shift+A", Cmd::TabSearch, false);
        });
        icon("\u{E81C}");
        sub(menu, "Bookmarks", |m| {
            item(m, "Bookmark this page\tCtrl+D", Cmd::Bookmark, false);
            item(m, "Show all bookmarks\tCtrl+Shift+O", Cmd::Bookmarks, false);
            item(m, "Show bookmarks bar\tCtrl+Shift+B", Cmd::BookmarksBar, self.state.bookmarks_bar);
            if !self.state.bookmarks.is_empty() {
                line(m);
            }
            unsafe { fill_with_bookmarks(m, 0, self.state.bookmarks.iter().enumerate(), item); }
        });
        icon(ui::STAR);
        sub(menu, "Tabs", |m| self.fill_tabs_menu(m, item));
        icon("\u{E8A9}");
        item(menu, "Downloads\tCtrl+J", Cmd::Downloads, false);
        icon("\u{E896}");
        sub(menu, "Import", |m| {
            for (i, s) in sources.iter().enumerate() {
                if s.bookmarks().is_file() {
                    item(m, &format!("Bookmarks from {}", s.name), Cmd::ImportBookmarks(i), false);
                }
                if s.history().is_file() {
                    item(m, &format!("History from {}", s.name), Cmd::ImportHistory(i), false);
                }
            }
            item(m, "Passwords from a file (CSV)…", Cmd::ImportPasswords, false);
        });
        icon("\u{E8B5}");
        item(menu, "Clear browsing data…\tCtrl+Shift+Del", Cmd::ClearData, false);
        icon("\u{E74D}");
        line(menu);
        let zoom = self.tabs[self.active].live().map_or(1.0, Live::zoom);
        sub(menu, &format!("Zoom ({:.0}%)", zoom * 100.0), |m| {
            item(m, "Zoom in\tCtrl++", Cmd::Zoom(1), false);
            item(m, "Zoom out\tCtrl+-", Cmd::Zoom(-1), false);
            item(m, "Back to 100%\tCtrl+0", Cmd::Zoom(0), false);
        });
        icon("\u{E71E}");
        item(menu, "Full screen\tF11", Cmd::Fullscreen, false);
        icon("\u{E740}");
        line(menu);
        item(menu, "Print…\tCtrl+P", Cmd::Print, false);
        icon("\u{E749}");
        item(menu, "Find in page…\tCtrl+F", Cmd::Find, false);
        icon("\u{E721}");
        item(menu, "Save page as…", Cmd::SaveAs, false);
        icon("\u{E74E}");
        sub(menu, "More tools", |m| {
            self.fill_page(m, item);
            line(m);
            item(m, "Reload without saved files\tCtrl+Shift+R", Cmd::ReloadFresh, false);
            item(m, "Copy the address of this page", Cmd::CopyLink, false);
            item(m, "Memory and CPU by tab", Cmd::TaskManager, false);
            item(m, "Developer tools\tF12", Cmd::DevTools, false);
        });
        icon("\u{EC7A}");
        line(menu);
        sub(menu, "Look and sound", |m| self.fill_look(m, item));
        icon("\u{E790}");
        sub(menu, "Limits", |m| self.fill_limits(m, item));
        icon("\u{EC4A}");
        sub(menu, "Security", |m| {
            item(m, "Always use secure connections (HTTPS)", Cmd::Https, self.state.https);
            item(m, "Site permissions…", Cmd::Permissions, false);
            sub(m, "Refuse on every site", |r| self.fill_refused(r, item));
            self.fill_security(m, item);
        });
        icon("\u{E83D}");
        line(menu);
        sub(menu, "Help", |m| {
            item(m, "Default browser…", Cmd::Default, setup::is_default());
            match &self.update {
                Update::Ready { version, .. } => item(m, &format!("Update to Drakonyx {version} now"), Cmd::InstallUpdate, false),
                _ => item(m, "Check for updates", Cmd::UpdatePage, false),
            }
            if self.reportable().is_some() {
                item(m, "Report a broken site…", Cmd::ReportSite, false);
            }
            item(m, "About Drakonyx", Cmd::About, false);
        });
        icon("\u{E897}");
        item(menu, "Settings", Cmd::Settings, false);
        icon("\u{E713}");
        item(menu, "Exit", Cmd::Quit, false);
        icon("\u{E7E8}");
    }

    pub(super) fn fill_refused(&self, menu: HMENU, item: Items) {
        for (kind, name, _) in &PERMISSIONS[..COMMON] {
            item(menu, name, Cmd::RefuseEverywhere(*kind), self.state.refused.contains(kind));
        }
    }

    pub(super) fn fill_workspaces(&self, menu: HMENU, item: Items) {
        for (w, name) in self.state.workspaces.iter().enumerate() {
            let n = self.tabs.iter().filter(|t| t.side.is_none() && !t.unseen && t.workspace == w).count();
            item(menu, &format!("{name}\t{n}"), Cmd::Workspace(w), w == self.state.workspace);
        }
        line(menu);
        item(menu, "New workspace…", Cmd::NewWorkspace, false);
        item(menu, "Rename this one…", Cmd::RenameWorkspace(self.state.workspace), false);
        if self.state.workspaces.len() > 1 {
            item(menu, "Remove this one…", Cmd::RemoveWorkspace(self.state.workspace), false);
        }
    }

    pub(super) fn fill_side_apps(&self, menu: HMENU, item: Items) {
        // Those that don't fit in the window.
        let shown = VIEW.with_borrow(|v| v.as_ref().map_or(0, |v| v.side_shown()));
        if self.state.sidebar && shown < self.state.side_apps.len() {
            for (i, a) in self.state.side_apps.iter().enumerate().skip(shown) {
                item(menu, &format!("Open {}", a.name), Cmd::OpenSideApp(i), false);
            }
            line(menu);
        }
        for (i, (name, url)) in SIDE_APPS.iter().enumerate() {
            if !self.state.side_apps.iter().any(|a| a.url == *url) {
                item(menu, name, Cmd::AddSideApp(i), false);
            }
        }
        line(menu);
        item(menu, "Another website…", Cmd::AddOtherSideApp, false);
        item(menu, "Show the sidebar\tCtrl+Shift+E", Cmd::Sidebar, self.state.sidebar);
    }

    pub(super) fn fill_tabs_menu(&self, menu: HMENU, item: Items) {
        item(menu, "Search tabs…\tCtrl+Shift+A", Cmd::TabSearch, false);
        if self.partner().is_some() {
            item(menu, "End split view", Cmd::Unsplit, false);
        } else {
            item(menu, "Split view with a new tab", Cmd::Split(self.tabs[self.active].id), false);
        }
        item(menu, "Tabs on the left", Cmd::VerticalTabs, self.state.vertical_tabs);
        sub(menu, "Workspaces", |m| self.fill_workspaces(m, item));
    }

    pub(super) fn fill_page(&self, menu: HMENU, item: Items) {
        let t = &self.tabs[self.active];
        item(menu, "Reading view\tF9", Cmd::Reader, t.reading);
        item(menu, "Pop out the video", Cmd::PopOut, false);
        item(menu, "Screenshot\tCtrl+Shift+S", Cmd::Screenshot(false), false);
        item(menu, "Screenshot of the whole page", Cmd::Screenshot(true), false);
        if !t.is_new() && !t.private && !address::is_own_page(&t.url) {
            item(menu, "Add to speed dial", Cmd::DialPage(t.id), self.state.dials.iter().any(|d| d.url == t.url));
        }
        line(menu);
        item(menu, "Make all sites dark", Cmd::DarkPages, self.state.dark_pages);
        if let Some(h) = address::host(&t.url).filter(|_| self.state.dark_pages && !t.private) {
            item(menu, "Except this one", Cmd::DarkHere, self.state.light_sites.contains(&h));
        }
    }

    pub(super) fn fill_look(&self, menu: HMENU, item: Items) {
        for (i, t) in ui::THEMES.iter().enumerate() {
            item(menu, t.name, Cmd::Theme(i), i == self.state.theme);
        }
        item(menu, "My own colour…", Cmd::Accent, self.state.accent.is_some());
        line(menu);
        item(menu, "Sidebar\tCtrl+Shift+E", Cmd::Sidebar, self.state.sidebar);
        sub(menu, "Add to the sidebar", |m| self.fill_side_apps(m, item));
        item(menu, "Speed dial on new tabs", Cmd::SpeedDial, self.state.speed_dial);
        item(menu, "Sounds", Cmd::Sounds, self.state.sounds);
    }

    pub(super) fn fill_limits(&self, menu: HMENU, item: Items) {
        let used = self.env.as_ref().map_or(0, |e| limits::memory(&tools::process_ids(e)) >> 20);
        note(menu, &format!("Web pages use {used} MB now"));
        let all = limits::total_memory() >> 20;
        sub(menu, "Memory", |m| {
            item(m, "No limit", Cmd::RamLimit(0), self.state.ram_limit == 0);
            for gb in [1u64, 2, 3, 4, 6, 8, 12, 16].into_iter().filter(|gb| gb * 1024 < all) {
                item(m, &format!("{gb} GB"), Cmd::RamLimit(gb * 1024), self.state.ram_limit == gb * 1024);
            }
            line(m);
            note(m, "Over the limit, the oldest idle tabs are unloaded. Tabs in use are not.");
        });
        sub(menu, "CPU", |m| {
            item(m, "No limit", Cmd::CpuLimit(0), self.state.cpu_limit == 0);
            for p in [10, 20, 30, 50, 75] {
                item(m, &format!("{p}% of this PC"), Cmd::CpuLimit(p), self.state.cpu_limit == p);
            }
        });
        sub(menu, "Network", |m| {
            item(m, "No limit", Cmd::NetLimit(0), self.state.net_limit == 0);
            for mbit in [1u64, 2, 5, 10, 25, 50, 100] {
                let kb = mbit * 1_000_000 / 8 / 1024;
                item(m, &format!("{mbit} Mbit/s"), Cmd::NetLimit(kb), self.state.net_limit == kb);
            }
        });
    }

    pub(super) fn fill_security(&self, menu: HMENU, item: Items) {
        sub(menu, "Block lists", |m| {
            for (i, e) in shields::EXTRAS.iter().enumerate() {
                item(m, e.name, Cmd::ExtraList(i), self.state.lists.iter().any(|l| l == e.url));
            }
            line(m);
            for (i, l) in self.state.lists.iter().enumerate().filter(|(_, l)| !shields::EXTRAS.iter().any(|e| e.url == **l)) {
                item(m, &format!("Remove {}", history::bare(l)), Cmd::RemoveList(i), false);
            }
            item(m, "Add a list by address…", Cmd::AddList, false);
            item(m, "Write my own rules…", Cmd::OwnRules, false);
        });
        item(menu, "Hide this PC from fingerprinting", Cmd::Disguise, self.state.disguise);
        item(menu, "Clear browsing data on exit", Cmd::ClearOnExit, self.state.clear_on_exit);
        item(menu, "Offer to save passwords", Cmd::OfferPasswords, self.state.offer_passwords);
    }

    /// Opens the settings at one of their sections.
    pub(super) fn open_section(&mut self, name: &str) {
        self.open_own_page(address::SETTINGS);
        unsafe { let _ = SetWindowTextW(self.find, w!("")); } // a search could hide it
        self.build_list();
        if let Some(i) = settings::SECTIONS.iter().position(|s| s.1 == name) {
            self.click(Hit::Section(i));
        }
    }

    pub(super) fn login_options(&mut self, i: usize, at: POINT) {
        self.pop_up(at, TPM_LEFTALIGN, |_, menu, item| {
            item(menu, "Copy the user name", Cmd::CopyUser(i), false);
            item(menu, "Copy the password (for 1 minute)", Cmd::CopyPassword(i), false);
            line(menu);
            item(menu, "Remove…", Cmd::RemovePassword(i), false);
        });
    }

    /// The rows of the pages for tabs and passwords: (heading, row, what it stands for).
    pub(super) fn own_rows(&self, page: &str, query: &str) -> Vec<(String, Row, Item)> {
        let name = |title: &str, url: &str| if title.is_empty() { history::bare(url).to_string() } else { title.to_string() };
        if page == address::PASSWORDS {
            return self.vault.all().iter().enumerate().filter(|(_, l)| history::matches(query, &l.origin, &l.user)).map(|(i, l)| {
                let user = if l.user.is_empty() { "No user name".into() } else { l.user.clone() };
                (site_name(&l.origin).into(), Row { glyph: "\u{E8D7}", title: user, detail: "••••••••".into(), ..Default::default() }, Item::Login(i))
            }).collect();
        }
        let mut open: Vec<&Tab> = self.tabs.iter().filter(|t| t.url != address::TABS && !t.unseen && !t.url.is_empty() && history::matches(query, &t.url, &title(t))).collect();
        open.sort_by_key(|t| (t.side.is_some(), t.workspace)); // stable, so the order of the strip is kept
        let mut rows: Vec<_> = open.into_iter().map(|t| {
            let heading = if t.side.is_some() { "Sidebar".into() } else if self.state.workspaces.len() > 1 { self.state.workspaces[t.workspace].clone() } else { "Open tabs".into() };
            let note = if t.live().is_some_and(Live::playing_audio) { "Playing" } else if t.private { "Private" } else { "" };
            (heading, Row { glyph: ui::GLOBE, icon: t.icon.clone(), title: title(t), detail: history::bare(&t.url).into(), note: note.into(), ..Default::default() }, Item::Tab(t.id))
        }).collect();
        rows.extend(self.closed.iter().enumerate().rev().filter(|(_, p)| history::matches(query, &p.url, &p.title)).map(|(i, p)|
            ("Closed".into(), Row { glyph: ui::CLOCK, title: name(&p.title, &p.url), detail: history::bare(&p.url).into(), ..Default::default() }, Item::Closed(i))));
        rows
    }

    /// Goes to a tab picked on the page that lists them, which has then done its job.
    pub(super) fn leave_list_for(&mut self, open: impl FnOnce(&mut Self)) {
        let list = self.tabs[self.active].id;
        open(self);
        if let Some(i) = self.index(list).filter(|&i| i != self.active && passing(&self.tabs[i].url)) {
            self.close_tab(i);
        }
    }

    // Commands

    pub(super) fn extra(&mut self, c: Cmd) {
        self.changed = true;
        match c {
            Cmd::Activate(id) => if let Some(i) = self.index(id) { self.activate(i) },
            Cmd::Close(id) => if let Some(i) = self.index(id) {
                self.sound(Sound::Close);
                self.ask_and_close(i);
            },
            Cmd::CloseOthers(id) => {
                let others: Vec<u32> = self.strip().into_iter().filter(|&i| !self.tabs[i].pinned).map(|i| self.tabs[i].id).filter(|o| *o != id).collect();
                let unsaved = self.unsaved(&others);
                if (others.len() > 1 || !unsaved.is_empty()) && !dialog::confirm(self.hwnd, "Close tabs", &format!("Close {}?{unsaved}", count(others.len(), "tab"))) {
                    return;
                }
                if let Some(i) = self.index(id) {
                    self.activate(i);
                }
                self.close_all(others);
            }
            Cmd::Duplicate(id) => if let Some(i) = self.index(id) {
                let t = &self.tabs[i];
                let (url, name, private, group, workspace) = (t.lasting_url().to_string(), t.title.clone(), t.private, t.group, t.workspace);
                let at = self.add_tab(url, name, private);
                let new = self.tabs[at].id;
                self.tabs[at].workspace = workspace;
                self.set_group(new, group);
                self.command(Cmd::Activate(new));
            },
            Cmd::Mute(id) => {
                self.fetch_permissions(); // for `may_call`
                self.with(id, |t| {
                t.muted = !t.muted;
                if let Some(l) = t.live() {
                    tools::mute(&l.view, t.muted);
                    // It may have been put to sleep only because nobody heard it.
                    if t.asleep && !t.muted {
                        l.wake();
                        t.asleep = false;
                        t.left_at = Instant::now();
                    }
                }
                });
            }
            Cmd::Split(id) => {
                let active = self.tabs[self.active].id;
                if id == active {
                    let at = self.add_tab(String::new(), String::new(), self.tabs[self.active].private);
                    let new = self.tabs[at].id;
                    self.set_group(new, self.tabs[self.active].group);
                    self.split = Some((active, new));
                    self.command(Cmd::Activate(new));
                } else {
                    self.split = Some((active, id));
                    self.activate(self.active);
                }
            }
            Cmd::Unsplit => {
                self.split = None;
                self.layout();
            }
            Cmd::NewGroup(id) => {
                let Some(name) = self.ask_name("New group", "Name of the group (may be empty):", "") else { return };
                let new = self.new_group(name);
                self.set_group(id, Some(new));
            }
            Cmd::JoinGroup(id, group) => self.set_group(id, Some(group)),
            Cmd::LeaveGroup(id) => {
                // To the end of its group first, so the rest stays together.
                let group = self.index(id).and_then(|i| self.tabs[i].group);
                if let (Some(i), Some(last)) = (self.index(id), self.tabs.iter().rposition(|t| t.group == group)) {
                    let active = self.tabs[self.active].id;
                    let t = self.tabs.remove(i);
                    self.tabs.insert(last, t);
                    self.active = self.index(active).unwrap_or(0);
                }
                self.set_group(id, None);
            }
            Cmd::Collapse(g) => if let Some(g) = self.state.groups.iter_mut().find(|o| o.id == g) { g.collapsed = !g.collapsed },
            Cmd::GroupColor(g, color) => if let Some(g) = self.state.groups.iter_mut().find(|o| o.id == g) { g.color = color },
            Cmd::RenameGroup(g) => if let Some(i) = self.state.groups.iter().position(|o| o.id == g) {
                if let Some(name) = self.ask_name("Rename group", "Name:", &self.state.groups[i].name) {
                    self.state.groups[i].name = name;
                }
            },
            Cmd::Ungroup(g) => {
                self.tabs.iter_mut().filter(|t| t.group == Some(g)).for_each(|t| t.group = None);
                self.arrange();
            }
            Cmd::CloseGroup(g) => {
                let all = self.in_group(g);
                if dialog::confirm(self.hwnd, "Close tabs", &format!("Close {}?{}", count(all.len(), "tab"), self.unsaved(&all))) {
                    self.close_all(all);
                }
            }
            Cmd::Workspace(w) => self.open_workspace(w),
            Cmd::NewWorkspace => if let Some(name) = self.ask_name("New workspace", "Name:", "").filter(|n| !n.is_empty()) {
                self.state.workspaces.push(name);
                self.open_workspace(self.state.workspaces.len() - 1);
            },
            Cmd::RenameWorkspace(w) => if let Some(old) = self.state.workspaces.get(w).cloned() {
                if let Some(name) = self.ask_name("Rename workspace", "Name:", &old).filter(|n| !n.is_empty()) {
                    self.state.workspaces[w] = name;
                }
            },
            Cmd::RemoveWorkspace(w) => {
                if self.state.workspaces.len() < 2 || w >= self.state.workspaces.len() {
                    return;
                }
                let text = format!("Remove the workspace “{}”? Its tabs move to the one next to it.", self.state.workspaces[w]);
                if dialog::confirm(self.hwnd, "Remove workspace", &text) {
                    self.state.workspaces.remove(w);
                    let moved = |n: usize| if n > w || n == w && w > 0 { n - 1 } else { n };
                    self.tabs.iter_mut().for_each(|t| t.workspace = moved(t.workspace));
                    self.closed.iter_mut().for_each(|p| p.workspace = moved(p.workspace));
                    self.last_in.clear();
                    self.activate(self.active);
                }
            }
            Cmd::MoveToWorkspace(id, w) => {
                // The group stays where it is.
                if self.index(id).is_some_and(|i| self.tabs[i].workspace != w) && w < self.state.workspaces.len() {
                    self.with(id, |t| t.group = None);
                    self.move_to_workspace(vec![id], w);
                }
            }
            Cmd::GroupToWorkspace(g, w) => if w < self.state.workspaces.len() {
                // Its closed tabs come back to where it is now.
                self.closed.iter_mut().filter(|p| p.group == Some(g)).for_each(|p| p.workspace = w);
                self.move_to_workspace(self.in_group(g), w);
            },
            Cmd::NewTabIn(g) => if let Some(w) = self.tabs.iter().find(|t| t.group == Some(g)).map(|t| t.workspace) {
                self.sound(Sound::Open);
                let at = self.add_tab(String::new(), String::new(), false);
                let id = self.tabs[at].id;
                self.tabs[at].workspace = w;
                self.state.groups.iter_mut().filter(|o| o.id == g).for_each(|o| o.collapsed = false);
                self.set_group(id, Some(g));
                self.command(Cmd::Activate(id));
            },
            Cmd::MoveTab(right) => {
                let strip: Vec<Spot> = self.spots().into_iter().filter(|s| s.here).collect();
                let folded: Vec<u32> = self.state.groups.iter().filter(|g| g.collapsed).map(|g| g.id).collect();
                if let Some((held, to)) = stepped(&strip, self.tabs[self.active].id, right, &folded) {
                    self.revealed.0 = u32::MAX; // a long column scrolls along
                    self.land(held, to);
                }
            }
            Cmd::CheckUpdate => if !matches!(self.update, Update::Checking | Update::Downloading(_)) {
                self.check_update(true);
            },
            Cmd::InstallUpdate => self.install_update(),
            Cmd::AutoUpdate => self.state.auto_update = !self.state.auto_update,
            Cmd::Pin(id) => self.pin(id, true),
            Cmd::Unpin(id) => self.pin(id, false),
            Cmd::Settings => self.open_own_page(address::SETTINGS),
            Cmd::Welcome => self.open_own_page(address::WELCOME),
            Cmd::UpdatePage => {
                self.command(Cmd::CheckUpdate);
                self.open_section(settings::UPDATES);
            }
            Cmd::Addons | Cmd::AddonsPage | Cmd::ChromeStore | Cmd::OperaStore | Cmd::UseAddon(_) | Cmd::AddonPanel(_) | Cmd::SwitchAddon(_) | Cmd::PinAddon(_) | Cmd::AddonSettings(_)
                | Cmd::AddonRights(_) | Cmd::RemoveAddon(_) | Cmd::UpdateAddon(_) | Cmd::NewTabPage(_) => self.addon_command(c),
            Cmd::RestoreTabs => self.state.restore_tabs = !self.state.restore_tabs,
            Cmd::BlockAds => {
                self.state.block_ads = !self.state.block_ads;
                self.shields.all_off.set(!self.state.block_ads);
                self.reload_page();
            }
            Cmd::BlockPopUps => {
                self.state.block_popups = !self.state.block_popups;
                self.guard.block_popups.set(self.state.block_popups);
            }
            Cmd::Detours => {
                self.state.skip_detours = !self.state.skip_detours;
                self.guard.detours.set(self.state.skip_detours);
            }
            Cmd::ForgetHere => self.forget_here(),
            Cmd::KeepSite(n) => if let Some(s) = self.state.forget_sites.iter().nth(n).cloned() {
                self.keep_site(&s);
            },
            Cmd::PopUpsHere => if let Some(h) = self.site() {
                // For a private tab only until Drakonyx closes, like its other exceptions.
                let allow = !self.guard.popup_sites.borrow().contains(&h);
                if allow { self.guard.popup_sites.borrow_mut().insert(h.clone()); } else { self.guard.popup_sites.borrow_mut().remove(&h); }
                if !self.tabs[self.active].private {
                    if allow { self.state.popup_sites.insert(h); } else { self.state.popup_sites.remove(&h); }
                }
            },
            Cmd::Autoplay(rule) => {
                self.state.autoplay = rule;
                self.guard.autoplay.set(rule); // for pages opened from now on
            }
            Cmd::AutoplayHere => if let Some(h) = self.site() {
                let allow = !self.guard.autoplay_sites.borrow().contains(&h);
                if allow { self.guard.autoplay_sites.borrow_mut().insert(h.clone()); } else { self.guard.autoplay_sites.borrow_mut().remove(&h); }
                if !self.tabs[self.active].private {
                    if allow { self.state.autoplay_sites.insert(h); } else { self.state.autoplay_sites.remove(&h); }
                }
                let t = &self.tabs[self.active];
                if let Some(l) = t.live() {
                    web::reload_with_rules(l, &t.shared, &self.shields, &self.guard);
                }
            },
            Cmd::StrictTracking(strict) => {
                self.state.strict_tracking = strict;
                for l in self.tabs.iter().filter_map(Tab::live) { // private tabs have a profile of their own
                    let _ = l.protect(strict);
                }
            }
            Cmd::OpenPopUp(n) => {
                let t = &self.tabs[self.active];
                let url = t.shared.popups.borrow().get(n).cloned();
                if let Some(url) = url.filter(|u| address::host(u).is_some()) {
                    self.shields.pass(&url); // it may have been refused as an ad
                    let at = self.add_tab(url, String::new(), t.private);
                    self.activate(at);
                }
            }
            Cmd::ForgetPopUpSite(n) => if let Some(h) = self.state.popup_sites.iter().nth(n).cloned() {
                self.state.popup_sites.remove(&h);
                self.guard.popup_sites.borrow_mut().remove(&h);
            },
            Cmd::ShieldsBackOn(n) => if let Some(h) = self.state.shields_off.iter().nth(n).cloned() {
                self.state.shields_off.remove(&h);
                self.shields.off.borrow_mut().remove(&h);
            },
            Cmd::OpenDownloads => {
                let dir = self.state.download_dir.as_ref().filter(|d| d.is_dir()).map_or(HSTRING::from("shell:Downloads"), |d| HSTRING::from(d.as_path()));
                unsafe { ShellExecuteW(Some(self.hwnd), w!("open"), &dir, None, None, SW_SHOWNORMAL); }
            }
            Cmd::AskWhere => self.state.ask_where = !self.state.ask_where,
            Cmd::DownloadFolder => if let Some(dir) = dialog::folder(self.hwnd, "Where should downloads go?", self.state.download_dir.as_deref()) {
                self.state.download_dir = Some(dir);
                self.state.save_dir = None;
                self.check_downloads();
            },
            Cmd::Certificate => self.ask_certificate(),
            Cmd::ReportSite => self.report_site(),
            Cmd::CopyLink => {
                let url = self.tabs[self.active].url.clone();
                if address::host(&url).is_some() {
                    self.copy(&url, false);
                }
            }
            Cmd::Find | Cmd::SaveAs | Cmd::DevTools | Cmd::Zoom(_) => {
                let Some(l) = self.tabs[self.active].live() else { return };
                match c {
                    Cmd::Find => {
                        unsafe { let _ = l.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC); }
                        l.find(""); // opens the engine's find bar
                    }
                    Cmd::SaveAs => l.save_as(),
                    Cmd::DevTools => l.dev_tools(),
                    Cmd::Zoom(by) => l.set_zoom(next_zoom(l.zoom(), by)),
                    _ => {}
                }
            }
            Cmd::TabSearch => self.open_own_page(address::TABS),
            Cmd::VerticalTabs => {
                self.state.vertical_tabs = !self.state.vertical_tabs;
                self.layout();
            }
            Cmd::Sidebar => {
                self.state.sidebar = !self.state.sidebar;
                if !self.state.sidebar && self.side_open.is_some() {
                    self.command(Cmd::PanelClose);
                }
                self.layout();
            }
            Cmd::AddSideApp(i) => if let Some((name, url)) = SIDE_APPS.get(i) {
                self.add_side_app(name.to_string(), url.to_string());
            },
            Cmd::AddOtherSideApp => if let Some(url) = self.ask_address("Add to the sidebar") {
                self.add_side_app(address::host(&url).unwrap_or_default().trim_start_matches("www.").into(), url);
            },
            Cmd::RemoveSideApp(i) => if i < self.state.side_apps.len() {
                let a = self.state.side_apps.remove(i);
                if self.side_open.and_then(|s| self.index(s)).is_some_and(|t| self.tabs[t].side.as_ref() == Some(&a.url)) {
                    self.command(Cmd::PanelClose);
                }
                if let Some(t) = self.tabs.iter().position(|t| t.side.as_ref() == Some(&a.url)) {
                    self.close_tab(t);
                }
            },
            Cmd::OpenSideApp(i) => if let Some(a) = self.state.side_apps.get(i).cloned() {
                match self.tabs.iter().find(|t| t.side.as_ref() == Some(&a.url)).map(|t| t.id) {
                    Some(id) if self.side_open == Some(id) => self.command(Cmd::PanelClose),
                    Some(id) => self.open_panel(id),
                    None => {
                        let at = self.add_tab(a.url.clone(), a.name, false);
                        self.tabs[at].side = Some(a.url);
                        self.open_panel(self.tabs[at].id);
                    }
                }
            },
            Cmd::PanelReload => if let Some(i) = self.side_open.and_then(|s| self.index(s)) {
                self.drop_questions(self.tabs[i].id);
                match self.tabs[i].live() {
                    Some(l) => unsafe { let _ = l.view.Reload(); },
                    None => self.load(i),
                }
            },
            Cmd::PanelOut => if let Some(i) = self.side_open.and_then(|s| self.index(s)) {
                let (url, name) = (self.tabs[i].lasting_url().to_string(), self.tabs[i].title.clone());
                self.command(Cmd::PanelClose);
                let at = self.add_tab(url, name, false);
                self.activate(at);
            },
            Cmd::PanelClose => {
                let last = self.side_open.take().and_then(|s| self.index(s));
                match last.filter(|&i| self.tabs[i].shared.panel.borrow().is_some()) {
                    Some(i) => self.close_tab(i),
                    None => self.layout(),
                }
                self.focus_page();
            }
            Cmd::SpeedDial => self.state.speed_dial = !self.state.speed_dial,
            Cmd::DialPage(id) => if let Some(i) = self.index(id) {
                let t = &self.tabs[i];
                let page = Page { title: title(t), url: t.lasting_url().into(), ..Default::default() };
                let from = t.icon_from.clone();
                let before = self.state.dials.len();
                self.state.dials.retain(|d| d.url != page.url);
                if self.state.dials.len() == before {
                    self.state.dials.push(page);
                    self.icons.visited(&from.0, &from.1, &self.kept_icons());
                }
            },
            Cmd::AddDial => if let Some(url) = self.ask_address("Add to speed dial") {
                let name = address::host(&url).unwrap_or_default().trim_start_matches("www.").to_string();
                self.state.dials.push(Page { title: name, url, ..Default::default() });
            },
            Cmd::RenameDial(i) => if let Some(old) = self.state.dials.get(i).map(|d| d.title.clone()) {
                if let Some(name) = self.ask_name("Rename", "Name:", &old).filter(|n| !n.is_empty()) {
                    self.state.dials[i].title = name;
                }
            },
            Cmd::RemoveDial(i) => if i < self.state.dials.len() { self.state.dials.remove(i); },
            Cmd::OpenDial { index, background } => if let Some(url) = self.state.dials.get(index).map(|d| d.url.clone()) {
                if background {
                    let at = self.add_tab(url, String::new(), self.tabs[self.active].private);
                    self.load(at);
                } else {
                    self.go(url);
                }
            },
            Cmd::Theme(i) => {
                (self.state.theme, self.state.accent) = (i, None);
                self.apply_theme();
            }
            Cmd::Accent => {
                let now = self.state.accent.map_or(String::new(), |c| format!("#{c:06x}"));
                if let Some(text) = dialog::ask(self.hwnd, "My own colour", "A colour such as #ff7a3d, or nothing for the theme's own:", &now, false) {
                    let color = ui::parse_color(&text);
                    if color.is_none() && !text.is_empty() {
                        return alert("That isn't a colour Drakonyx knows. Use a form such as #ff7a3d.");
                    }
                    self.state.accent = color;
                    self.apply_theme();
                }
            }
            Cmd::Sounds => {
                self.state.sounds = !self.state.sounds;
                self.sound(Sound::Open);
            }
            Cmd::RamLimit(mb) => self.state.ram_limit = mb,
            Cmd::CpuLimit(p) => {
                self.state.cpu_limit = p;
                self.apply_limits();
                self.keep_limits();
            }
            Cmd::NetLimit(kb) => self.set_net_limit(kb),
            Cmd::DarkPages => {
                self.state.dark_pages = !self.state.dark_pages;
                for t in [false, true] { // private tabs have settings of their own
                    if let Some(l) = self.tabs.iter().filter(|o| o.private == t).find_map(Tab::live) {
                        tools::prefers_dark(&l.view, self.state.dark_pages);
                    }
                }
                (0..self.tabs.len()).for_each(|i| { self.apply_dark(i); self.apply_canvas(i); });
            }
            Cmd::DarkHere => if let Some(h) = address::host(&self.tabs[self.active].url) {
                if !self.state.light_sites.remove(&h) {
                    self.state.light_sites.insert(h);
                }
                (0..self.tabs.len()).for_each(|i| { self.apply_dark(i); self.apply_canvas(i); });
            },
            Cmd::Reader if self.tabs[self.active].reading => if let Some(l) = self.tabs[self.active].live() {
                unsafe { let _ = l.view.Reload(); }
            },
            Cmd::Reader => {
                let t = &self.tabs[self.active];
                if let Some(l) = t.live() {
                    let id = t.id;
                    tools::read(&l.view, true, move |ok| post(if ok { Ev::Reading(id) } else { Ev::Tell("Drakonyx didn't find an article on this page.") }));
                }
            }
            Cmd::PopOut => if let Some(l) = self.tabs[self.active].live() {
                let id = self.tabs[self.active].id;
                tools::pop_out(&l.view, move |out| post(match out { Some(out) => Ev::PoppedOut(id, out), None => Ev::Tell("There is no video on this page that can be popped out.") }));
            },
            Cmd::Screenshot(whole) => if let Some(l) = self.tabs[self.active].live() {
                let name = title(&self.tabs[self.active]);
                tools::screenshot(&l.view, whole, move |png| post(Ev::Picture { title: name.clone(), png }));
            },
            Cmd::Passwords => self.open_own_page(address::PASSWORDS),
            Cmd::ImportPasswords => self.import_passwords(),
            Cmd::OfferPasswords => {
                self.state.offer_passwords = !self.state.offer_passwords;
                self.guard.logins.set(self.state.offer_passwords); // for tabs opened from now on
            }
            Cmd::Fill(n) => self.fill(n),
            Cmd::CopyUser(i) => if let Some(l) = self.vault.all().get(i).cloned() { self.copy(&l.user, false) },
            Cmd::CopyPassword(i) => if let Some(l) = self.vault.all().get(i).cloned() { self.copy(&l.pass, true) },
            Cmd::RemovePassword(i) => if let Some(l) = self.vault.all().get(i).cloned() {
                if dialog::confirm(self.hwnd, "Remove password", &format!("Remove the password of “{}” on {}?\n\nThis can't be undone.", l.user, site_name(&l.origin))) {
                    self.vault.remove(&l.origin, &l.user);
                    self.passwords_changed();
                }
            },
            Cmd::ExtraList(i) => if let Some(e) = shields::EXTRAS.get(i) {
                let before = self.state.lists.len();
                self.state.lists.retain(|l| l != e.url);
                if self.state.lists.len() == before {
                    self.state.lists.push(e.url.into());
                }
                self.reload_filters();
            },
            Cmd::AddList => {
                let Some(text) = dialog::ask(self.hwnd, "Add a block list", "Address of the list. Only add lists from people you trust:", "", false).filter(|t| !t.is_empty()) else { return };
                match shields::valid_list_url(&text) {
                    Some(url) => if !self.state.lists.contains(&url) {
                        self.state.lists.push(url);
                        self.reload_filters();
                    },
                    None => alert("The address of a list has to start with https://"),
                }
            }
            Cmd::RemoveList(i) => if i < self.state.lists.len() {
                self.state.lists.remove(i);
                self.reload_filters();
            },
            Cmd::OwnRules => match shields::make_rules_file(&self.dir) {
                Ok(file) => unsafe {
                    ShellExecuteW(Some(self.hwnd), w!("open"), w!("notepad.exe"), &HSTRING::from(format!("\"{}\"", file.display())), None, SW_SHOWNORMAL);
                },
                Err(e) => alert(&format!("The file could not be made.\n\n{e}")),
            },
            Cmd::Disguise => {
                self.state.disguise = !self.state.disguise;
                self.guard.disguise.set(self.state.disguise);
                if self.state.disguise {
                    alert("Websites now get slightly changed answers about your graphics, sound and hardware, which makes this PC harder to recognise.\n\n\
                        It counts for pages you open from now on. If a site misbehaves, turn the shield off for it.");
                }
            }
            Cmd::ClearOnExit => {
                if !self.state.clear_on_exit && !dialog::confirm(self.hwnd, "Clear browsing data on exit",
                    "Every time you close Drakonyx, delete cookies, site data, cached files and history?\n\nYou will have to sign in to websites again each time. Bookmarks, passwords and open tabs are kept.") {
                    return;
                }
                self.state.clear_on_exit = !self.state.clear_on_exit;
            }
            _ => {}
        }
    }

    /// What to add to the question whether to close several tabs.
    fn unsaved(&self, ids: &[u32]) -> &'static str {
        if self.tabs.iter().any(|t| ids.contains(&t.id) && t.live().is_some() && t.shared.typed.get()) { "\n\nYou typed something in at least one of them, which may not be saved." } else { "" }
    }

    fn close_all(&mut self, ids: Vec<u32>) {
        // One that stays becomes active first, or each neighbour would be loaded just before it closes.
        if ids.contains(&self.tabs[self.active].id) {
            let stays = self.strip().into_iter().find(|&i| !ids.contains(&self.tabs[i].id));
            let to = stays.unwrap_or_else(|| self.add_tab(String::new(), String::new(), false));
            self.activate(to);
        }
        for id in ids {
            if let Some(i) = self.index(id) {
                self.close_tab(i);
            }
        }
    }

    fn ask_address(&self, what: &str) -> Option<String> {
        let t = &self.tabs[self.active];
        let here = if t.private || t.is_new() || address::is_own_page(&t.url) { "" } else { &t.url };
        let text = dialog::ask(self.hwnd, what, "Address of the website:", here, false).filter(|t| !t.is_empty())?;
        let url = address::to_url(&text, "");
        if address::host(&url).is_none() {
            alert("That isn't the address of a website.");
            return None;
        }
        Some(url)
    }

    fn add_side_app(&mut self, name: String, url: String) {
        if !self.state.side_apps.iter().any(|a| a.url == url) {
            self.state.side_apps.push(SideApp { name, url });
        }
        self.state.sidebar = true;
        self.layout();
    }
}

/// Gives the last item of a menu a picture, which `track_menu` cleans up.
pub(super) fn picture(menu: HMENU, glyph: &str) {
    let dpi = VIEW.with_borrow(|v| v.as_ref().map_or(96, |v| v.dpi));
    if let Some(bitmap) = crate::glyphs::bitmap(glyph, 16 * dpi as i32 / 96, ui::text()) {
        set_picture(menu, bitmap);
    }
}
pub(super) fn set_picture(menu: HMENU, bitmap: HBITMAP) {
    let info = MENUITEMINFOW { cbSize: size_of::<MENUITEMINFOW>() as u32, fMask: MIIM_BITMAP, hbmpItem: bitmap, ..Default::default() };
    unsafe { let _ = SetMenuItemInfoW(menu, (GetMenuItemCount(Some(menu)) - 1).max(0) as u32, true, &info); }
    MENU_PICTURES.with_borrow_mut(|m| m.push(bitmap));
}

/// The steps other browsers have. 0 goes back to normal.
fn next_zoom(now: f64, by: i32) -> f64 {
    const STEPS: [f64; 17] = [0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0];
    match by {
        0 => 1.0,
        1 => STEPS.into_iter().find(|s| *s > now + 0.005).unwrap_or(5.0),
        _ => STEPS.into_iter().rev().find(|s| *s < now - 0.005).unwrap_or(0.25),
    }
}

/// What the strip calls a tab.
pub(super) fn title(t: &Tab) -> String {
    match (t.title.is_empty(), t.url.as_str()) {
        (false, _) => t.title.clone(),
        (_, address::HISTORY) => "History".into(),
        (_, address::BOOKMARKS) => "Bookmarks".into(),
        (_, address::PERMISSIONS) => "Site permissions".into(),
        (_, address::TABS) => "Search tabs".into(),
        (_, address::PASSWORDS) => "Passwords".into(),
        (_, address::SETTINGS) => "Settings".into(),
        (_, address::WELCOME) => "Welcome".into(),
        (_, "") => if t.private { "Private tab" } else { "New tab" }.into(),
        _ if t.is_new() => "New tab".into(),
        _ => t.url.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_goes_in_steps() {
        assert_eq!(next_zoom(1.0, 1), 1.1);
        assert_eq!(next_zoom(1.0, -1), 0.9);
        assert_eq!(next_zoom(1.37, -1), 1.25);
        assert_eq!(next_zoom(1.1000000001, 1), 1.25);
        assert_eq!(next_zoom(5.0, 1), 5.0);
        assert_eq!(next_zoom(3.0, 0), 1.0);
    }

    #[test]
    fn groups_stay_together() {
        assert_eq!(arranged(&[None, Some(1), None, Some(2), Some(1), None, Some(2)]), [0, 1, 4, 2, 3, 6, 5]);
        assert_eq!(arranged(&[None, None]), [0, 1]);
    }

    /// "p" is pinned, digits are groups, "." has none, and "x" is in another workspace. The ids count from 1.
    fn row(text: &str) -> Vec<Spot> {
        text.chars().zip(1..).map(|(c, id)| Spot { id, group: c.to_digit(10), pinned: c == 'p', here: c != 'x' }).collect()
    }
    /// The ids, and the same letters.
    fn shown(all: &[Spot]) -> (Vec<u32>, String) {
        let letter = |s: &Spot| if !s.here { 'x' } else if s.pinned { 'p' } else { s.group.map_or('.', |g| char::from_digit(g, 10).unwrap()) };
        (all.iter().map(|s| s.id).collect(), all.iter().map(letter).collect())
    }
    fn slot(before: u32, group: u32, pinned: bool) -> Landing {
        Landing::Slot { before: Some(before).filter(|b| *b > 0), group: Some(group).filter(|g| *g > 0), pinned }
    }
    #[track_caller]
    fn check(from: &str, held: Held, to: Landing, ids: &[u32], after: &str) {
        let got = moved(&row(from), held, to, 9).map(|a| shown(&a));
        assert_eq!(got, (!ids.is_empty()).then(|| (ids.to_vec(), after.to_string())));
    }

    #[test]
    fn dragged_tabs_land() {
        use Held::*;
        check("....", Tab(1), slot(4, 0, false), &[2, 3, 1, 4], "....");
        check("....", Tab(2), slot(0, 0, false), &[1, 3, 4, 2], "....");
        check(".x.x.", Tab(5), slot(1, 0, false), &[5, 2, 1, 4, 3], ".x.x.");
        // Where it is already, or about something that is gone.
        check("....", Tab(2), slot(3, 0, false), &[], "");
        check("....", Tab(2), slot(2, 0, false), &[], "");
        check("....", Tab(4), slot(0, 0, false), &[], "");
        check(".x..", Tab(2), slot(1, 0, false), &[], "");
        check(".x..", Tab(1), slot(2, 0, false), &[], "");
        check("....", Tab(8), slot(1, 0, false), &[], "");
        check("....", Tab(1), slot(8, 0, false), &[], "");
        check("....", Tab(1), slot(3, 5, false), &[], "");
        // Into, within and out of a group.
        check(".11.", Tab(4), slot(3, 1, false), &[1, 2, 4, 3], ".111");
        check(".11.", Tab(1), slot(2, 1, false), &[1, 2, 3, 4], "111.");
        check(".11.", Tab(3), slot(2, 1, false), &[1, 3, 2, 4], ".11.");
        check(".11.", Tab(3), slot(4, 0, false), &[1, 2, 3, 4], ".1..");
        check(".11.", Tab(1), slot(3, 0, false), &[2, 3, 1, 4], "11..");
        check("..11", Tab(1), slot(2, 1, false), &[2, 1, 3, 4], ".111");
        check(".1.", Tab(2), slot(1, 1, false), &[2, 1, 3], "1..");
        // To and from the pinned ones.
        check("pp1.", Tab(3), slot(2, 1, true), &[1, 3, 2, 4], "ppp.");
        check("pp..", Tab(4), slot(0, 0, true), &[1, 2, 4, 3], "ppp.");
        check("pp..", Tab(1), slot(0, 0, false), &[2, 3, 4, 1], "p...");
        check("pp..", Tab(4), slot(1, 0, false), &[1, 2, 4, 3], "pp..");
    }

    #[test]
    fn tabs_land_on_others() {
        use {Held::*, Landing::Onto};
        check("....", Tab(1), Onto(3), &[2, 3, 1, 4], ".99.");
        check("....", Tab(3), Onto(2), &[1, 2, 3, 4], ".99.");
        check(".11.", Tab(4), Onto(2), &[1, 2, 4, 3], ".111");
        check("p...", Tab(1), Onto(3), &[2, 3, 1, 4], ".99.");
        for (held, onto) in [(Tab(1), 1), (Tab(3), 1), (Tab(3), 4), (Tab(3), 7), (Group(1), 3)] {
            check("p1.x", held, Onto(onto), &[], "");
        }
    }

    #[test]
    fn dragged_groups_land() {
        use Held::*;
        check("p.11.22", Group(1), slot(0, 0, false), &[1, 2, 5, 6, 7, 3, 4], "p..2211");
        check("p.11.22", Group(1), slot(1, 0, false), &[1, 3, 4, 2, 5, 6, 7], "p11..22");
        check("p.11.22", Group(1), slot(7, 0, false), &[1, 2, 5, 6, 7, 3, 4], "p..2211");
        check("p.11.22", Group(2), slot(2, 1, true), &[1, 6, 7, 2, 3, 4, 5], "p22.11.");
        check("1x1.", Group(1), slot(0, 0, false), &[4, 2, 1, 3], ".x11");
        for to in [3, 4, 5, 9] {
            check("p.11.22", Group(1), slot(to, 0, false), &[], "");
        }
        check("p.11.22", Group(3), slot(1, 0, false), &[], "");
    }

    #[test]
    fn tabs_step() {
        // The letters after each step of the tab and its place, until it stops.
        let walk = |mut all: Vec<Spot>, id: u32, right: bool, folded: &[u32]| {
            let mut seen = vec![];
            while let Some((held, to)) = stepped(&all, id, right, folded) {
                all = moved(&all, held, to, 9).expect("a step changes something");
                let (ids, letters) = shown(&all);
                seen.push(format!("{letters} {}", ids.iter().position(|i| *i == id).unwrap()));
                assert!(seen.len() < 20);
            }
            (all, seen)
        };
        let (end, seen) = walk(row("p.11."), 2, true, &[]);
        assert_eq!(seen, ["p111. 1", "p111. 2", "p111. 3", "p11.. 3", "p11.. 4"]);
        let (back, seen) = walk(end, 2, false, &[]);
        assert_eq!((back, seen.len()), (row("p.11."), 5));
        assert_eq!(walk(row(".11."), 1, true, &[1]).1, ["11.. 2", "11.. 3"]);
        assert_eq!(walk(row(".11."), 4, false, &[1]).1, ["..11 1", "..11 0"]);
        // Out of a folded group at once, wherever in it.
        assert_eq!(walk(row(".1111."), 3, true, &[1]).1, [".111.. 4", ".111.. 5"]);
        for id in [2, 3, 5] {
            assert_eq!(walk(row(".1111."), id, false, &[1]).1, ["..111. 1", "..111. 0"]);
        }
        // The last tab of the row leaves its group first, and one alone takes the group along.
        assert_eq!(walk(row(".11"), 3, true, &[]).1, [".1. 2"]);
        assert_eq!(walk(row("p11"), 2, false, &[]).1, ["p.1 1"]);
        assert_eq!(walk(row("1.22"), 1, true, &[]).1, [".122 1", ".221 3"]);
        // Pinned tabs stay among themselves.
        assert_eq!(walk(row("ppp."), 1, true, &[]).1, ["ppp. 1", "ppp. 2"]);
        assert_eq!(stepped(&row("pp.."), 3, false, &[]), None);
    }

    #[test]
    fn no_drag_loses_or_scatters_tabs() {
        let mut seed = 7u64;
        let mut random = move |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as u32
        };
        for _ in 0..500 {
            let mut all = row("ppp..11.222.4.33");
            // Tabs of other workspaces, with groups and pins of their own, in between.
            for id in 50..58 {
                let at = random(all.len() as u32 + 1) as usize;
                all.insert(at, Spot { id, group: (id % 3 == 0).then_some(70), pinned: id % 3 == 1, here: false });
            }
            for n in 0..40 {
                let id = |r: u32| if r < 17 { r } else { r + 33 };
                let held = if random(4) == 0 { Held::Group(random(6)) } else { Held::Tab(id(random(26))) };
                let before = Some(id(random(26))).filter(|b| *b > 0);
                let to = match random(4) {
                    0 => Landing::Onto(before.unwrap_or(1)),
                    _ => Landing::Slot { before, group: Some(random(7)).filter(|g| *g > 0), pinned: random(4) == 0 },
                };
                let step = random(3) == 0;
                let here: Vec<Spot> = all.iter().filter(|s| s.here).copied().collect();
                let (held, to) = if step { stepped(&here, here[random(16) as usize].id, random(2) == 0, &[2]).unwrap_or((held, to)) } else { (held, to) };
                let Some(new) = moved(&all, held, to, 100 + n) else { continue };
                assert_ne!(new, all);
                let ids = |all: &[Spot]| { let mut ids: Vec<u32> = all.iter().map(|s| s.id).collect(); ids.sort(); ids };
                assert_eq!(ids(&new), ids(&all));
                // The others are exactly where they were.
                assert!(new.iter().zip(&all).all(|(n, o)| n.here == o.here && (n.here || n == o)));
                let strip: Vec<Spot> = new.iter().filter(|s| s.here).copied().collect();
                assert!(strip.is_sorted_by_key(|s| !s.pinned) && strip.iter().all(|s| !s.pinned || s.group.is_none()), "{held:?} {to:?} {strip:?}");
                let order = arranged(&strip.iter().map(|s| s.group).collect::<Vec<_>>());
                assert!(order.is_sorted(), "{held:?} {to:?} {strip:?}");
                // Only what was held moves; the rest keeps its order.
                let still = |all: &[Spot]| -> Vec<u32> {
                    all.iter().filter(|s| s.here && match held { Held::Tab(id) => s.id != id, Held::Group(g) => s.group != Some(g) }).map(|s| s.id).collect()
                };
                assert_eq!(still(&new), still(&all));
                all = new;
            }
        }
    }

    #[test]
    fn new_groups_get_a_free_color() {
        let colors: Vec<u32> = ui::GROUP_COLORS.iter().map(|c| c.1).collect();
        assert_eq!(free_color(&[]), colors[0]);
        assert_eq!(free_color(&[colors[0], colors[2]]), colors[1]);
        assert_eq!(free_color(&[&colors[..], &colors[..1]].concat()), colors[1]);
    }
}
