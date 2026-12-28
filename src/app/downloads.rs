//! The downloads of this run, in a small window of Drakonyx's own at the top right of the page.
//! The engine holds back programs it can't verify until its own list is answered. That list is hidden, so this one asks.
//! It holds back those it knows to be dangerous in the same way, and doesn't say which is which. But only a file that SmartScreen
//! has cleared of that gets its mark, so without the mark it can't be kept.

use super::*;
use ui::{Fly, FlyDo, FlyRow, Tone};
use web::{Fetch, FetchState};
use windows::Win32::{Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS}, System::Com::*, UI::Shell::{AttachmentServices, IAttachmentExecute}};

pub(super) const TIMER: usize = 91;
/// How long a message about a download stays.
const NOTE: Duration = Duration::from_secs(7);
/// The engine's own checks come first: only what it still holds after this long is called unverified.
const HELD: Duration = Duration::from_secs(4);
/// So long without a byte after its connection broke, and the engine has forgotten it. Trying to connect takes less.
const LOST: Duration = Duration::from_secs(40);
/// How long SmartScreen has to clear a file before it is deleted.
const DOUBT: Duration = Duration::from_secs(20);
const KEPT_ROWS: usize = 50;

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Going,
    Paused,
    Unverified,
    /// Held, and SmartScreen didn't clear it, or couldn't be asked. It goes soon unless that changes.
    Danger,
    /// The user keeps it: it is out of the engine's reach, and is checked for viruses.
    Checking,
    Done,
    Failed { again: bool },
    Blocked { virus: bool },
}

pub(super) struct Fetched {
    n: u64,
    op: Fetch,
    path: PathBuf,
    /// Where it came from, for the virus check. Not said for private tabs.
    url: String,
    private: bool,
    state: State,
    got: i64,
    all: i64,
    still: Instant,
    /// Whether it is being looked up if the whole file is there.
    looking: bool,
    /// Goes on once no other download of its page does.
    waits: bool,
    /// Its connection broke, and the engine goes on with it as if it were another one.
    went_on: bool,
    /// The engine may have forgotten it, as it went on with another one.
    doubt: bool,
    /// It has.
    lost: bool,
    /// Where it is while the engine lets go of it.
    aside: Option<PathBuf>,
    /// Still to be shown without being asked for.
    news: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Open { No, Note, List }

/// About a download, from a thread of its own.
pub(super) enum Found {
    /// Whether the whole file is there, and whether SmartScreen has cleared it.
    Held { there: bool, cleared: bool },
    /// Whether a forgotten download turned out to be finished.
    Left(bool),
    Aside(Option<PathBuf>),
    Kept(std::result::Result<PathBuf, Not>),
}

/// Why a file couldn't be kept. With `Stuck` it still waits under the name it had meanwhile.
pub(super) enum Not { Virus, Allowed, Stuck(PathBuf) }

impl App {
    pub(super) fn fetched(&mut self, op: Fetch, private: bool) {
        let (path, url) = (op.path(), if private { String::new() } else { op.url() });
        self.fetch_count += 1;
        self.fetches.push(Fetched { n: self.fetch_count, op, path, url, private, state: State::Going, got: 0, all: 0, still: Instant::now(), looking: false, waits: false, went_on: false, doubt: false, lost: false, aside: None, news: true });
        while self.fetches.len() > KEPT_ROWS {
            let Some(i) = self.fetches.iter().position(|f| !f.active()) else { break };
            self.fetches.remove(i);
        }
        self.note_downloads();
    }

    /// The engine goes on with a download under another name. It stays the same one here.
    pub(super) fn goes_on(&mut self, before: Fetch, op: Fetch) {
        match self.fetches.iter_mut().find(|f| f.op.is(&before)) {
            Some(f) => {
                (f.path, f.op, f.still, f.looking, f.went_on, f.doubt) = (op.path(), op, Instant::now(), false, true, false);
                if !matches!(f.state, State::Going | State::Paused) {
                    f.state = State::Going;
                }
                let op = f.op.clone();
                // Another whose connection broke as well may be forgotten now. Its next byte shows that it isn't.
                for f in self.fetches.iter_mut().filter(|f| f.state == State::Going && !f.op.is(&op) && f.op.same_page(&op)) {
                    (f.doubt, f.still) = (true, Instant::now());
                }
                unsafe { SetTimer(Some(self.hwnd), TIMER, 250, None); }
            }
            None => op.cancel(), // the user removed it meanwhile
        }
    }

    /// Shows what is new, without taking the focus.
    pub(super) fn note_downloads(&mut self) {
        if self.fly_open == Open::No {
            self.fly_open = Open::Note;
        }
        self.fly_until = Instant::now() + NOTE;
        unsafe { SetTimer(Some(self.hwnd), TIMER, 250, None); }
        self.show_fly();
    }

    pub(super) fn list_downloads(&mut self) {
        if self.fly_open == Open::List {
            return self.shut_fly();
        }
        self.fly_open = Open::List;
        unsafe { SetTimer(Some(self.hwnd), TIMER, 250, None); }
        self.show_fly();
        // The user asked for it, so the keyboard goes there. Nothing is chosen yet: a key that was meant for the page does nothing.
        unsafe {
            if IsWindowVisible(self.fly).as_bool() {
                self.fly_from = Some(GetFocus()).filter(|h| *h == self.edit || *h == self.find);
                let _ = SetFocus(Some(self.fly));
            }
        }
    }

    /// The keyboard goes back to where it was.
    fn leave_fly(&self) {
        unsafe {
            if GetFocus() == self.fly && !self.minimized {
                let _ = SetFocus(Some(self.fly_from.unwrap_or(self.hwnd)));
            }
        }
    }

    /// The user went on elsewhere in Drakonyx.
    pub(super) fn fly_left(&mut self) {
        if self.fly_open == Open::List && unsafe { GetFocus() } != self.fly {
            self.shut_fly();
        }
    }

    /// Those that wait for an answer come back as a message when the list closes.
    pub(super) fn shut_fly(&mut self) {
        self.fetches.iter_mut().for_each(|f| f.news = f.state == State::Unverified);
        self.fly_open = if self.fetches.iter().any(|f| f.news) { Open::Note } else { Open::No };
        self.leave_fly();
        self.show_fly();
    }

    pub(super) fn unfinished(&self) -> bool {
        self.fetches.iter().any(|f| f.state == State::Checking)
    }

    /// Drakonyx ends: what the user keeps still gets its name back, and is checked. That takes a few seconds at most.
    pub(super) fn finish_downloads(&mut self) {
        let end = Instant::now() + Duration::from_secs(4);
        let (tx, rx) = mpsc::channel();
        let mut waiting = 0;
        for f in self.fetches.iter_mut().filter(|f| f.state == State::Checking) {
            if let Some(aside) = f.aside.take() {
                let (tx, path, url) = (tx.clone(), f.path.clone(), f.url.clone());
                std::thread::spawn(move || { let _ = bring_back(&aside, &path, &url); let _ = tx.send(()); });
                f.state = State::Done;
                waiting += 1;
            }
        }
        while Instant::now() < end && (waiting > 0 || self.unfinished()) {
            while rx.try_recv().is_ok() { waiting -= 1 }
            while let Ok(reply) = self.replies.1.try_recv() {
                let Reply::Fetched(n, what) = reply else { continue };
                let Some(f) = self.fetches.iter_mut().find(|f| f.n == n) else { continue };
                f.state = State::Done;
                if let Found::Aside(Some(aside)) = what {
                    f.op.cancel();
                    let (tx, path, url) = (tx.clone(), f.path.clone(), f.url.clone());
                    std::thread::spawn(move || { let _ = bring_back(&aside, &path, &url); let _ = tx.send(()); });
                    waiting += 1;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Looks how the downloads are doing.
    pub(super) fn watch_downloads(&mut self) {
        let (mut news, mut look, mut back, mut gone, mut lost) = (false, vec![], vec![], vec![], vec![]);
        let broken: Vec<Fetch> = self.fetches.iter().filter(|f| f.went_on || f.active() && f.op.broke()).map(|f| f.op.clone()).collect();
        for f in &mut self.fetches {
            let now = f.op.state();
            if f.active() && !matches!(now, FetchState::Going | FetchState::Paused) {
                f.op.settle();
            }
            match f.state {
                State::Checking => if let (true, Some(aside)) = (now != FetchState::Going, f.aside.take()) {
                    back.push((f.n, aside, f.path.clone(), f.url.clone()));
                },
                State::Going | State::Paused | State::Unverified | State::Danger => match now {
                    FetchState::Paused => ((f.got, f.all), f.state) = (f.op.progress(), State::Paused),
                    FetchState::Going => {
                        if f.state == State::Paused {
                            (f.state, f.still) = (State::Going, Instant::now());
                        }
                        let (got, all) = f.op.progress();
                        if got != f.got || got == 0 && !f.op.broke() {
                            (f.got, f.still, f.doubt) = (got, Instant::now(), f.doubt && got <= f.got);
                        }
                        f.all = all;
                        f.path = f.op.path();
                        // Of two whose connection breaks, the engine may forget one, and says for ever that it goes on. It can't be continued then.
                        if f.state == State::Going && f.doubt && !f.lost && f.op.broke() && (all <= 0 || got < all) && f.still.elapsed() >= LOST {
                            f.op.cancel();
                            f.lost = true;
                            lost.push((f.n, f.path.clone(), all));
                        }
                        if f.state == State::Danger && f.still.elapsed() >= DOUBT {
                            f.op.cancel(); // which deletes it
                            f.state = State::Blocked { virus: false };
                        } else if f.state != State::Unverified && !f.looking && (all <= 0 || got >= all) && f.still.elapsed() >= HELD {
                            f.looking = true;
                            look.push((f.n, f.path.clone(), got));
                        }
                    }
                    FetchState::Done => (f.path, f.state, f.news, news) = (f.op.path(), State::Done, true, true),
                    FetchState::Cancelled if f.lost => {}
                    // Not by the user, whose rows go at once.
                    FetchState::Cancelled if broken.iter().any(|b| b.same_page(&f.op)) => (f.state, f.news, news) = (State::Failed { again: false }, true, true),
                    FetchState::Cancelled => gone.push(f.n),
                    FetchState::Failed if f.waits => {}
                    FetchState::Failed => (f.state, f.news, news) = (State::Failed { again: f.op.can_resume() }, true, true),
                    FetchState::Blocked { virus } => (f.state, f.news, news) = (State::Blocked { virus }, true, true),
                },
                _ => {}
            }
        }
        self.fetches.retain(|f| !gone.contains(&f.n));
        for i in 0..self.fetches.len() {
            if self.fetches[i].waits && self.fetches[i].state == State::Paused && !self.page_busy(i) {
                self.fetches[i].go_on();
            }
        }
        for (n, path, got) in look {
            // Not here, as a folder on a network can take long.
            self.in_background(move || {
                let there = std::fs::metadata(&path).is_ok_and(|m| m.len() == got as u64);
                let cleared = there && cleared(&path);
                if !cleared { std::thread::sleep(Duration::from_secs(1)) } // before it is looked at again
                Reply::Fetched(n, Found::Held { there, cleared })
            });
        }
        for (n, path, all) in lost {
            // Cancelling deletes what isn't finished or is held. If it is still there, only the word that it is done was missing.
            self.in_background(move || {
                std::thread::sleep(Duration::from_secs(2));
                Reply::Fetched(n, Found::Left(all > 0 && std::fs::metadata(&path).is_ok_and(|m| m.len() == all as u64) && (cleared(&path) || !can_run(&path))))
            });
        }
        for (n, aside, path, url) in back {
            self.in_background(move || Reply::Fetched(n, Found::Kept(bring_back(&aside, &path, &url))));
        }
        if news {
            self.note_downloads();
        }
        if self.fly_open == Open::Note && Instant::now() >= self.fly_until && !self.over_fly() {
            self.shut_fly();
        } else if self.fly_open != Open::No {
            self.show_fly();
        }
        if self.fly_open == Open::No && !self.fetches.iter().any(Fetched::active) {
            unsafe { let _ = KillTimer(Some(self.hwnd), TIMER); }
        }
    }

    /// Whether another download of the same page goes on. The engine may cancel that one when this one is continued.
    fn page_busy(&self, i: usize) -> bool {
        self.fetches.iter().enumerate().any(|(j, f)| j != i && matches!(f.state, State::Going | State::Unverified | State::Danger) && f.op.same_page(&self.fetches[i].op))
    }

    pub(super) fn found(&mut self, n: u64, what: Found) {
        let Some(f) = self.fetches.iter_mut().find(|f| f.n == n) else { return };
        match what {
            Found::Left(done) => (f.state, f.news) = (if done { State::Done } else { State::Failed { again: false } }, true),
            Found::Held { there, cleared } => {
                f.looking = false;
                let state = if cleared { State::Unverified } else { State::Danger };
                if !there || !matches!(f.state, State::Going | State::Danger) || f.state == state || f.op.state() != FetchState::Going {
                    return;
                }
                (f.state, f.news) = (state, true);
            }
            Found::Aside(None) => (f.state, f.news) = (State::Unverified, true), // another program has it open: the user can try again
            Found::Aside(Some(p)) => {
                f.aside = Some(p);
                f.op.cancel(); // takes nothing now. `watch_downloads` goes on when it has let go
            }
            Found::Kept(Ok(path)) => (f.path, f.state, f.news) = (path, State::Done, true),
            Found::Kept(Err(why)) => {
                f.news = true;
                f.state = match why {
                    Not::Virus => State::Blocked { virus: true },
                    Not::Allowed => State::Blocked { virus: false },
                    Not::Stuck(aside) => { f.aside = Some(aside); State::Failed { again: true } }
                };
            }
        }
        self.note_downloads();
    }

    pub(super) fn fly_click(&mut self, n: u64, what: FlyDo) {
        match what {
            FlyDo::Shut => return self.shut_fly(),
            FlyDo::All => {
                self.shut_fly();
                return post(Ev::Cmd(Cmd::OpenDownloads));
            }
            _ => {}
        }
        let Some(i) = self.fetches.iter().position(|f| f.n == n) else { return };
        let f = &mut self.fetches[i];
        match (what, f.state) {
            (FlyDo::Keep, State::Unverified) => {
                (f.path, f.state) = (f.op.path(), State::Checking);
                let (n, path) = (f.n, f.path.clone());
                self.in_background(move || Reply::Fetched(n, Found::Aside(if cleared(&path) { set_aside(&path, n) } else { None })));
            }
            (FlyDo::Pause, State::Going) => f.op.pause(), // `watch_downloads` sees whether it did
            (FlyDo::Pause, State::Paused) => f.waits = false,
            (FlyDo::Resume, State::Paused) => {
                f.waits = true;
                if !self.page_busy(i) {
                    self.fetches[i].go_on();
                }
            }
            (FlyDo::Remove, State::Going | State::Paused | State::Unverified | State::Danger) => {
                f.op.cancel(); // which deletes what is there of it
                self.fetches.remove(i);
            }
            (FlyDo::Again, State::Failed { again: true }) if f.aside.is_some() => f.state = State::Checking, // `watch_downloads` goes on
            (FlyDo::Remove, State::Failed { .. }) if f.aside.is_some() => {
                let _ = f.aside.as_ref().map(std::fs::remove_file);
                self.fetches.remove(i);
            }
            (FlyDo::Remove, State::Done | State::Failed { .. } | State::Blocked { .. }) => { self.fetches.remove(i); }
            (FlyDo::Again, State::Failed { again: true }) => {
                (f.state, f.waits) = (State::Paused, true);
                if !self.page_busy(i) {
                    self.fetches[i].go_on();
                }
            }
            // Windows checks a program from the internet once more before it starts. That can wait for the user, so not here.
            (FlyDo::Open, State::Done) => open(f.path.clone(), false),
            (FlyDo::Folder, State::Done) => open(f.path.clone(), true),
            _ => return,
        }
        self.show_fly();
    }

    fn over_fly(&self) -> bool {
        let (mut p, mut r) = (POINT::default(), RECT::default());
        unsafe { GetCursorPos(&mut p).is_ok() && GetWindowRect(self.fly, &mut r).is_ok() && PtInRect(&r, p).as_bool() }
    }

    /// Puts the window where it belongs and draws it, or hides it.
    pub(super) fn show_fly(&mut self) {
        let private = self.tabs.iter().any(|t| t.private);
        self.fetches.retain(|f| !f.private || private || f.active());
        let list = self.fly_open == Open::List;
        let mut rows: Vec<&Fetched> = self.fetches.iter().rev().filter(|f| list || f.news).collect();
        rows.sort_by_key(|f| f.state != State::Unverified); // what waits for the user comes first
        rows.truncate(if list { 8 } else { 4 });
        let rows: Vec<FlyRow> = rows.iter().map(|f| f.row()).collect();
        // Not over a video that fills the screen, and not without the browser's own window. It is there again afterwards.
        let away = self.minimized || self.restore_to.is_some() && !self.by_key || self.gone || self.quitting || self.ending.is_some() || self.gathering.is_some() || self.leaving;
        if away {
            self.fly_until = Instant::now() + NOTE;
        }
        if rows.is_empty() && !list {
            self.fly_open = Open::No;
        }
        if self.fly_open == Open::No || away {
            self.leave_fly();
            unsafe { let _ = ShowWindow(self.fly, SW_HIDE); }
            return;
        }
        let (hover, chosen) = FLY.with_borrow(|f| (f.hover, f.chosen));
        let mut fly = Fly { rows, list, hover, chosen };
        fly.keep_chosen();
        let said = said(&fly, unsafe { GetFocus() } == self.fly);
        let r = VIEW.with_borrow(|v| v.as_ref().map(|v| v.fly_rect(&fly))).unwrap_or_default();
        let changed = FLY.with_borrow(|f| *f != fly);
        if FLY.with_borrow(|f| !f.rows.iter().map(|r| r.n).eq(fly.rows.iter().map(|r| r.n))) {
            MOVED.set(Some(Instant::now()));
        }
        FLY.set(fly);
        unsafe {
            let mut p = POINT { x: r.left, y: r.top };
            let _ = ClientToScreen(self.hwnd, &mut p);
            let at = RECT { left: p.x, top: p.y, right: p.x + r.right - r.left, bottom: p.y + r.bottom - r.top };
            let mut was = RECT::default();
            let _ = GetWindowRect(self.fly, &mut was);
            if was != at || !IsWindowVisible(self.fly).as_bool() {
                let _ = SetWindowPos(self.fly, Some(HWND_TOP), at.left, at.top, at.right - at.left, at.bottom - at.top, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            if changed {
                let _ = SetWindowTextW(self.fly, &HSTRING::from(said)); // for screen readers
                let _ = InvalidateRect(Some(self.fly), None, false);
            }
        }
    }
}

impl Fetched {
    fn active(&self) -> bool {
        matches!(self.state, State::Going | State::Paused | State::Unverified | State::Danger | State::Checking)
    }

    /// The engine takes it from where it stopped.
    fn go_on(&mut self) {
        (self.state, self.still, self.waits) = (if self.op.resume() { State::Going } else { State::Failed { again: false } }, Instant::now(), false);
    }

    fn row(&self) -> FlyRow {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let (status, tone, buttons): (String, _, &[FlyDo]) = match self.state {
            State::Going if self.all > 0 && self.got >= self.all => ("Checking…".into(), Tone::Plain, &[FlyDo::Remove]),
            State::Going if self.all > 0 => (format!("{}% of {}", self.got * 100 / self.all, size(self.all)), Tone::Plain, &[FlyDo::Pause, FlyDo::Remove]),
            State::Going => (size(self.got), Tone::Plain, &[FlyDo::Pause, FlyDo::Remove]),
            State::Paused if self.waits => ("Waiting for the other one".into(), Tone::Plain, &[FlyDo::Pause, FlyDo::Remove]),
            State::Paused if self.all > 0 => (format!("Paused, {}% of {}", self.got * 100 / self.all, size(self.all)), Tone::Plain, &[FlyDo::Resume, FlyDo::Remove]),
            State::Paused => (format!("Paused, {}", size(self.got)), Tone::Plain, &[FlyDo::Resume, FlyDo::Remove]),
            State::Unverified => ("Unverified download".into(), Tone::Warn, &[FlyDo::Keep, FlyDo::Remove]),
            State::Checking => ("Checking for viruses…".into(), Tone::Plain, &[]),
            State::Done => ("Open file".into(), Tone::Link, &[FlyDo::Folder, FlyDo::Remove]),
            State::Failed { .. } if self.aside.is_some() => ("Couldn't be checked".into(), Tone::Bad, &[FlyDo::Again, FlyDo::Remove]),
            State::Failed { again: true } => ("Couldn't download".into(), Tone::Bad, &[FlyDo::Again, FlyDo::Remove]),
            State::Failed { .. } => ("Couldn't download".into(), Tone::Bad, &[FlyDo::Remove]),
            State::Blocked { virus: true } => ("Blocked: virus found".into(), Tone::Bad, &[FlyDo::Remove]),
            State::Danger | State::Blocked { .. } => ("Blocked: may be dangerous".into(), Tone::Bad, &[FlyDo::Remove]),
        };
        let part = (matches!(self.state, State::Going | State::Paused) && self.all > 0).then(|| (self.got * 100 / self.all).clamp(0, 100) as i32);
        FlyRow { n: self.n, name: shown(&name), status, tone, part, asks: self.state == State::Unverified, buttons: buttons.to_vec() }
    }
}

/// The title of the window, for screen readers: what the keyboard is at, and then everything. With `calm` it doesn't count along,
/// as they read the title again each time it changes while the window has the keyboard.
fn said(f: &Fly, calm: bool) -> String {
    let at = f.chosen.map(|(n, d)| match f.rows.iter().find(|r| r.n == n) {
        Some(r) => format!("{} {}", d.word(), r.name),
        None => d.word().to_string(),
    });
    at.into_iter().chain(["Downloads".to_string()]).chain(f.rows.iter().map(|r| format!("{}: {}", r.name, if calm && r.buttons.contains(&FlyDo::Pause) { "Downloading" } else { &r.status }))).collect::<Vec<_>>().join("; ")
}

fn size(bytes: i64) -> String {
    let mb = bytes.max(0) as f64 / 1_048_576.0;
    if mb >= 1024.0 { format!("{:.1} GB", mb / 1024.0) } else if mb >= 1.0 { format!("{mb:.1} MB") } else { format!("{} KB", bytes.max(0) / 1024) }
}

/// A name as it is shown. Its end always stays, as that says whether it is a program, and nothing in it may turn the text around.
fn shown(name: &str) -> String {
    let name: Vec<char> = name.chars().filter(|c| !c.is_control() && !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{61c}')).collect();
    if name.len() <= 34 {
        return name.into_iter().collect();
    }
    name[..19].iter().chain(&['…']).chain(&name[name.len() - 14..]).collect()
}

/// Whether Windows counts files of this kind as dangerous to open.
fn can_run(path: &Path) -> bool {
    #[link(name = "shlwapi")]
    unsafe extern "system" {
        fn AssocIsDangerous(end: PCWSTR) -> windows::core::BOOL;
    }
    let end = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    end.is_empty() || unsafe { AssocIsDangerous(PCWSTR(HSTRING::from(end).as_ptr())) }.as_bool()
}

/// Whether SmartScreen has looked at this file and doesn't know it as dangerous. The engine marks it then, also if it is unknown.
fn cleared(path: &Path) -> bool {
    let mut mark = path.as_os_str().to_os_string();
    mark.push(":SmartScreen");
    std::fs::read(mark).is_ok_and(|m| m.trim_ascii() == b"Anaheim")
}

/// Gives a held file another name, so that cancelling its download doesn't delete it.
fn set_aside(path: &Path, n: u64) -> Option<PathBuf> {
    let mut name = path.file_name()?.to_os_string();
    name.push(format!(".{}-{n}.keeping", std::process::id()));
    let aside = path.with_file_name(name);
    // It can't be started by that name. Another program, such as a virus scanner, may have it open for a moment.
    for _ in 0..10 {
        match std::fs::rename(path, &aside) {
            Ok(()) => return Some(aside),
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
    None
}

/// Gives it its name back once the virus scanner has seen it.
fn bring_back(aside: &Path, path: &Path, url: &str) -> std::result::Result<PathBuf, Not> {
    std::thread::sleep(Duration::from_millis(1000)); // the engine may still be deleting what had the name
    let Some(to) = rename_free(aside, path) else { return Err(if aside.exists() { Not::Stuck(aside.into()) } else { Not::Virus }) };
    let checked = check(&to, url);
    if checked.is_ok() && to.exists() {
        return Ok(to);
    }
    let code = checked.err().map(|e| e.code());
    if !to.exists() || code == Some(E_FAIL) {
        let _ = std::fs::remove_file(&to);
        return Err(Not::Virus);
    }
    const SECURITY_PROBLEM: windows::core::HRESULT = windows::core::HRESULT(0x800C_000E_u32 as i32);
    if code == Some(SECURITY_PROBLEM) {
        let _ = std::fs::remove_file(&to);
        return Err(Not::Allowed);
    }
    // Unchecked, it doesn't get a name by which it can be started.
    match std::fs::rename(&to, aside) {
        Ok(()) => Err(Not::Stuck(aside.into())),
        Err(_) => { let _ = std::fs::remove_file(&to); Err(Not::Allowed) }
    }
}

/// Renames to `path`, or if there is another file by now, to the same with a number. Never replaces one.
fn rename_free(from: &Path, path: &Path) -> Option<PathBuf> {
    let (stem, end) = (path.file_stem()?.to_string_lossy(), path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default());
    let (mut names, mut tries) = (1..1000, 0);
    let mut to = path.to_path_buf();
    loop {
        match unsafe { MoveFileExW(&HSTRING::from(from), &HSTRING::from(to.as_path()), MOVE_FILE_FLAGS(0)) } {
            Ok(()) => return Some(to),
            Err(_) if to.exists() => to = path.with_file_name(format!("{stem} ({}){end}", names.next()?)),
            // Another program, such as a virus scanner, may have it open for a moment.
            Err(_) if tries < 25 && from.exists() => { tries += 1; std::thread::sleep(Duration::from_millis(200)) }
            Err(_) => return None,
        }
    }
}

/// Has Windows treat it as every download: the virus scanner looks at it, and it keeps the mark that it is from the internet.
fn check(path: &Path, url: &str) -> Result<()> {
    unsafe {
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let from = if url.len() < 2000 && (url.starts_with("https://") || url.starts_with("http://")) { url } else { "about:internet" };
        let done = CoCreateInstance::<_, IAttachmentExecute>(&AttachmentServices, None, CLSCTX_ALL).and_then(|a| {
            // Only what the scanner itself says counts as a virus.
            let other = |_| windows::core::Error::from_hresult(E_ACCESSDENIED);
            a.SetLocalPath(&HSTRING::from(path)).map_err(other)?;
            a.SetSource(&HSTRING::from(from)).map_err(other)?;
            a.Save()
        });
        if started { CoUninitialize() }
        done
    }
}

fn open(path: PathBuf, folder: bool) {
    std::thread::spawn(move || unsafe {
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        if folder {
            // A name can't contain quotes.
            let select = HSTRING::from(format!("/select,\"{}\"", path.display()));
            ShellExecuteW(None, w!("open"), w!("explorer.exe"), &select, None, SW_SHOWNORMAL);
        } else {
            ShellExecuteW(None, None, &HSTRING::from(path.as_path()), None, path.parent().map(HSTRING::from).as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())), SW_SHOWNORMAL);
        }
        if started { CoUninitialize() }
    });
}

thread_local! {
    static FLY: RefCell<Fly> = RefCell::new(Fly::default());
    /// When the rows last changed places. A click right after that may be meant for what was there before.
    static MOVED: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub(super) unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let hit = || {
        let (x, y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
        VIEW.with_borrow(|v| v.as_ref().and_then(|v| FLY.with_borrow(|f| v.fly_hit(f, x, y))))
    };
    let hover = |to: Option<(usize, FlyDo)>| if FLY.with_borrow_mut(|f| std::mem::replace(&mut f.hover, to) != to) {
        let _ = InvalidateRect(Some(hwnd), None, false);
    };
    // Which download the button went down on. Another can be under the mouse before it is let go.
    thread_local!(static DOWN: Cell<Option<(u64, FlyDo)>> = const { Cell::new(None) });
    let target = || hit().map(|(i, d)| (FLY.with_borrow(|f| f.rows.get(i).map_or(0, |r| r.n)), d))
        .filter(|(_, d)| matches!(d, FlyDo::All | FlyDo::Shut) || MOVED.get().is_none_or(|t| t.elapsed().as_millis() >= 500));
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            VIEW.with_borrow(|v| if let Some(v) = v { FLY.with_borrow(|f| v.paint_fly(dc, f)) });
            let _ = EndPaint(hwnd, &ps);
        }
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut t);
            hover(hit());
        }
        WM_MOUSELEAVE => hover(None),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let (key, again) = (VIRTUAL_KEY(wp.0 as u16), lp.0 >> 30 & 1 == 1);
            let down = |k: VIRTUAL_KEY| GetKeyState(k.0 as i32) < 0;
            let back = down(VK_SHIFT);
            let step = |back, line| {
                let title = FLY.with_borrow_mut(|f| { f.step(back, line); said(f, true) });
                let _ = SetWindowTextW(hwnd, &HSTRING::from(title));
                let _ = InvalidateRect(Some(hwnd), None, false);
            };
            if let Some(cmd) = Cmd::from_key(wp.0 as u32) {
                if !(again && cmd.once()) {
                    post(Ev::Cmd(cmd));
                }
                return LRESULT(0);
            }
            if msg == WM_SYSKEYDOWN || down(VK_CONTROL) {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            match key {
                VK_TAB => step(back, false),
                VK_RIGHT => step(false, false),
                VK_LEFT => step(true, false),
                VK_DOWN => step(false, true),
                VK_UP => step(true, true),
                VK_ESCAPE => post(Ev::Fly(0, FlyDo::Shut)),
                VK_RETURN | VK_SPACE if !again => if let Some((n, d)) = FLY.with_borrow(|f| f.chosen) {
                    post(Ev::Fly(n, d));
                },
                _ => {}
            }
        }
        WM_KILLFOCUS => {
            let title = FLY.with_borrow_mut(|f| { f.chosen = None; said(f, false) });
            let _ = SetWindowTextW(hwnd, &HSTRING::from(title));
            let _ = InvalidateRect(Some(hwnd), None, false);
            if wp.0 != 0 {
                post(Ev::FlyLeft); // not if the user only went to another program
            }
        }
        // A short message never has the keyboard, also if Windows gives it to it.
        WM_SETFOCUS if !FLY.with_borrow(|f| f.list) => { let _ = SetFocus(Some(WINDOW.get())); }
        // Alt+F4 means the browser.
        WM_CLOSE => { let _ = PostMessageW(Some(WINDOW.get()), WM_CLOSE, WPARAM(0), LPARAM(0)); }
        WM_LBUTTONDOWN => DOWN.set(target()),
        WM_LBUTTONUP => if let Some((n, d)) = DOWN.take().filter(|d| Some(*d) == target()) {
            post(Ev::Fly(n, d));
        },
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_known_as_such() {
        for (name, runs) in [("a.exe", true), ("a.MSI", true), ("a.bat", true), ("a", true), ("a.txt", false), ("a.bin", false), ("a.jpg", false)] {
            assert_eq!(can_run(Path::new(name)), runs, "{name}");
        }
    }

    #[test]
    fn names_show_what_they_are() {
        assert_eq!(shown("notes.txt"), "notes.txt");
        assert_eq!(shown("photo\u{202e}gpj.exe"), "photogpj.exe");
        let long = shown(&format!("{}.pdf.exe", "a".repeat(200)));
        assert!(long.ends_with(".pdf.exe") && long.chars().count() == 34, "{long}");
    }

    #[test]
    fn a_kept_file_never_replaces_another() {
        let dir = std::env::temp_dir().join(format!("drakonyx-keep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("made up.txt");
        std::fs::write(&path, "kept").unwrap();
        let aside = set_aside(&path, 7).unwrap();
        assert!(!path.exists() && aside.extension().unwrap() == "keeping");
        std::fs::write(&path, "other").unwrap();
        assert_eq!(rename_free(&aside, &path), Some(dir.join("made up (1).txt")));
        assert_eq!((std::fs::read_to_string(&path).unwrap(), std::fs::read_to_string(dir.join("made up (1).txt")).unwrap()), ("other".into(), "kept".into()));
        assert!(set_aside(&dir.join("missing.txt"), 8).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_marked_files_are_cleared() {
        let path = std::env::temp_dir().join(format!("drakonyx-mark-{}.txt", std::process::id()));
        std::fs::write(&path, "made up").unwrap();
        let mark = format!("{}:SmartScreen", path.display());
        assert!(!cleared(&path));
        std::fs::write(&mark, "Other").unwrap();
        assert!(!cleared(&path));
        std::fs::write(&mark, "Anaheim\r\n").unwrap();
        assert!(cleared(&path));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn sizes() {
        assert_eq!([size(-1), size(2048), size(3 << 20), size(5 << 30)], ["0 KB", "2 KB", "3.0 MB", "5.0 GB"]);
    }
}
