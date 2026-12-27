//! Forgetting chosen sites when they close. `crate::forget` decides what belongs to them.

use super::*;
use forget::Due;

pub(super) const TIMER: usize = 78;
/// How long a page gets to go away, and the deleting to finish.
const LEAVE: Duration = Duration::from_millis(1500);
const DELETE: Duration = Duration::from_secs(6);

/// Sites being forgotten: with the page that showed them, once that is blank and can't store anything more, or with any other.
pub(super) struct Going { n: u32, page: Option<(u32, Live)>, due: Due, begun: bool, since: Instant }

impl Going {
    pub(super) fn page(&self) -> Option<&Live> {
        self.page.as_ref().map(|p| &p.1)
    }

    pub(super) fn take_page(&mut self) -> Option<Live> {
        self.page.take().map(|p| p.1)
    }

    pub(super) fn is_waiting(&self, id: u32) -> bool {
        !self.begun && self.page.as_ref().is_some_and(|p| p.0 == id)
    }
}

/// Everything a tab has shown, or will show once it is loaded. Private tabs have nothing to forget.
fn been(t: &Tab) -> BTreeSet<String> {
    if t.private { return BTreeSet::new() }
    let own = detour::site_of(&t.url);
    let frames = t.shared.frame_hosts().into_iter().filter(|h| own.as_ref() == Some(&detour::site(h))).map(|h| format!("https://{h}"));
    t.been.iter().cloned().chain(frames).chain([t.url.as_str(), t.lasting_url()].into_iter().chain(t.past.iter().chain(&t.future).map(String::as_str)).filter_map(address::origin)).collect()
}

impl App {
    pub(super) fn fill_forget(&self, menu: HMENU, item: &mut dyn FnMut(HMENU, &str, Cmd, bool)) {
        let t = &self.tabs[self.active];
        if let Some(s) = detour::site_of(&t.url).filter(|_| !t.private) {
            item(menu, &format!("Forget {s} when I close it"), Cmd::ForgetHere, self.state.forget_sites.contains(&s));
        }
    }

    pub(super) fn forget_here(&mut self) {
        let t = &self.tabs[self.active];
        let Some(s) = detour::site_of(&t.url).filter(|_| !t.private) else { return };
        if self.state.forget_sites.contains(&s) {
            return self.keep_site(&s);
        }
        let shared = security::signs_in_elsewhere(&s);
        if self.state.forget_sites.is_empty() || shared {
            let more = if shared { format!("\n\nMany people sign in to other websites and apps with {s}. You may be signed out of those too.") } else { String::new() };
            if !dialog::confirm(self.hwnd, "Forget this site", &format!("When you close the last tab of {s}, or close Drakonyx, its cookies, stored data and history are deleted. \
                You will be signed out there.\n\nThis counts for every address that ends in {s}. Other sites keep their data. Saved copies of its pictures and files stay until you clear all browsing data.{more}")) {
                return;
            }
        }
        self.state.forget_sites.insert(s);
        self.save();
    }

    pub(super) fn keep_site(&mut self, s: &str) {
        self.state.forget_sites.remove(s);
        self.state.forget_pending.remove(s);
    }

    /// Remembers where a tab has been, for when it closes.
    pub(super) fn note_site(&mut self, id: u32, url: &str) {
        let Some(origin) = address::origin(url) else { return };
        if self.tabs.iter().any(|t| t.id == id && !t.private) {
            // In use again: what is left of last time goes when it closes, not under the user's hands.
            if let Some(s) = detour::site_of(url).filter(|s| self.state.forget_pending.contains_key(s) && !self.going.iter().any(|g| g.due.contains_key(s))) {
                self.state.forget_pending.remove(&s);
            }
            self.with(id, |t| { t.been.insert(origin); });
        }
    }

    /// Frames of the same site can have stored something under addresses of their own.
    pub(super) fn note_frames(&mut self, id: u32) {
        self.with(id, |t| if let Some(s) = detour::site_of(&t.url).filter(|_| !t.private) {
            t.been.extend(t.shared.frame_hosts().into_iter().filter(|h| detour::site(h) == s).map(|h| format!("https://{h}")));
        });
    }

    /// The chosen sites that were open in this tab, which has just closed, and nowhere else.
    pub(super) fn closed_with(&self, t: &Tab) -> BTreeSet<String> {
        if self.state.forget_sites.is_empty() { return BTreeSet::new() }
        forget::closed(&self.state.forget_sites, &been(t), &self.tabs.iter().map(been).collect::<Vec<_>>())
    }

    pub(super) fn forget(&mut self, sites: BTreeSet<String>, t: &Tab, content: Content) {
        self.mark(&sites, been(t));
        let due = self.state.forget_pending.iter().filter(|p| sites.contains(p.0)).map(|p| (p.0.clone(), p.1.clone())).collect();
        self.history.save(&self.dir);
        self.save(); // so that it is done even if Drakonyx is ended now
        self.delete(due, if let Content::Live(l) = content { Some((t.id, l)) } else { None });
    }

    /// Forgets what Drakonyx itself knows about these sites, and notes that the engine still has to.
    fn mark(&mut self, sites: &BTreeSet<String>, origins: BTreeSet<String>) {
        let of = |url: &str| detour::site_of(url).filter(|s| sites.contains(s));
        for s in sites {
            self.state.forget_pending.entry(s.clone()).or_default();
        }
        let pages = self.history.pages.iter().filter_map(|p| address::origin(&p.url));
        for o in origins.into_iter().chain(pages) {
            if let Some(known) = of(&o).and_then(|s| self.state.forget_pending.get_mut(&s)) {
                known.insert(o);
            }
        }
        let before = self.history.pages.len();
        self.history.pages.retain(|p| of(&p.url).is_none());
        self.history.changed |= self.history.pages.len() < before;
        self.closed.retain(|p| of(&p.url).is_none());
        self.cookies.retain(|c| !forget::takes(&self.state.forget_pending, c));
        for t in &mut self.tabs {
            t.packed.take_if(|p| of(&p.origin).is_some());
            t.giving.take_if(|p| of(&p.origin).is_some());
            t.shared.passed.borrow_mut().take_if(|u| of(u).is_some()); // not into the history after all
        }
        self.changed = true;
        self.list_version += 1;
    }

    fn delete(&mut self, mut due: Due, page: Option<(u32, Live)>) {
        due.retain(|s, _| self.state.forget_sites.contains(s)); // whatever else happened, never another site
        self.goings += 1;
        let n = self.goings;
        match &page {
            Some((_, l)) => {
                tools::mute(&l.view, true);
                unsafe {
                    let _ = l.controller.SetIsVisible(false);
                    let _ = l.view.Stop();
                }
                l.wake();
                l.navigate("about:blank"); // `blanked` continues
            }
            None => {
                // Without any page it waits for the next one, which opens only after it: see `forget_first`.
                let pages = || self.tabs.iter().filter(|t| !t.private && t.live().is_some());
                let Some(l) = pages().find(|t| !t.asleep).or_else(|| pages().next()).and_then(Tab::live) else { return };
                l.wake();
                forget::purge(&l.view, due.clone(), move |ok| post(Ev::Forgotten(n, ok)));
            }
        }
        self.going.push(Going { n, begun: page.is_none(), page, due, since: Instant::now() });
        unsafe { SetTimer(Some(self.hwnd), TIMER, 500, None); }
    }

    /// The engine has just started with this tab: what is left from before goes before any page opens.
    pub(super) fn forget_first(&mut self, i: usize) {
        // Unless it was in use again before the engine had to be started anew: then it goes when it closes.
        let used = forget::shown(&self.state.forget_sites, &self.tabs.iter().map(|t| t.been.clone()).collect::<Vec<_>>());
        self.state.forget_pending.retain(|s, _| !used.contains(s));
        if self.going.is_empty() && !self.state.forget_pending.is_empty() && self.tabs[i].live().is_some() {
            self.delete(self.state.forget_pending.clone(), None);
        }
    }

    pub(super) fn blanked(&mut self, id: u32) {
        if let Some(g) = self.going.iter_mut().find(|g| g.is_waiting(id) && g.page.as_ref().is_some_and(|p| p.1.source() == "about:blank")) {
            g.begin();
        }
    }

    pub(super) fn forgotten(&mut self, n: u32, ok: bool) {
        let Some(i) = self.going.iter().position(|g| g.n == n) else { return };
        let g = self.going.remove(i);
        if ok {
            self.state.forget_pending.retain(|s, _| !g.due.contains_key(s));
        }
        self.changed = true;
        if self.quitting {
            return self.quit(g.page);
        }
        if let Some((id, l)) = g.page {
            match self.held_back.iter().position(|h| h.0 == id).map(|n| self.held_back.remove(n).1) {
                Some(shared) if shared.downloads.get() > 0 => self.hold(l, shared, false),
                _ => self.let_go(Content::Live(l), false),
            }
        }
        if self.going.is_empty() {
            self.held.drain(..).for_each(|id| post(Ev::Ready(id)));
        }
    }

    /// Now and then while something is being forgotten, in case a page or the engine doesn't answer.
    pub(super) fn forget_late(&mut self) {
        for g in self.going.iter_mut().filter(|g| !g.begun && g.since.elapsed() >= LEAVE) {
            g.begin();
        }
        for g in self.going.iter().filter(|g| g.since.elapsed() >= DELETE) {
            post(Ev::Forgotten(g.n, false));
        }
        if self.going.is_empty() {
            unsafe { let _ = KillTimer(Some(self.hwnd), TIMER); }
            if self.quitting && !self.leaving {
                return self.quit(None); // the engine is gone
            }
            self.held.drain(..).for_each(|id| post(Ev::Ready(id)));
        }
    }

    /// The chosen sites that are open anywhere.
    fn open_now(&self) -> (BTreeSet<String>, BTreeSet<String>) {
        let all: Vec<_> = self.tabs.iter().map(been).collect();
        (forget::shown(&self.state.forget_sites, &all), all.into_iter().flatten().collect())
    }

    /// Closing Drakonyx closes every site, except when it comes back at once after an update.
    /// Returns whether to wait for `Ev::Forgotten`.
    pub(super) fn forget_before_exit(&mut self) -> bool {
        if self.updating || self.leaving || self.state.forget_sites.is_empty() && self.state.forget_pending.is_empty() {
            return false;
        }
        let (sites, origins) = self.open_now();
        self.mark(&sites, origins);
        if self.state.forget_pending.is_empty() {
            return false;
        }
        self.save();
        self.history.save(&self.dir);
        // If there is no page, it is done before the next one opens.
        let Some(i) = self.tabs.iter().position(|t| !t.private && t.live().is_some()) else { return false };
        let content = std::mem::replace(&mut self.tabs[i].content, Content::Empty);
        self.tabs.iter_mut().for_each(Tab::unload);
        self.quitting = true;
        unsafe { let _ = ShowWindow(self.hwnd, SW_HIDE); }
        self.going.clear();
        if let Content::Live(l) = content {
            self.delete(self.state.forget_pending.clone(), Some((self.tabs[i].id, l)));
        }
        true
    }

    /// Goes on closing Drakonyx, with the page that is left.
    fn quit(&mut self, page: Option<(u32, Live)>) {
        if let Some((i, l)) = page.and_then(|(id, l)| Some((self.index(id)?, l))) {
            self.tabs[i].content = Content::Live(l);
        }
        if !self.keep_before_exit() {
            self.finish(false);
        }
    }

    /// Windows is shutting down, so it is done at the next start. Not if only Drakonyx is closed for its update (1).
    pub(super) fn forget_later(&mut self, why: LPARAM) {
        if !self.updating && why.0 & 1 == 0 && !self.state.forget_sites.is_empty() {
            let (sites, origins) = self.open_now();
            self.mark(&sites, origins);
        }
    }

    /// Drakonyx ended without closing its tabs properly. Those that didn't come back are closed now.
    pub(super) fn forget_what_is_gone(&mut self) {
        let open = self.open_now().0;
        let gone = self.state.forget_sites.iter().filter(|s| !open.contains(*s)).cloned().collect::<BTreeSet<_>>();
        if !gone.is_empty() {
            self.mark(&gone, BTreeSet::new());
        }
    }
}

impl Going {
    fn begin(&mut self) {
        self.begun = true;
        let n = self.n;
        if let Some((_, l)) = &self.page {
            forget::purge(&l.view, self.due.clone(), move |ok| post(Ev::Forgotten(n, ok)));
        }
    }
}
