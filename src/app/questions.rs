//! What pages ask: alert, confirm, prompt, and whether to leave them.
//!
//! The engine's own boxes lock the whole window until they are answered, also if they can't be seen.
//! These belong to their tab: everything else can still be used, and closing the tab ends them.

use super::*;
use ui::{Asking, Reply};
use web::{AskKind, PageQuestion};
use windows::Win32::Graphics::Dwm::DWMWA_WINDOW_CORNER_PREFERENCE;

thread_local! {
    static ASKING: RefCell<Asking> = RefCell::default();
    static FIELD: Cell<HWND> = Cell::default();
    static ITSELF: Cell<HWND> = Cell::default();
    /// Which question the window shows: its tab, whether that is the active one, and when it was asked.
    static OF: Cell<Option<(u32, bool, Instant)>> = const { Cell::new(None) };
    /// When it came up on screen.
    static SHOWN: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Keys and clicks that were meant for the page don't answer a question that has only just come up.
const EARLY: u128 = 400;

pub(super) unsafe fn create(owner: HWND, instance: HINSTANCE) -> Result<HWND> {
    unsafe {
        let class = WNDCLASSW {
            style: CS_DROPSHADOW, lpfnWndProc: Some(proc), hInstance: instance, lpszClassName: w!("DrakonyxQuestion"),
            hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, w!("DrakonyxQuestion"), PCWSTR::null(), WS_POPUP | WS_CLIPCHILDREN, 0, 0, 10, 10, Some(owner), None, Some(instance), None)?;
        let field = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), PCWSTR::null(), WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL as u32), 0, 0, 10, 10, Some(hwnd), None, Some(instance), None)?;
        SendMessageW(field, EM_SETLIMITTEXT, Some(WPARAM(32_000)), None);
        let corners = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corners as *const _ as _, 4);
        ITSELF.set(hwnd);
        FIELD.set(field);
        Ok(hwnd)
    }
}

/// What a page wrote, without what could make it look like something else.
fn plain(s: &str) -> String {
    let mut lines = 0;
    let s = s.replace("\r\n", "\n").replace('\r', "\n");
    let mut out: String = s.chars().map(|c| if c == '\t' { ' ' } else { c })
        .filter(|&c| (c == '\n' || !c.is_control()) && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take_while(|&c| { lines += (c == '\n') as u32; lines < 20 }).take(1500).collect();
    if out.chars().count() < s.trim_end().chars().count() && (lines >= 20 || out.chars().count() >= 1500) {
        out.push('…');
    }
    out.trim_end().into()
}

fn asking(q: &PageQuestion) -> Asking {
    let who = if q.host.is_empty() { "This page".to_string() } else { q.host.clone() };
    let (title, text, mut buttons) = match q.kind {
        AskKind::Leave if q.closing => ("Close this tab?".into(), format!("Changes you made on {} may not be saved.", if q.host.is_empty() { "this page" } else { &who }), vec![(Reply::Yes, "Close"), (Reply::No, "Stay")]),
        AskKind::Leave => ("Leave this page?".into(), format!("Changes you made on {} may not be saved.", if q.host.is_empty() { "this page" } else { &who }), vec![(Reply::Yes, "Leave"), (Reply::No, "Stay")]),
        AskKind::Tell => (format!("{who} says"), plain(&q.text), vec![(Reply::Yes, "OK")]),
        AskKind::Confirm | AskKind::Text => (format!("{who} asks"), plain(&q.text), vec![(Reply::Yes, "OK"), (Reply::No, "Cancel")]),
    };
    if q.again {
        buttons.push((Reply::Never, "Stop asking"));
    }
    Asking { title, text, buttons, field: q.kind == AskKind::Text, chosen: 0, hover: None }
}

fn said(a: &Asking) -> String {
    format!("{}. {} {}", a.title, a.text, a.buttons.get(a.chosen).map_or("", |b| b.1)).replace('\n', " ")
}

/// Keys in the text box of a question that aren't for the text. Called before Windows gives them to it.
pub(super) fn key(msg: &MSG) -> bool {
    if FIELD.get().is_invalid() || msg.hwnd != FIELD.get() {
        return false;
    }
    if msg.message == WM_CHAR && [9, 13, 27, 127].contains(&msg.wParam.0) {
        return true;
    }
    if msg.message != WM_KEYDOWN && msg.message != WM_SYSKEYDOWN {
        return false;
    }
    let own = matches!(VIRTUAL_KEY(msg.wParam.0 as u16), VK_RETURN | VK_ESCAPE | VK_TAB) || Cmd::from_key(msg.wParam.0 as u32).is_some();
    if own {
        unsafe { SendMessageW(ITSELF.get(), msg.message, Some(msg.wParam), Some(msg.lParam)); }
    }
    own
}

impl App {
    /// A page asks something. It waits for the answer, and so does everything in it.
    pub(super) fn asks(&mut self, id: u32, q: PageQuestion) {
        let over = self.gone || self.quitting || self.leaving || self.ending.is_some() || self.gathering.is_some();
        let Some(i) = self.index(id).filter(|_| !over) else {
            // Its tab is closed already, or Drakonyx is closing.
            let go = q.kind == AskKind::Leave;
            return q.answer(go, "");
        };
        if q.closing {
            self.tabs[i].shared.leaving.set(None); // it isn't hanging
        }
        let show = q.closing && i != self.active && self.tabs[i].side.is_none();
        self.questions.push((id, q));
        if show {
            self.activate(i);
        } else if self.tabs[i].unseen {
            self.arrived(id); // a window with something to say
        }
        self.show_question();
    }

    pub(super) fn has_question(&self, id: u32) -> bool {
        self.questions.iter().any(|q| q.0 == id)
    }

    /// What the page asked doesn't matter any more. For the page it is as if the answer were no.
    pub(super) fn drop_questions(&mut self, id: u32) {
        self.questions.retain(|q| q.0 != id);
        self.show_question();
    }

    /// The user closes a tab whose page is asking something. Returns whether that is all there is to do.
    pub(super) fn close_asking(&mut self, id: u32) -> bool {
        let Some(at) = self.questions.iter().position(|q| q.0 == id) else { return false };
        if self.questions[at].1.since.elapsed().as_millis() < 1000 {
            return true; // a double-click
        }
        if self.questions[at].1.closing {
            // Closing it again is an answer too.
            self.reply(at, Reply::Yes);
            return true;
        }
        self.drop_questions(id);
        false
    }

    /// That of the active tab comes first, then what else is on screen.
    fn shown_question(&self) -> Option<usize> {
        [Some(self.tabs.get(self.active)?.id), self.partner(), self.side_open].into_iter().flatten().find_map(|id| self.questions.iter().position(|q| q.0 == id))
    }

    /// Drakonyx closes.
    pub(super) fn end_questions(&mut self) {
        self.questions.clear();
        self.show_question();
    }

    /// What was typed for a question is there again when its tab is.
    pub(super) fn keep_typed(&mut self) {
        let since = self.question_since;
        if let Some((_, q)) = self.questions.iter_mut().find(|q| Some(q.1.since) == since && q.1.kind == AskKind::Text) {
            q.initial = text_of(FIELD.get());
        }
    }

    fn reply(&mut self, at: usize, r: Reply) {
        let (id, q) = self.questions.remove(at);
        let text = if q.kind == AskKind::Text { text_of(FIELD.get()) } else { String::new() };
        if let Some(i) = self.index(id) {
            let s = &self.tabs[i].shared;
            if r == Reply::Never {
                s.muted.set(true);
            }
            if q.closing && r == Reply::Yes {
                // Should the page still not go, `close_hanging` sees to it.
                s.leaving.set(Some(Instant::now()));
                s.answers.set(false);
                unsafe { SetTimer(Some(self.hwnd), LEAVING, 500, None); }
            }
        }
        q.answer(r == Reply::Yes, &text);
        self.show_question();
    }

    pub(super) fn question_answered(&mut self, r: Reply, since: Instant) {
        if let Some(at) = self.shown_question().filter(|&at| self.questions[at].1.since == since) {
            self.reply(at, r);
        }
    }

    /// Whether the keyboard went to a question. Only for the active tab: what is typed there isn't for a page beside it.
    pub(super) fn focus_question(&self) -> bool {
        let shown = unsafe { IsWindowVisible(self.question) }.as_bool() && OF.get().is_some_and(|o| o.0 == self.tabs[self.active].id);
        if shown {
            unsafe { let _ = SetFocus(Some(if ASKING.with_borrow(|a| a.field) { FIELD.get() } else { self.question })); }
        }
        shown
    }

    /// Puts the question of the page on screen above it, or takes the window away.
    pub(super) fn show_question(&mut self) {
        let shown = unsafe { IsWindowVisible(self.question) }.as_bool();
        if self.questions.is_empty() && !shown {
            return;
        }
        let there: Vec<u32> = self.tabs.iter().filter(|t| t.live().is_some()).map(|t| t.id).collect();
        self.questions.retain(|q| there.contains(&q.0));
        let field = FIELD.get();
        let Some(at) = self.shown_question().filter(|_| !self.minimized && !self.gone) else {
            self.keep_typed();
            self.question_since = None;
            OF.set(None);
            unsafe {
                let had = [self.question, field].contains(&GetFocus());
                let _ = ShowWindow(self.question, SW_HIDE);
                if had && !self.minimized {
                    let _ = SetFocus(Some(self.hwnd)); // from there it goes to the page
                }
            }
            return;
        };
        let new = self.question_since != Some(self.questions[at].1.since);
        if new {
            self.keep_typed();
        }
        let (id, q) = &self.questions[at];
        let (id, active) = (*id, *id == self.tabs[self.active].id);
        OF.set(Some((id, active, q.since)));
        if new {
            self.question_since = Some(q.since);
            SHOWN.set(Some(Instant::now()));
            ASKING.set(asking(q));
            unsafe { let _ = SetWindowTextW(field, &HSTRING::from(q.initial.as_str())); }
        }
        let Some((page, size, place)) = VIEW.with_borrow(|v| v.as_ref().map(|v| ASKING.with_borrow(|a| {
            let page = if active { v.page_rect() } else if self.side_open == Some(id) { v.side_page_rect() } else { v.partner_rect() };
            let l = v.ask_layout(a, page.right - page.left);
            (page, l.size, l.field)
        }))) else { return };
        unsafe {
            let mut p = POINT { x: page.left + (page.right - page.left - size.0) / 2, y: page.top };
            let _ = ClientToScreen(self.hwnd, &mut p);
            // Its buttons stay on the screen that the browser is on.
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut m).as_bool() {
                p.x = p.x.min(m.rcWork.right - size.0).max(m.rcWork.left);
                p.y = p.y.min(m.rcWork.bottom - size.1).max(m.rcWork.top);
            }
            let at = RECT { left: p.x, top: p.y, right: p.x + size.0, bottom: p.y + size.1 };
            let mut was = RECT::default();
            let _ = GetWindowRect(self.question, &mut was);
            let _ = SetWindowPos(field, None, place.left, place.top, place.right - place.left, place.bottom - place.top, SWP_NOZORDER | SWP_NOACTIVATE);
            if new {
                let font = VIEW.with_borrow(|v| v.as_ref().unwrap().fonts.field);
                SendMessageW(field, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
                SendMessageW(field, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                let _ = ShowWindow(field, if ASKING.with_borrow(|a| a.field) { SW_SHOWNA } else { SW_HIDE });
                let _ = SetWindowTextW(self.question, &HSTRING::from(ASKING.with_borrow(said))); // for screen readers
                let _ = InvalidateRect(Some(self.question), None, false);
            }
            if was != at || !shown {
                let _ = SetWindowPos(self.question, Some(HWND_TOP), at.left, at.top, size.0, size.1, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            if at.right - at.left != was.right - was.left || at.bottom - at.top != was.bottom - was.top {
                let _ = InvalidateRect(Some(self.question), None, false);
            }
            // What is still being typed for the active tab isn't for the page beside it.
            if new && !active && [self.question, field].contains(&GetFocus()) {
                let _ = SetFocus(Some(self.hwnd));
            }
            // Not from an address that is being typed, nor from another program.
            if new && active && !self.editing() && [self.hwnd, self.question].contains(&GetActiveWindow()) {
                self.focus_question();
            }
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    thread_local!(static DOWN: Cell<Option<usize>> = const { Cell::new(None) });
    unsafe {
        let hit = || VIEW.with_borrow(|v| {
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            let (x, y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
            ASKING.with_borrow(|a| v.as_ref()?.ask_layout(a, r.right).buttons.iter().position(|b| x >= b.left && x < b.right && y >= b.top && y < b.bottom))
        });
        let hover = |h: Option<usize>| if ASKING.with_borrow_mut(|a| std::mem::replace(&mut a.hover, h) != h) {
            let _ = InvalidateRect(Some(hwnd), None, false);
        };
        let choose = |n: usize| {
            let said = ASKING.with_borrow_mut(|a| { a.chosen = n; said(a) });
            let _ = SetWindowTextW(hwnd, &HSTRING::from(said));
            let _ = InvalidateRect(Some(hwnd), None, false);
        };
        let early = || SHOWN.get().is_some_and(|t| t.elapsed().as_millis() < EARLY);
        let reply = |r| if let Some(o) = OF.get() { post(Ev::Reply(r, o.2)) };
        let answer = |n: usize| if let Some(r) = ASKING.with_borrow(|a| a.buttons.get(n).map(|b| b.0)) { reply(r) };
        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r = RECT::default();
                let _ = GetClientRect(hwnd, &mut r);
                VIEW.with_borrow(|v| if let Some(v) = v { ASKING.with_borrow(|a| v.paint_ask(dc, a, r)) });
                let _ = EndPaint(hwnd, &ps);
            }
            WM_CTLCOLOREDIT => {
                let dc = HDC(wp.0 as _);
                SetTextColor(dc, ui::colorref(ui::text()));
                SetBkColor(dc, ui::colorref(ui::field()));
                return LRESULT(FIELD_BRUSH.get().0 as isize);
            }
            WM_MOUSEMOVE => {
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                hover(hit());
            }
            WM_MOUSELEAVE => hover(None),
            WM_LBUTTONDOWN => DOWN.set(hit().filter(|_| !early())),
            WM_LBUTTONUP => if let Some(n) = DOWN.take().filter(|&d| Some(d) == hit()) { answer(n) },
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let again = lp.0 >> 30 & 1 == 1;
                if let Some(cmd) = Cmd::from_key(wp.0 as u32) {
                    if !(again && cmd.once()) {
                        // For a page beside the active one, as if the key were pressed in it.
                        post(match OF.get() { Some((id, false, _)) => Ev::PageKey(id, cmd), _ => Ev::Cmd(cmd) });
                    }
                    return LRESULT(0);
                }
                let (count, chosen, field) = ASKING.with_borrow(|a| (a.buttons.len(), a.chosen, a.field));
                let on_field = GetFocus() == FIELD.get();
                match VIRTUAL_KEY(wp.0 as u16) {
                    _ if msg == WM_SYSKEYDOWN || count == 0 => return DefWindowProcW(hwnd, msg, wp, lp),
                    // The text box is one more stop, before the first button.
                    k @ (VK_TAB | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN) => {
                        let back = matches!(k, VK_LEFT | VK_UP) || k == VK_TAB && GetKeyState(VK_SHIFT.0 as i32) < 0;
                        let stops = count + field as usize;
                        let now = if on_field { count } else { chosen };
                        let next = if back { (now + stops - 1) % stops } else { (now + 1) % stops };
                        if next == count {
                            choose(0);
                            let _ = SetFocus(Some(FIELD.get()));
                        } else {
                            let _ = SetFocus(Some(hwnd));
                            choose(next);
                        }
                    }
                    VK_ESCAPE if !again && !early() => reply(Reply::No),
                    VK_RETURN if !again && !early() => answer(if on_field { 0 } else { chosen }),
                    VK_SPACE if !again && !early() && !on_field => answer(chosen),
                    _ => {}
                }
            }
            WM_SETFOCUS | WM_KILLFOCUS => { let _ = InvalidateRect(Some(hwnd), None, false); }
            // Alt+F4 means the browser.
            WM_CLOSE => { let _ = PostMessageW(Some(WINDOW.get()), WM_CLOSE, WPARAM(0), LPARAM(0)); }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_pages_write_is_plain_and_short() {
        assert_eq!(plain("a\u{202e}b\r\nc\u{7}\t."), "ab\nc .");
        assert_eq!(plain(""), "");
        let long = plain(&"x".repeat(5000));
        assert!(long.ends_with('…') && long.chars().count() == 1501);
        assert!(plain(&"line\n".repeat(500)).lines().count() <= 20);
    }
}
