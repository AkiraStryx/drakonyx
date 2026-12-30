//! Everything that talks to WebView2. Callbacks never touch the app directly: they post events.

use crate::{address, autoplay, detour, disguise, handoff, post, vault, security::{self, Guard, Window}, webext, shields::{self, Shields, Verdict}, store::Permission, tools, app::News, Cmd, Ev};
use std::{cell::{Cell, RefCell}, collections::BTreeMap, path::Path, rc::Rc, time::{Duration, Instant}};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::core::{w, Interface, Result, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::{Foundation::*, System::Com::*, UI::Shell::{FOLDERID_Downloads, SHCreateMemStream, SHGetKnownFolderPath, KF_FLAG_DEFAULT}};

/// Per-tab facts that callbacks need to read synchronously.
#[derive(Default)]
pub struct Shared {
    /// Goes into the names of what our scripts leave in a page.
    mark: Cell<u64>,
    /// What the wire is called in a window that a page opened: see `add_wire`.
    wire: std::cell::OnceCell<String>,
    pub page: RefCell<String>,
    pub blocked: Cell<u32>,
    /// Addresses of the windows this page was not allowed to open, oldest first.
    pub popups: RefCell<Vec<String>>,
    pub downloads: Cell<u32>,
    /// One of them started in a window that a page opened, before anything else did.
    pub fetched: Cell<bool>,
    /// Its tab was closed, and the page only stays until its downloads have ended.
    pub kept: Cell<bool>,
    /// What the page is sending that is more than a message: the address, and since when.
    uploads: RefCell<Vec<(String, Instant)>>,
    /// When one of those last ended. The next part of a large file may follow.
    uploaded: Cell<Option<Instant>>,
    /// When this document last began to send one, or to go to a page with a form that does.
    sent: Cell<Option<Instant>>,
    /// This document or a frame in it asked for the camera or microphone.
    pub calls: Cell<bool>,
    /// When the page or a frame in it last said that a call or recording is going on.
    in_call: Cell<Option<Instant>>,
    /// The end of uploads is being watched for, which only pages that send something need.
    watching_uploads: Cell<bool>,
    /// The input watcher is installed, so pages may load.
    pub ready: Cell<bool>,
    /// Counts navigations, so a late reply about an old early script is recognised.
    navigation: Cell<u32>,
    early_script: RefCell<String>,
    /// The user has clicked or pressed a key in the current document.
    touched: Cell<bool>,
    /// Counts clicks and keys, in the page and the frames directly in it.
    clicks: Cell<u32>,
    /// The keys that mark what our scripts say in this tab's page, and in the frames in it.
    keys: std::cell::OnceCell<(String, String)>,
    /// When the page's own menu or the engine's window for saving the page last opened: what those save has been asked about already.
    menu: Cell<Option<Instant>>,
    /// Set to true if the download it belongs to is over: those that may still wait for the user.
    pub asking: RefCell<Vec<Rc<Cell<bool>>>>,
    /// The downloads of this page, and whether each has ended.
    fetches: RefCell<Vec<(ICoreWebView2DownloadOperation, Rc<Cell<bool>>)>>,
    /// A page opened this window, so that page can send it elsewhere.
    opened: Cell<bool>,
    /// A shortcut that the page may use first, and since when it hasn't told whether it did.
    pub offered_key: Cell<Option<(Cmd, Instant)>>,
    /// How often in a row the user refused a link for another program, and when they last did.
    pub refusals: Cell<(u32, Option<Instant>)>,
    /// The user wants no more questions from this document, and how many there were.
    pub muted: Cell<bool>,
    questions: Cell<u32>,
    /// The origin of the document that was last clicked or typed in: the page, or a frame directly in it.
    acted_in: RefCell<Option<String>>,
    /// The last click was with the middle button.
    middle: Cell<bool>,
    /// When the current document or a frame directly in it was last clicked.
    clicked: Cell<Option<Instant>>,
    /// When a click or key last reached it, there or in such a frame.
    acted: Cell<Option<Instant>>,
    /// The click that last opened a window, and when: one click is good for one window.
    spent: Cell<Option<(u32, Instant)>>,
    /// The click that last had a link for another program.
    handed: Cell<Option<u32>>,
    /// Counts documents, so that a refused window isn't noted for the next page.
    document: Cell<u32>,
    /// The page that opened this window, until the window has a page of its own.
    from: RefCell<Option<Opener>>,
    /// The window was stopped from showing an ad. It closes once the engine has given up on that address:
    /// if it closed before, the engine would still ask for it.
    closing: Cell<bool>,
    /// The page that was stopped because it is on the block lists.
    stopped: RefCell<String>,
    /// What says so is on screen, so a click is one on that.
    stopped_shown: Cell<bool>,
    /// The user has typed in the current page or a frame in it, so it must not be unloaded.
    pub typed: Cell<bool>,
    pub canvas: Cell<Canvas>,
    /// The tab this belongs to.
    pub id: Cell<u32>,
    /// The page is the answer to a form, which can't be asked for again. The first is for the page on its way.
    posting: Cell<bool>,
    pub posted: Cell<bool>,
    /// The page would ask before it is left, so it isn't unloaded.
    pub objects: Cell<bool>,
    /// When the page was asked whether its tab may close, and whether it has shown since that it still works.
    pub leaving: Cell<Option<Instant>>,
    pub answers: Rc<Cell<bool>>,
    /// It was asked that a second time.
    pub again: Cell<bool>,
    /// The HTTPS address being tried in place of an HTTP one, and since when.
    pub trying: RefCell<Option<(String, Instant)>>,
    trying_id: Cell<u64>,
    /// The last HTTPS address that worked in place of an HTTP one, and when.
    worked: RefCell<Option<(String, Instant)>>,
    /// Drakonyx stopped the attempt because it took too long.
    pub gave_up: Cell<bool>,
    /// The last address that tracking codes were removed from, so a site that insists isn't asked forever.
    cleaned: RefCell<String>,
    /// Where links were taken straight to since the user last did something, for the same reason.
    detours: RefCell<Vec<String>>,
    /// The link that was clicked last.
    link: RefCell<String>,
    /// The address that a cancelled navigation was for. The engine asks for it anyway, before it
    /// hears of the cancelling, so that request has to be stopped as well.
    replaced: RefCell<String>,
    /// How often a page was replaced since the user last did something, to end loops between sites.
    replacements: Cell<u32>,
    replaced_at: Cell<Option<Instant>>,
    /// An address the page changed to by itself, too soon after the last to go in the history at once.
    pub passed: RefCell<Option<String>>,
    /// The name of an item in the page's menu that Drakonyx picks itself, and until when clicks aren't the user's.
    pub offered: RefCell<Option<String>>,
    pub quiet: Cell<Option<Instant>>,
    /// The user signs in here for an extension.
    pub sign_in: RefCell<Option<SignIn>>,
    /// The engine's pages in the order they were made.
    pub born: Cell<u32>,
    /// This is the side panel of that extension, and shows nothing else.
    pub panel: RefCell<Option<String>>,
    /// The hosts of the frames in this page, each with the early script that was added for it.
    frames: RefCell<BTreeMap<String, String>>,
}

/// Who gets the address that signing in ends with, and the number they gave it. That is gone once they were answered.
pub struct SignIn { pub id: String, pub ticket: Option<String> }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AskKind { Tell, Confirm, Text, Leave }

/// A page waits for the answer to this. Without one, it goes on as if the answer were no.
pub struct PageQuestion {
    pub kind: AskKind,
    /// The page or frame that asks. Empty if it has no address.
    pub host: String,
    pub text: String,
    pub initial: String,
    /// It is asked because its tab is being closed.
    pub closing: bool,
    /// This page has asked a lot.
    pub again: bool,
    pub since: Instant,
    args: ICoreWebView2ScriptDialogOpeningEventArgs,
    deferral: ICoreWebView2Deferral,
}
impl PageQuestion {
    pub fn answer(self, yes: bool, text: &str) {
        if yes {
            unsafe {
                if self.kind == AskKind::Text {
                    let _ = self.args.SetResultText(&HSTRING::from(text));
                }
                let _ = self.args.Accept();
            }
        }
    }
}
impl Drop for PageQuestion {
    fn drop(&mut self) {
        unsafe { let _ = self.deferral.Complete(); }
    }
}

/// The page that opened a window.
#[derive(Clone)]
struct Opener { page: String, shared: Rc<Shared>, document: u32 }
impl Opener {
    /// Notes a window it was not allowed to open.
    fn refuse(&self, url: String) {
        if self.shared.document.get() == self.document && security::note_popup(&mut self.shared.popups.borrow_mut(), url) {
            post(Ev::Refresh);
        }
    }
}

/// A new window that a page asked for. It becomes a tab, which stays linked to the page: sign-in
/// windows report back that way, and a form sent to a new window arrives whole.
pub struct PopUp { waiting: Option<(ICoreWebView2NewWindowRequestedEventArgs, ICoreWebView2Deferral)>, from: Opener }
impl PopUp {
    fn new(args: &ICoreWebView2NewWindowRequestedEventArgs, from: Opener) -> Result<Self> {
        unsafe {
            // Handled without a window means none is opened, if the tab is gone before it is ready.
            args.SetHandled(true)?;
            Ok(PopUp { waiting: Some((args.clone(), args.GetDeferral()?)), from })
        }
    }
    /// The page opens in `view` by itself once this is dropped.
    fn open_in(&self, view: &ICoreWebView2) -> Result<()> {
        let (args, _) = self.waiting.as_ref().ok_or(E_POINTER)?;
        unsafe { args.SetNewWindow(view) }
    }
}
impl Drop for PopUp {
    fn drop(&mut self) {
        if let Some((_, deferral)) = &self.waiting {
            unsafe { let _ = deferral.Complete(); }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FetchState { Going, Paused, Done, Cancelled, Failed, Blocked { virus: bool } }

fn broke(op: &ICoreWebView2DownloadOperation) -> bool {
    let mut why = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE;
    unsafe { op.InterruptReason(&mut why) }.is_ok() && why != COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE
}

#[derive(Clone)]
/// A download, as the engine has it, and whether its page still counts it as running.
pub struct Fetch(ICoreWebView2DownloadOperation, Rc<Shared>, Rc<Cell<bool>>);
impl Fetch {
    fn new(op: &ICoreWebView2DownloadOperation, shared: &Rc<Shared>, finished: &Rc<Cell<bool>>) -> Self {
        shared.fetches.borrow_mut().push((op.clone(), finished.clone()));
        Fetch(op.clone(), shared.clone(), finished.clone())
    }
    pub fn is(&self, other: &Fetch) -> bool {
        self.0 == other.0
    }
    pub fn same_page(&self, other: &Fetch) -> bool {
        Rc::ptr_eq(&self.1, &other.1)
    }
    /// Whether its connection has broken. It stays so when it goes on.
    pub fn broke(&self) -> bool {
        broke(&self.0)
    }
    pub fn state(&self) -> FetchState {
        let (mut state, mut why) = (COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED, COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE);
        unsafe {
            let _ = self.0.State(&mut state);
            let _ = self.0.InterruptReason(&mut why);
        }
        match (state, why) {
            (COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED, _) => FetchState::Done,
            (COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS, _) => FetchState::Going,
            (_, COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED) => FetchState::Paused,
            (_, COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_SHUTDOWN) => FetchState::Cancelled,
            (_, COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_MALICIOUS) => FetchState::Blocked { virus: true },
            (_, COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_BLOCKED_BY_POLICY | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_SECURITY_CHECK_FAILED) => FetchState::Blocked { virus: false },
            _ => FetchState::Failed,
        }
    }
    /// The bytes that are there, and how many there will be: 0 or less if the site didn't say.
    pub fn progress(&self) -> (i64, i64) {
        let (mut got, mut all) = (0, 0);
        unsafe {
            let _ = self.0.BytesReceived(&mut got);
            let _ = self.0.TotalBytesToReceive(&mut all);
        }
        (got, all)
    }
    pub fn path(&self) -> std::path::PathBuf {
        string(|p| unsafe { self.0.ResultFilePath(p) }).into()
    }
    pub fn url(&self) -> String {
        string(|p| unsafe { self.0.Uri(p) })
    }
    pub fn can_resume(&self) -> bool {
        unsafe { flag(|b| self.0.CanResume(b)) }
    }
    pub fn pause(&self) {
        unsafe { let _ = self.0.Pause(); }
    }
    /// Whether the engine took it: not if its page is gone.
    pub fn resume(&self) -> bool {
        let taken = unsafe { self.0.Resume() }.is_ok();
        // One that had failed counts again.
        if taken && self.2.replace(false) {
            self.1.downloads.set(self.1.downloads.get() + 1);
        }
        let known = self.1.fetches.borrow().iter().any(|f| f.0 == self.0);
        if taken && !known {
            self.1.fetches.borrow_mut().push((self.0.clone(), self.2.clone()));
        }
        taken
    }
    pub fn cancel(&self) {
        unsafe { let _ = self.0.Cancel(); }
        self.settle();
    }
    /// It ended, so its page isn't needed for it. For the engine one that was paused had stopped already, and it may not say so again.
    pub fn settle(&self) {
        if !self.2.replace(true) {
            self.1.downloads.set(self.1.downloads.get().saturating_sub(1));
        }
    }
}

/// A download that hasn't begun yet. Dropping it without an answer cancels it.
pub struct Save { args: ICoreWebView2DownloadStartingEventArgs, operation: ICoreWebView2DownloadOperation, deferral: ICoreWebView2Deferral, shared: Rc<Shared>, finished: Rc<Cell<bool>>, answered: Cell<bool>, pub private: bool }
impl Save {
    /// Where the engine would put it.
    pub fn path(&self) -> std::path::PathBuf {
        string(|p| unsafe { self.args.ResultFilePath(p) }).into()
    }
    /// Whether it ended before the user was asked.
    pub fn over(&self) -> bool {
        self.finished.get()
    }
    pub fn to(self, path: Option<&Path>) {
        let set = path.is_none_or(|p| unsafe { self.args.SetResultFilePath(&HSTRING::from(p)) }.is_ok());
        self.answered.set(set);
        if set {
            post(Ev::Fetched(Fetch::new(&self.operation, &self.shared, &self.finished), self.private));
        }
    }
}
impl Drop for Save {
    fn drop(&mut self) {
        unsafe {
            if !self.answered.get() {
                let _ = self.args.SetCancel(true);
                // The engine doesn't always say that it ended.
                if !self.finished.replace(true) {
                    self.shared.downloads.set(self.shared.downloads.get().saturating_sub(1));
                }
            }
            let _ = self.deferral.Complete();
        }
    }
}

/// A site that wants to show notifications. Refused unless answered.
pub struct Question { args: ICoreWebView2PermissionRequestedEventArgs, deferral: ICoreWebView2Deferral }
impl Question {
    pub fn site(&self) -> String {
        string(|p| unsafe { self.args.Uri(p) })
    }
    pub fn allow(&self) {
        unsafe { let _ = self.args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW); }
    }
}
impl Drop for Question {
    fn drop(&mut self) {
        unsafe { let _ = self.deferral.Complete(); }
    }
}

pub struct Live {
    pub controller: ICoreWebView2Controller,
    pub view: ICoreWebView2,
}
impl Shared {
    /// The user opens an address themselves, so nothing the last page did counts any more.
    pub fn fresh_start(&self) {
        self.worked.take();
        self.cleaned.borrow_mut().clear();
        self.detours.borrow_mut().clear();
        self.replacements.set(0);
        self.handed.take();
        self.refusals.take();
        self.from.take();
    }
    /// The page that decides what is blocked. A blank window belongs to the page that opened it.
    fn owner(&self, page: &str) -> String {
        match &*self.from.borrow() {
            Some(from) if address::host(page).is_none() => from.page.clone(),
            _ => page.to_string(),
        }
    }
    /// The address that was last asked for.
    pub fn heading_for(&self) -> String {
        self.page.borrow().clone()
    }

    /// A page opened this window, no page has arrived in it, and the user hasn't done anything in it.
    pub fn untouched_window(&self) -> bool {
        self.from.borrow().is_some() && !self.touched.get() && !self.typed.get()
    }
    /// A site that sends the user back to the detour gets its way, or it would go on forever.
    fn first_time(&self, to: &String) -> bool {
        let before = self.detours.borrow();
        before.len() < 10 && !before.contains(to)
    }
    /// The hosts of the frames in this page that have another host than the page.
    pub fn frame_hosts(&self) -> Vec<String> {
        self.frames.borrow().keys().filter(|h| !h.contains(' ')).cloned().collect()
    }
    /// A navigation was cancelled, and the one to the better address hasn't started yet.
    pub fn being_replaced(&self) -> bool {
        !self.replaced.borrow().is_empty()
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        unsafe { let _ = self.controller.Close(); }
    }
}

pub fn string(get: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut p = PWSTR::null();
    if get(&mut p).is_ok() { take_pwstr(p) } else { String::new() }
}
fn flag(get: impl FnOnce(*mut BOOL) -> Result<()>) -> bool {
    let mut b = BOOL(0);
    get(&mut b).is_ok() && b.as_bool()
}

/// `proxy` is the port of the VPN's proxy on this PC. It can only be chosen when the engine starts.
/// With `strict`, nothing may use another route, which matters for the VPN but not for a speed limit.
pub fn create_environment(dir: &Path, proxy: Option<(u16, bool)>) -> Result<()> {
    // Tabs on the same site share a process; different sites stay isolated.
    // The engine would also look up the Windows user's Microsoft account by itself, outside the proxy and so outside the VPN.
    // Drakonyx has no use for that. The switch isn't documented: check for outside connections after engine updates.
    // Sites could also ask the engine for a sign-in with Google (FedCM). It has no window for that here, so they would wait for ever.
    // Without it they open Google's own page.
    // The addresses that signing in for extensions ends with are of no real site. The engine would still look for one, with the user's code
    // in the request, even if Drakonyx stops it from going there.
    let mut arguments = String::from("--process-per-site --disable-features=msOneAuthWAM,msForceOneAuthWAM,FedCm --host-resolver-rules=\"MAP *.chromiumapp.org ~NOTFOUND\"");
    if let Some((port, strict)) = proxy {
        // Devices on the home network are reached directly.
        arguments += &format!(" --proxy-server=socks5://127.0.0.1:{port} --proxy-bypass-list=10.0.0.0/8;172.16.0.0/12;192.168.0.0/16;<local>;*.local");
        if strict {
            // Video calls may not use other routes either, which would show the real address.
            arguments += " --force-webrtc-ip-handling-policy=disable_non_proxied_udp --webrtc-ip-handling-policy=disable_non_proxied_udp";
        }
    }
    let options = CoreWebView2EnvironmentOptions::default();
    unsafe {
        options.set_additional_browser_arguments(arguments);
        // Costs no memory by itself. Without it, the first extension would need the engine to start again.
        options.set_are_browser_extensions_enabled(true);
        // Crash reports stay on this PC. The engine would send them to Microsoft by itself, perhaps outside the VPN.
        options.set_is_custom_crash_reporting_enabled(true);
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            &HSTRING::from(dir.join("profile").as_path()),
            &ICoreWebView2EnvironmentOptions::from(options),
            &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(|code, env| {
                post(Ev::Environment(code.and_then(|_| env.ok_or(E_POINTER.into()))));
                Ok(())
            })),
        )
    }
}

/// Posts `Ev::EngineGone` once every process of the engine has ended.
pub fn watch_exit(env: &ICoreWebView2Environment) -> Result<()> {
    let mut token = 0i64;
    unsafe {
        env.cast::<ICoreWebView2Environment5>()?.add_BrowserProcessExited(&BrowserProcessExitedEventHandler::create(Box::new(|_, _| {
            post(Ev::EngineGone);
            Ok(())
        })), &mut token)
    }
}

pub fn create_controller(env: &ICoreWebView2Environment, hwnd: HWND, id: u32, private: bool) -> Result<()> {
    controller(env, hwnd, private, move |r| post(Ev::Controller(id, r)))
}

pub fn controller(env: &ICoreWebView2Environment, hwnd: HWND, private: bool, done: impl FnOnce(Result<ICoreWebView2Controller>) + 'static) -> Result<()> {
    let done = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |code, c| {
        done(code.and_then(|_| c.ok_or(E_POINTER.into())));
        Ok(())
    }));
    unsafe {
        let env: ICoreWebView2Environment10 = env.cast()?;
        let options = env.CreateCoreWebView2ControllerOptions()?;
        options.SetIsInPrivateModeEnabled(private)?;
        env.CreateCoreWebView2ControllerWithOptions(hwnd, &options, &done)
    }
}

pub fn attach(
    controller: ICoreWebView2Controller, id: u32, private: bool,
    shared: Rc<Shared>, shields: Rc<Shields>, guard: Rc<Guard>,
) -> Result<Live> {
    let mut token = 0i64;
    let t = &mut token;
    unsafe {
        let view = controller.CoreWebView2()?;
        shared.id.set(id);
        // Private tabs never offer to save passwords, so their pages don't report them either.
        let watch = Rc::new(webext::not_in_extensions(&watch_input(&shared, !private && guard.logins.get())));
        let c2: ICoreWebView2Controller2 = controller.cast()?;
        c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: 255, G: 255, B: 255 })?;

        view.add_NavigationStarting(&NavigationStartingEventHandler::create(Box::new({
            let (shared, shields, guard) = (shared.clone(), shields.clone(), guard.clone());
            move |view, args| {
                if let Some(args) = args {
                    let url = string(|p| args.Uri(p));
                    if handoff::external(&url) {
                        args.SetCancel(true)?;
                        // A window opened only for this has nothing to show.
                        let empty = shared.untouched_window();
                        // The site that sent the link on is the one to name, not the page that is still on screen.
                        let page = if flag(|b| args.IsRedirected(b)) { shared.page.borrow().clone() } else { view.as_ref().map(|v| string(|p| v.Source(p))).unwrap_or_default() };
                        // Whoever opened the window, or a frame in it, can send it to such a link as well. The engine doesn't tell.
                        let sure = empty || flag(|b| args.IsRedirected(b)) || !shared.opened.get() && shared.acted_in.borrow().as_ref().is_none_or(|a| Some(a) == address::origin(&page).as_ref());
                        shared.hand_over(id, url, shared.wanted(flag(|b| args.IsUserInitiated(b))), if sure { shared.owner(&page) } else { String::new() });
                        if empty {
                            post(Ev::CloseTab(id));
                        }
                        return Ok(());
                    }
                    if signed_in(id, &args, &shared)? {
                        return Ok(());
                    }
                    if let Some(own) = &*shared.panel.borrow() {
                        let url = string(|p| args.Uri(p));
                        if address::extension(&url) != Some(own) {
                            args.SetCancel(true)?;
                            if address::host(&url).is_some() {
                                post(Ev::OpenTab { url, private: false, background: false });
                            }
                            return Ok(());
                        }
                    }
                    if ad_in_blank_window(&args, &shared, &shields)? {
                        return Ok(());
                    }
                    let opened_anyway = shared.stopped.take();
                    if shared.stopped_shown.take() && !opened_anyway.is_empty() && shared.touched.get() && flag(|b| args.IsUserInitiated(b)) && *shared.page.borrow() == opened_anyway
                        && address::without_fragment(&string(|p| args.Uri(p))) == address::without_fragment(&opened_anyway) {
                        shields.pass(&opened_anyway);
                    }
                    if redirected_to_safety(id, &args, &view.as_ref().map(|v| string(|p| v.Source(p))).unwrap_or_default(), &shared, &shields, &guard)? {
                        return Ok(());
                    }
                    *shared.page.borrow_mut() = string(|p| args.Uri(p));
                    // After a form is sent on, as after most sign-ins, the page is an ordinary one, though the engine still shows this header.
                    shared.posting.set(!flag(|b| args.IsRedirected(b)) && args.RequestHeaders().is_ok_and(|h| flag(|b| h.Contains(w!("Content-Type"), b))));
                    if shared.canvas.get().full {
                        shared.canvas.set(Canvas { full: true, ..Default::default() });
                        post(Ev::Canvas(id));
                    }
                    if !flag(|b| args.IsRedirected(b)) {
                        shared.blocked.set(0);
                    }
                    if let Some(view) = view {
                        set_early_script(&view, &shared, &shields, &guard);
                    }
                    post(Ev::Loading(id, true));
                }
                Ok(())
            }
        })), t)?;

        // Opening an address counts as a click for its first seconds, so WebView2 reports pop-ups
        // the page opens by itself as wanted. This tells us about the real clicks.
        // It also reports typing, in frames too, so unsaved text is never lost.
        view.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(watch.as_str()),
            &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |_, _| {
                post(Ev::Ready(id));
                Ok(())
            })))?;
        view.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new({
            let (shared, shields, guard) = (shared.clone(), shields.clone(), guard.clone());
            move |view, args| {
                if let Some(args) = args {
                    if webext::heard(&args, &guard, Some(id)) {
                        return Ok(());
                    }
                    if let (Some(names), Some(view)) = (names_in(&args), view) {
                        // `shared.page` can be the next page already, while this one is still there.
                        let page = Some(string(|p| args.Source(p))).filter(|s| address::host(s).is_some()).unwrap_or_else(|| shared.page.borrow().clone());
                        if let Some(js) = shields.generic_script(&page, &page, &names) {
                            run(&view, &js);
                        }
                        return Ok(());
                    }
                    let white = shared.canvas.get().white;
                    let noted = note_input(&shared, &args, true);
                    if shared.canvas.get().white != white {
                        post(Ev::Canvas(id));
                    }
                    if let Some((user, pass)) = noted.filter(|_| !private) {
                        // The engine says which page sent it, so a page can't pass as another.
                        if let Some(origin) = address::origin(&string(|p| args.Source(p))) {
                            post(Ev::Login { id, login: vault::Login { origin, user, pass, used: 0 } });
                        }
                    }
                }
                Ok(())
            }
        })), t)?;
        view.add_FrameNavigationStarting(&NavigationStartingEventHandler::create(Box::new({
            let (shared, shields, guard) = (shared.clone(), shields.clone(), guard.clone());
            move |view, args| {
                if let (Some(view), Some(args)) = (view, args) {
                    let url = string(|p| args.Uri(p));
                    if handoff::external(&url) {
                        return Ok(()); // `dress_frame` knows which frame it is
                    }
                    set_frame_script(&view, &string(|p| args.Uri(p)), &shared, &shields, &guard);
                }
                Ok(())
            }
        })), t)?;
        if let Ok(v4) = view.cast::<ICoreWebView2_4>() {
            let (shared, shields, guard) = (shared.clone(), shields.clone(), guard.clone());
            v4.add_FrameCreated(&FrameCreatedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let (shared, from) = (shared.clone(), guard.clone());
                let mut token = 0i64;
                let frame = args.Frame()?;
                let _ = dress_frame(id, &frame, None, &shared, &shields, &guard);
                frame.cast::<ICoreWebView2Frame2>()?.add_WebMessageReceived(
                    &FrameWebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                        if let Some(args) = args.filter(|a| !webext::heard(a, &from, Some(id))) {
                            note_input(&shared, &args, false); // sign-ins in frames are not saved
                        }
                        Ok(())
                    })), &mut token)
            })), t)?;
        }

        view.add_ContentLoading(&ContentLoadingEventHandler::create(Box::new({
            let (shared, shields, guard) = (shared.clone(), shields.clone(), guard.clone());
            move |view, args| {
                if let Some(args) = args {
                    let mut n = 0;
                    args.NavigationId(&mut n)?;
                    // The HTTPS address answered. From here the page may take its time.
                    if n == shared.trying_id.get() && !flag(|b| args.IsErrorPage(b)) {
                        if let Some((url, _)) = shared.trying.take() {
                            *shared.worked.borrow_mut() = Some((url, Instant::now()));
                        }
                    }
                }
                shared.canvas.set(Canvas::new());
                post(Ev::Canvas(id));
                shared.touched.set(false);
                shared.clicked.set(None);
                shared.acted.set(None);
                shared.menu.set(None);
                shared.typed.set(false);
                shared.posted.set(shared.posting.take());
                shared.objects.set(false);
                shared.leaving.set(None);
                shared.again.set(false);
                shared.muted.set(false);
                post(Ev::NewPage(id));
                shared.questions.set(0);
                shared.document.set(shared.document.get().wrapping_add(1));
                shared.uploads.borrow_mut().clear();
                shared.sent.set(None);
                shared.calls.set(false);
                shared.in_call.set(None);
                shared.popups.borrow_mut().clear();
                shared.link.borrow_mut().clear();
                if let Some(view) = view {
                    let page = shared.page.borrow();
                    shared.stopped_shown.set(!page.is_empty() && *shared.stopped.borrow() == *page);
                    if address::host(&page).is_some() {
                        shared.from.take(); // it has a page of its own now
                    }
                    // Scripts registered during a navigation can miss the page they were meant for,
                    // so these run again here. They do nothing if they are already in place.
                    if address::is_extension(&page) {
                        extension_script(&page, &shared, &guard).iter().for_each(|js| run(&view, js));
                        return Ok(());
                    }
                    run(&view, &watch);
                    for js in [early_script(&page, &shields, &guard).map(|js| once(&shared, &js)), autoplay_script(&shared, &guard), shields.page_script(&page, &page, &send_names(&shared))].into_iter().flatten() {
                        run(&view, &js);
                    }
                }
                Ok(())
            }
        })), t)?;

        view.add_NavigationCompleted(&NavigationCompletedEventHandler::create(Box::new({
            let (shared, shields) = (shared.clone(), shields.clone());
            move |view, args| {
                if let Some(view) = view {
                    let ok = args.as_ref().is_some_and(|a| flag(|b| a.IsSuccess(b)));
                    shared.canvas.set(Canvas { done: Some(Instant::now()), ..shared.canvas.get() });
                    post(Ev::Canvas(id));
                    if let Some(args) = &args {
                        check_attempt(id, args, ok, &shared);
                    }
                    if ok {
                        post(Ev::Visited { id, url: string(|p| view.Source(p)), title: string(|p| view.DocumentTitle(p)) });
                    }
                    // A cancelled navigation (such as a download) leaves the old page in place.
                    *shared.page.borrow_mut() = string(|p| view.Source(p));
                    // Does nothing if it is in place already. It isn't if the filters have only just loaded.
                    let page = shared.page.borrow();
                    if let Some(js) = shields.page_script(&page, &page, &send_names(&shared)) {
                        run(&view, &js);
                    }
                }
                post(Ev::Loading(id, false));
                if shared.closing.take() {
                    post(Ev::CloseTab(id));
                }
                Ok(())
            }
        })), t)?;

        let (swapped, passed) = (Cell::new(None), shared.clone());
        view.add_SourceChanged(&SourceChangedEventHandler::create(Box::new(move |view, args| {
            if let Some(view) = view {
                let url = string(|p| view.Source(p));
                // Sites that swap pages without loading a new document.
                // Not every one of them, so a page can't push everything else out of the history.
                if args.is_some_and(|a| !flag(|b| a.IsNewDocument(b))) {
                    if swapped.get().is_none_or(|t: Instant| t.elapsed().as_secs() >= 2) {
                        swapped.set(Some(Instant::now()));
                        passed.passed.take();
                        post(Ev::Visited { id, url: url.clone(), title: String::new() });
                    } else {
                        *passed.passed.borrow_mut() = Some(url.clone()); // the last one is noted a little later
                    }
                }
                post(Ev::Url(id, url));
            }
            Ok(())
        })), t)?;
        view.add_HistoryChanged(&HistoryChangedEventHandler::create(Box::new(move |_, _| {
            post(Ev::Refresh);
            Ok(())
        })), t)?;
        view.add_DocumentTitleChanged(&DocumentTitleChangedEventHandler::create(Box::new(move |view, _| {
            if let Some(view) = view {
                post(Ev::Title(id, string(|p| view.DocumentTitle(p))));
            }
            Ok(())
        })), t)?;
        view.add_ContainsFullScreenElementChanged(&ContainsFullScreenElementChangedEventHandler::create(Box::new(move |view, _| {
            if let Some(view) = view {
                post(Ev::Fullscreen(id, flag(|b| view.ContainsFullScreenElement(b))));
            }
            Ok(())
        })), t)?;
        view.add_WindowCloseRequested(&WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
            post(Ev::CloseTab(id));
            Ok(())
        })), t)?;
        view.add_ProcessFailed(&ProcessFailedEventHandler::create(Box::new(move |_, args| {
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            if let Some(args) = args {
                args.ProcessFailedKind(&mut kind)?;
            }
            match kind {
                COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => post(Ev::EngineDied),
                COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => post(Ev::Crashed(id)),
                _ => {}
            }
            Ok(())
        })), t)?;

        let _ = view.Settings()?.SetAreHostObjectsAllowed(false);
        // The engine's own boxes lock the whole window. `App::asks` shows what a page asks in its tab instead.
        view.Settings()?.SetAreDefaultScriptDialogsEnabled(false)?;
        view.add_ScriptDialogOpening(&ScriptDialogOpeningEventHandler::create(Box::new({
            let shared = shared.clone();
            move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_SCRIPT_DIALOG_KIND::default();
                args.Kind(&mut kind)?;
                let kind = match kind {
                    COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD => AskKind::Leave,
                    COREWEBVIEW2_SCRIPT_DIALOG_KIND_CONFIRM => AskKind::Confirm,
                    COREWEBVIEW2_SCRIPT_DIALOG_KIND_PROMPT => AskKind::Text,
                    _ => AskKind::Tell,
                };
                let closing = shared.leaving.get().is_some();
                if kind != AskKind::Leave && (closing || shared.muted.get()) {
                    return Ok(()); // for the page the answer is no
                }
                let before = shared.questions.get();
                if kind != AskKind::Leave {
                    shared.questions.set(before + 1);
                }
                let deferral = args.GetDeferral()?;
                post(Ev::Asks(id, PageQuestion {
                    kind, closing: closing && kind == AskKind::Leave, again: kind != AskKind::Leave && before >= 2, since: Instant::now(),
                    host: address::host(&string(|p| args.Uri(p))).map(String::from).unwrap_or_default(),
                    text: string(|p| args.Message(p)), initial: string(|p| args.DefaultText(p)), args, deferral,
                }));
                Ok(())
            }
        })), t)?;
        view.add_PermissionRequested(&PermissionRequestedEventHandler::create(Box::new({
            let (guard, touched) = (guard.clone(), shared.clone());
            move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                args.PermissionKind(&mut kind)?;
                if kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE || kind == COREWEBVIEW2_PERMISSION_KIND_CAMERA {
                    touched.calls.set(true);
                }
                if guard.refused.borrow().contains(&kind.0) {
                    args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                    if let Ok(a) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
                        a.SetSavesInProfile(false)?; // so the site can ask again once the switch is off
                    }
                } else {
                    // The engine refuses these without asking, so the question is ours. Only after a click: many sites ask at once.
                    if kind == COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS {
                        if touched.touched.get() && flag(|b| args.IsUserInitiated(b)) {
                            args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                            post(Ev::Notify(Question { deferral: args.GetDeferral()?, args }));
                        } else {
                            args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                            if let Ok(a) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
                                a.SetSavesInProfile(false)?;
                            }
                        }
                    }
                    if !private {
                        post(Ev::Asked);
                    }
                }
                Ok(())
            }
        })), t)?;

        let keys = guard.clone();
        let (opener, guard) = (shared.clone(), guard);
        view.add_NewWindowRequested(&NewWindowRequestedEventHandler::create(Box::new(move |view, args| {
            let (Some(view), Some(args)) = (view, args) else { return Ok(()) };
            let sized = args.WindowFeatures().is_ok_and(|f| flag(|b| f.HasSize(b)));
            // Clicks inside an embedded frame (such as a sign-in button) are reported correctly.
            // Google's own button is such a frame too, but has the page around it open the window. Only for signing in: otherwise
            // a click on a video in a frame would do for an ad.
            let url = string(|p| args.Uri(p));
            let user = flag(|b| args.IsUserInitiated(b));
            let asked = opener.wanted(user) || user && (opener.acted_within(5) && security::sign_in(&url) || !from_main_frame(&args));
            args.SetHandled(true)?;
            if webext::heard_worker(&url, &guard, &view) {
                return Ok(());
            }
            if handoff::external(&url) {
                if asked {
                    opener.hand_over(id, url, true, opener.owner(&string(|p| view.Source(p))));
                }
                return Ok(());
            }
            // What is on screen counts, not what is about to load, and not the frame that asked.
            let from = Opener { page: opener.owner(&string(|p| view.Source(p))), shared: opener.clone(), document: opener.document.get() };
            // Clicks in frames within frames aren't counted, so there only the time tells.
            let again = opener.spent.get().is_some_and(|(n, t)| n == opener.clicks.get() && t.elapsed().as_millis() < 1000);
            // The engine asks for the first address of a new window before anyone can stop it. A link needs nothing from the page
            // it was on, so its window can start at the destination. Others, such as for a form, are left to `redirected_to_safety`.
            let direct = Some(&url).filter(|u| guard.detours.get() && !sized && **u == *opener.link.borrow() && shields.wanted_on(u) && shields.wanted_on(&from.page)).and_then(|u| detour::end(u));
            match security::opens(Window {
                own: security::own(&url), ad: shields.ad_window(&url, &from.page) || direct.as_ref().is_some_and(|d| shields.ad_window(d, &from.page)), free: guard.free(&from.page) || address::is_extension(&from.page), asked, again, ctrl: opener.middle.get() || crate::ctrl_down() && !crate::shift_down(), sized,
            }) {
                Some(background) => {
                    opener.spent.set(Some((opener.clicks.get(), Instant::now())));
                    let (url, pop_up) = match direct {
                        Some(to) => (to, PopUp { waiting: None, from }),
                        None => (url, PopUp::new(&args, from)?),
                    };
                    post(Ev::PopUp { opener: id, url, private, background, sized, pop_up });
                }
                None => from.refuse(url),
            }
            Ok(())
        })), t)?;

        // Whatever got past the above: the engine never starts a program itself.
        if let Ok(v18) = view.cast::<ICoreWebView2_18>() {
            v18.add_LaunchingExternalUriScheme(&LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| match args {
                Some(args) => args.SetCancel(true),
                None => Ok(()),
            })), t)?;
        }

        if let (Ok(v11), false) = (view.cast::<ICoreWebView2_11>(), private) {
            let shared = shared.clone();
            v11.add_ContextMenuRequested(&ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
                if let (Some(args), Some(name)) = (args, shared.offered.take()) {
                    let _ = webext::pick(&args, &name);
                    post(Ev::Plugins(News::Picked));
                }
                Ok(())
            })), t)?;
        }

        if let Ok(v11) = view.cast::<ICoreWebView2_11>() {
            let shared = shared.clone();
            v11.add_ContextMenuRequested(&ContextMenuRequestedEventHandler::create(Box::new(move |_, _| {
                shared.menu.set(Some(Instant::now()));
                Ok(())
            })), t)?;
        }

        if let Ok(v25) = view.cast::<ICoreWebView2_25>() {
            let shared = shared.clone();
            v25.add_SaveAsUIShowing(&SaveAsUIShowingEventHandler::create(Box::new(move |_, _| {
                shared.menu.set(Some(Instant::now()));
                Ok(())
            })), t)?;
        }

        if let Ok(v4) = view.cast::<ICoreWebView2_4>() {
            let shared = shared.clone();
            v4.add_DownloadStarting(&DownloadStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let operation = args.DownloadOperation()?;
                args.SetHandled(true)?; // Drakonyx shows it
                let before = shared.goes_on(&operation);
                let deferral = if before.is_some() || shared.was_asked() { None } else { Some(args.GetDeferral()?) };
                shared.downloads.set(shared.downloads.get() + 1);
                if shared.untouched_window() {
                    shared.fetched.set(true);
                    post(Ev::Fetching { id, empty: false });
                }
                let finished = Rc::new(Cell::new(false));
                shared.asking.borrow_mut().retain(|over| !over.get());
                shared.asking.borrow_mut().push(finished.clone());
                if let Some(deferral) = deferral {
                    post(Ev::Save(Save { operation: operation.clone(), deferral, args: args.clone(), shared: shared.clone(), finished: finished.clone(), answered: Cell::new(false), private }));
                } else if let Some(before) = before {
                    let _ = args.SetResultFilePath(&HSTRING::from(before.path().as_path()));
                    post(Ev::GoesOn(before, Fetch::new(&operation, &shared, &finished)));
                } else {
                    post(Ev::Fetched(Fetch::new(&operation, &shared, &finished), private));
                }
                let shared = Rc::downgrade(&shared); // which has the operation itself
                let mut token = 0i64;
                operation.add_StateChanged(&StateChangedEventHandler::create(Box::new(move |op, _| {
                    let (mut state, mut why) = (COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS, COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE);
                    if let Some(op) = op {
                        op.State(&mut state)?;
                        op.InterruptReason(&mut why)?;
                    }
                    if state == COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED && why == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED {
                        return Ok(()); // it still needs its page
                    }
                    let Some(shared) = shared.upgrade() else { return Ok(()) };
                    if state != COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS && !finished.replace(true) {
                        shared.downloads.set(shared.downloads.get().saturating_sub(1));
                    } else if state == COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS && finished.replace(false) {
                        shared.downloads.set(shared.downloads.get() + 1); // the user tries again
                    }
                    Ok(())
                })), &mut token)
            })), t)?;
        }

        if let Ok(v15) = view.cast::<ICoreWebView2_15>() {
            v15.add_FaviconChanged(&FaviconChangedEventHandler::create(Box::new(move |view, _| {
                let Some(view) = view else { return Ok(()) };
                let (url, page) = (string(|p| view.Source(p)), view.clone());
                view.cast::<ICoreWebView2_15>()?.GetFavicon(COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG,
                    &GetFaviconCompletedHandler::create(Box::new(move |_, stream| {
                        // Without the address if the tab has moved on, so another site can't get this icon.
                        let url = if string(|p| page.Source(p)) == url { url.clone() } else { String::new() };
                        post(Ev::Favicon { id, url, png: stream.map(|s| read(&s)).unwrap_or_default() });
                        Ok(())
                    })))
            })), t)?;
        }

        controller.add_GotFocus(&FocusChangedEventHandler::create(Box::new(move |_, _| {
            post(Ev::Focused(id));
            Ok(())
        })), t)?;
        if let Ok(v8) = view.cast::<ICoreWebView2_8>() {
            v8.add_IsDocumentPlayingAudioChanged(&IsDocumentPlayingAudioChangedEventHandler::create(Box::new(|_, _| {
                post(Ev::Refresh);
                Ok(())
            })), t)?;
        }

        let pressed = shared.clone();
        controller.add_AcceleratorKeyPressed(&AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let (mut kind, mut key) = (COREWEBVIEW2_KEY_EVENT_KIND::default(), 0);
            args.KeyEventKind(&mut kind)?;
            args.VirtualKey(&mut key)?;
            if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN {
                // Pages have the engine's own find bar, zoom and tools.
                if let Some(cmd) = Cmd::from_key(key).filter(|c| !matches!(c, Cmd::Find | Cmd::Zoom(_) | Cmd::DevTools)) {
                    // As in other browsers, the page may use these itself. Its script tells if it didn't. It has to have shown that it works.
                    if let (true, true, Ok(a)) = (cmd.page_first(), pressed.touched.get(), args.cast::<ICoreWebView2AcceleratorKeyPressedEventArgs2>()) {
                        let mut held = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
                        let _ = args.PhysicalKeyStatus(&mut held);
                        if !(held.WasKeyDown.as_bool() && cmd.once()) {
                            pressed.offered_key.set(Some((cmd, Instant::now())));
                            windows::Win32::UI::WindowsAndMessaging::SetTimer(None, 0, UNANSWERED.as_millis() as u32, Some(unanswered));
                        }
                        return a.SetIsBrowserAcceleratorKeyEnabled(false);
                    }
                    args.SetHandled(true)?;
                    let mut held = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
                    let _ = args.PhysicalKeyStatus(&mut held);
                    if !(held.WasKeyDown.as_bool() && cmd.once()) {
                        post(Ev::PageKey(id, cmd));
                    }
                } else if let Some(s) = webext::shortcut(&keys, key).filter(|_| !private && Cmd::from_key(key).is_none()) {
                    args.SetHandled(true)?;
                    let mut held = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
                    let _ = args.PhysicalKeyStatus(&mut held);
                    if !held.WasKeyDown.as_bool() {
                        post(Ev::Plugins(News::Shortcut(s)));
                    }
                }
            }
            Ok(())
        })), t)?;

        Ok(Live { controller, view })
    }
}

/// Installs blocking, then opens the tab's page. A page that asked for this window gets it first,
/// because the engine forgets request handlers that were added before that.
pub fn open_first(env: &ICoreWebView2Environment, live: &Live, shared: Rc<Shared>, shields: Rc<Shields>, guard: &Guard, pop_up: Option<PopUp>, url: &str) -> Result<()> {
    let script = extension_script(url, &shared, guard);
    let view = &live.view;
    let mut token = 0i64;
    let t = &mut token;
    if let Some(p) = &pop_up {
        *shared.from.borrow_mut() = Some(p.from.clone());
    }
    let waiting = pop_up.filter(|p| p.open_in(view).is_ok());
    let (wired, blocking) = (shared.clone(), shields.clone());
    unsafe {
        // Includes requests from workers and cross-site frames where the runtime supports it.
        let every = HSTRING::from("*");
        match view.cast::<ICoreWebView2_22>() {
            Ok(v) => v.AddWebResourceRequestedFilterWithRequestSourceKinds(&every,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL)?,
            Err(_) => view.AddWebResourceRequestedFilter(&every, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?,
        }
        let env = env.clone();
        view.add_WebResourceRequested(&WebResourceRequestedEventHandler::create(Box::new(move |view, args| {
            let Some(args) = args else { return Ok(()) };
            let url = string(|p| args.Request().and_then(|r| r.Uri(p)));
            // Asks sites not to sell or share data. Some places require them to respect it.
            let _ = args.Request().and_then(|r| r.Headers()).and_then(|h| h.SetHeader(w!("Sec-GPC"), w!("1")));
            let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
            args.ResourceContext(&mut context)?;
            if context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT && address::without_fragment(&url) == *shared.replaced.borrow() {
                return args.SetResponse(&env.CreateWebResourceResponse(None, 403, &HSTRING::from("Replaced"), &HSTRING::new())?);
            }
            let page = shared.page.borrow();
            if context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT && args.Request().is_ok_and(|r| sends_much(&r)) {
                shared.sent.set(Some(Instant::now()));
            }
            let kind = match context {
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => {
                    if address::without_fragment(&page) == address::without_fragment(&url) { // the page itself
                        if shields.stops(&url) {
                            shared.stopped.borrow_mut().clone_from(&page);
                            let headers = "Content-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'";
                            args.SetResponse(&env.CreateWebResourceResponse(SHCreateMemStream(Some(stopped_page(&url).as_bytes())).as_ref(), 403,
                                &HSTRING::from("Blocked"), &HSTRING::from(headers))?)?;
                        }
                        return Ok(());
                    }
                    "subdocument"
                }
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => "script",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => "image",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => "stylesheet",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => "font",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => "media",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => "websocket",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => "ping",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_CSP_VIOLATION_REPORT => "csp_report",
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST
                | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH
                | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_EVENT_SOURCE => "xmlhttprequest",
                _ => "other",
            };
            let owner = shared.owner(&page);
            // The lists go by the document that asks. That is a frame if the request says it comes from one.
            let asker = string(|p| args.Request().and_then(|r| r.Headers()).and_then(|h| h.GetHeader(w!("Referer"), p)));
            let from = if address::host(&asker).is_some_and(|h| shared.frames.borrow().contains_key(&h)) { &asker } else { &owner };
            let method = string(|p| args.Request().and_then(|r| r.Method(p)));
            let response = match shields.check_from(&url, &owner, from, kind, &method) {
                Verdict::Allow => {
                    if let (true, Some(view)) = (kind == "xmlhttprequest" && args.Request().is_ok_and(|r| sends_much(&r)), view) {
                        note_upload(&view, &shared, url);
                    }
                    return Ok(());
                }
                Verdict::Block if kind == "subdocument" => {
                    if let Some(view) = view {
                        run(&view, &shields::collapse_script(&url));
                    }
                    env.CreateWebResourceResponse(None, 403, &HSTRING::from("Blocked"), &HSTRING::new())?
                }
                Verdict::Block => env.CreateWebResourceResponse(None, 403, &HSTRING::from("Blocked"), &HSTRING::new())?,
                Verdict::Replace(mime, body) => {
                    let headers = format!("Content-Type: {mime}\r\nAccess-Control-Allow-Origin: *");
                    env.CreateWebResourceResponse(SHCreateMemStream(Some(&body)).as_ref(), 200, &HSTRING::from("OK"), &HSTRING::from(headers))?
                }
            };
            args.SetResponse(&response)?;
            shared.blocked.set(shared.blocked.get() + 1);
            post(Ev::Refresh);
            Ok(())
        })), t)?;
    }
    match waiting {
        Some(p) => add_wire(view, &wired, blocking, p), // its page starts loading once that is there
        // Its first scripts already use what Drakonyx adds, so that has to be there before.
        None if address::is_extension(url) => unsafe {
            let (view, url) = (view.clone(), HSTRING::from(url));
            let js = script.unwrap_or_default();
            view.clone().AddScriptToExecuteOnDocumentCreated(&HSTRING::from(js), &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |_, _| view.Navigate(&url))))?;
        },
        None => live.navigate(url),
    }
    Ok(())
}

/// Another way for our scripts to reach Drakonyx. If a page opens a window for another page of its site, that page gets the
/// window as the engine made it, blank, and what `postMessage` there belonged to is gone. This stays with the window.
/// Anything in the page can see it, so messages carry a key that is good for this tab only, and it isn't for passwords.
fn add_wire(view: &ICoreWebView2, shared: &Rc<Shared>, shields: Rc<Shields>, page: PopUp) {
    shared.opened.set(true);
    let mut token = 0i64;
    unsafe {
        if let Ok(r) = view.GetDevToolsProtocolEventReceiver(w!("Runtime.bindingCalled")) {
            let (view, shared) = (view.clone(), shared.clone());
            let _ = r.add_DevToolsProtocolEventReceived(&DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                let call: serde_json::Value = args.and_then(|a| serde_json::from_str(&string(|p| a.ParameterObjectAsJson(p))).ok()).unwrap_or_default();
                let (Some(wire), Some(text)) = (shared.wire.get(), call["payload"].as_str()) else { return Ok(()) };
                if call["name"] != wire.as_str() {
                    return Ok(());
                }
                if let Some(names) = text.strip_prefix(names_key()) {
                    let page = shared.page.borrow().clone();
                    if let Some(js) = shields.generic_script(&page, &page, names) {
                        run(&view, &js);
                    }
                } else if let Some(m) = text.strip_prefix(wire.as_str()) {
                    let white = shared.canvas.get().white;
                    let _ = note(&shared, m, &string(|p| view.Source(p)), true);
                    if shared.canvas.get().white != white {
                        post(Ev::Canvas(shared.id.get()));
                    }
                }
                Ok(())
            })), &mut token);
        }
    }
    let page = RefCell::new(Some(page));
    tools::ask(view, "Runtime.addBinding", serde_json::json!({ "name": wire(shared) }), move |_| drop(page.take()));
}

fn wire(shared: &Shared) -> &str {
    use std::hash::{BuildHasher, RandomState};
    shared.wire.get_or_init(|| format!("_{:x}{:x}", RandomState::new().hash_one(1), RandomState::new().hash_one(2)))
}

/// Whether a request carries a file or something else that takes a while to send.
fn sends_much(request: &ICoreWebView2WebResourceRequest) -> bool {
    unsafe {
        if !matches!(string(|p| request.Method(p)).as_str(), "POST" | "PUT" | "PATCH") {
            return false;
        }
        let mut about = STATSTG::default();
        // A body whose size the engine can't tell is taken for a file.
        request.Content().is_ok_and(|c| c.Stat(&mut about, STATFLAG_NONAME).is_err() || about.cbSize >= 128 * 1024)
    }
}

fn note_upload(view: &ICoreWebView2, shared: &Rc<Shared>, url: String) {
    shared.sent.set(Some(Instant::now()));
    if shared.watching_uploads.replace(true) {
        return shared.uploads.borrow_mut().push((url, Instant::now()));
    }
    // The end of this first one isn't told, as nobody listened when it started. The engine goes on sending it even
    // while the page sleeps, so this is for what the page does after it.
    shared.uploaded.set(Some(Instant::now() + std::time::Duration::from_secs(45)));
    let shared = shared.clone();
    let mut token = 0i64;
    let _ = view.cast::<ICoreWebView2_2>().and_then(|v| unsafe {
        v.add_WebResourceResponseReceived(&WebResourceResponseReceivedEventHandler::create(Box::new(move |_, args| {
            let mut uploads = shared.uploads.borrow_mut();
            if let (false, Some(args)) = (uploads.is_empty(), args) {
                let url = string(|p| args.Request().and_then(|r| r.Uri(p)));
                if let Some(i) = uploads.iter().position(|u| u.0 == url) {
                    uploads.remove(i);
                    shared.uploaded.set(Some(Instant::now()));
                }
            }
            Ok(())
        })), &mut token)
    });
}

impl Shared {
    /// It began to send a file not long ago. The end isn't always told, so this lasts longer than `uploading`.
    pub fn sent_much(&self) -> bool {
        self.sent.get().is_some_and(|t| t.elapsed().as_secs() < 1800)
    }

    fn clicked_within(&self, seconds: u64) -> bool {
        self.clicked.get().is_some_and(|t| t.elapsed().as_secs() < seconds)
    }

    /// Has the user asked about a link for another program. A page gets one question for each click, and one without any.
    fn hand_over(&self, id: u32, url: String, asked: bool, page: String) {
        // Whatever the page does meanwhile, such as loading itself again: the next question takes another click.
        if self.handed.replace(Some(self.clicks.get())) == Some(self.clicks.get()) {
            return;
        }
        post(Ev::HandOver { id, url, asked, page });
    }

    /// The engine's word that the user wanted something is only good after a real click: opening an address counts as one
    /// for a moment. A window that a page opened took one there, until it has a page.
    fn wanted(&self, user: bool) -> bool {
        user && (self.touched.get() || self.untouched_window())
    }

    /// The page says so every 20 seconds, but the timers of hidden pages may run only once a minute.
    pub fn in_call(&self) -> bool {
        self.in_call.get().is_some_and(|t| t.elapsed().as_secs() < 130)
    }

    /// Whether the engine asked the user already where to save this, as it does for "Save as". That counts for one download.
    fn was_asked(&self) -> bool {
        // The click that opens the menu may be told just after it.
        self.menu.take().is_some_and(|m| m.elapsed().as_secs() < 300 && self.acted.get().is_none_or(|a| a < m + Duration::from_millis(400)))
    }

    /// After its connection broke, the engine goes on with a download as if it were another one, and never says that the first has ended.
    /// Gives the first, which counts as ended now.
    fn goes_on(self: &Rc<Self>, op: &ICoreWebView2DownloadOperation) -> Option<Fetch> {
        let url = |op: &ICoreWebView2DownloadOperation| string(|p| unsafe { op.Uri(p) });
        self.fetches.borrow_mut().retain(|f| !f.1.get());
        if !broke(op) {
            return None; // a new one
        }
        let first = {
            let all = self.fetches.borrow();
            // The same address may be downloaded twice. Both objects of one download know the same number of bytes.
            let bytes = |op: &ICoreWebView2DownloadOperation| {
                let mut n = 0;
                unsafe { let _ = op.BytesReceived(&mut n); }
                n
            };
            let whole = |op: &ICoreWebView2DownloadOperation| {
                let mut n = 0;
                unsafe { let _ = op.TotalBytesToReceive(&mut n); }
                n > 0 && bytes(op) >= n
            };
            let same: Vec<_> = all.iter().filter(|f| f.0 != *op && broke(&f.0) && !whole(&f.0) && url(&f.0) == url(op)).collect();
            let (op, finished) = same.iter().find(|f| bytes(&f.0) == bytes(op)).or(if same.len() == 1 { same.first() } else { None })?;
            Fetch(op.clone(), self.clone(), finished.clone())
        };
        first.settle();
        Some(first)
    }

    fn acted_within(&self, seconds: u64) -> bool {
        self.acted.get().is_some_and(|t| t.elapsed().as_secs() < seconds)
    }

    /// The user did something in the page, so it may have something to lose.
    pub fn used(&self) -> bool {
        self.typed.get() || self.acted.get().is_some()
    }

    /// Whether a site has a frame in this page.
    pub fn has_frame_of(&self, host: &str) -> bool {
        self.frames.borrow().contains_key(host)
    }

    /// The page is sending a file, or was a moment ago. One that never gets an answer counts for half an hour.
    pub fn uploading(&self) -> bool {
        self.uploads.borrow().iter().any(|u| u.1.elapsed().as_secs() < 1800) || self.uploaded.get().is_some_and(|t| t.elapsed().as_secs() < 15)
    }
}

/// The address that signing in ends with holds the key to the user's account there. It goes to the extension that asked, and nowhere else.
/// In any other tab it leads nowhere, and never shows up as that tab's address.
fn signed_in(tab: u32, args: &ICoreWebView2NavigationStartingEventArgs, shared: &Shared) -> Result<bool> {
    let url = string(|p| unsafe { args.Uri(p) });
    if !address::is_any_answer(&url) {
        return Ok(false);
    }
    unsafe { args.SetCancel(true)?; }
    *shared.replaced.borrow_mut() = address::without_fragment(&url).to_string();
    if let Some(s) = shared.sign_in.borrow_mut().as_mut().filter(|s| address::is_answer(&url, &s.id)) {
        if let Some(ticket) = s.ticket.take() {
            post(Ev::Plugins(News::Signed { tab, id: s.id.clone(), ticket, url }));
        }
    }
    Ok(true)
}

/// Stops a window from going on to an ad, and closes it. That is looked at until its first page arrives, redirects included.
fn ad_in_blank_window(args: &ICoreWebView2NavigationStartingEventArgs, shared: &Shared, shields: &Shields) -> Result<bool> {
    let url = string(|p| unsafe { args.Uri(p) });
    if address::host(&url).is_none() {
        return Ok(false);
    }
    let Some(from) = shared.from.borrow().clone().filter(|f| shields.ad_window(&url, &f.page)) else { return Ok(false) };
    unsafe { args.SetCancel(true)?; }
    *shared.replaced.borrow_mut() = address::without_fragment(&url).to_string();
    from.refuse(url);
    // If the user is busy in it, it stays, blank.
    if !shared.touched.get() && !shared.typed.get() {
        shared.closing.set(true);
    }
    Ok(true)
}

/// Shown in place of a page that is on the block lists.
fn stopped_page(url: &str) -> String {
    let text = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;");
    format!("<!doctype html><meta charset=utf-8><meta name=color-scheme content=\"light dark\"><title>Blocked</title>\
        <style>body{{font:16px/1.5 'Segoe UI',sans-serif;max-width:34em;margin:18vh auto;padding:0 1em;overflow-wrap:anywhere}}</style>\
        <h1>Drakonyx blocked this page</h1><p><b>{}</b> is on a list of advertising, tracking or dangerous sites.\
        <p>If you trust it, you can <a href=\"{}\">open it anyway</a>.", text(&address::host(url).unwrap_or_default()), text(address::without_fragment(url)))
}

/// Cancels a navigation that should go to a better address, and posts that address.
fn redirected_to_safety(id: u32, args: &ICoreWebView2NavigationStartingEventArgs, showing: &str, shared: &Shared, shields: &Shields, guard: &Guard) -> Result<bool> {
    unsafe {
        let url = string(|p| args.Uri(p));
        shared.replaced.borrow_mut().clear();
        if shared.trying.borrow().as_ref().is_some_and(|t| t.0 == url) {
            let mut n = 0;
            args.NavigationId(&mut n)?;
            shared.trying_id.set(n);
            // The wait counts from here: the attempt may have been held up by an open question.
            if let Some(t) = shared.trying.borrow_mut().as_mut() {
                t.1 = Instant::now();
            }
        } else if !flag(|b| args.IsRedirected(b)) {
            // Something else was opened meanwhile, so how the attempt ends no longer matters.
            shared.trying.take();
            shared.trying_id.set(0);
        }
        // A form that was sent can't be sent again to another address.
        if args.RequestHeaders().is_ok_and(|h| flag(|b| h.Contains(w!("Content-Type"), b))) {
            return Ok(false);
        }
        // Before anything of the detour is asked for. The destination comes through here as well, and through every other check.
        if guard.detours.get() && shields.wanted_on(&url) && shields.wanted_on(&shared.owner(showing)) {
            if let Some(to) = detour::end(&url).filter(|to| shared.first_time(to)) {
                args.SetCancel(true)?;
                *shared.replaced.borrow_mut() = address::without_fragment(&url).to_string();
                shared.detours.borrow_mut().push(to.clone());
                post(Ev::Instead(id, to));
                return Ok(true);
            }
        }
        if guard.https.get() && address::host(&url).is_some_and(|h| !guard.plain.borrow().contains(&h)) {
            if let Some(safe) = security::upgraded(&url) {
                let safe = security::cleaned(&safe).filter(|_| shields.wanted_on(&url)).unwrap_or(safe);
                args.SetCancel(true)?;
                *shared.replaced.borrow_mut() = address::without_fragment(&url).to_string();
                // A loop is quick. A page that refreshes itself now and then is not one.
                if shared.replaced_at.replace(Some(Instant::now())).is_none_or(|t| t.elapsed().as_secs() >= 30) {
                    shared.replacements.set(0);
                }
                // The HTTPS address leads straight back here: this site only works without it.
                // It may do so in the answer, or with a script once the page is open.
                let forced = flag(|b| args.IsRedirected(b)) && shared.trying.borrow().as_ref().is_some_and(|t| t.0 == safe)
                    || shared.replacements.get() >= 8
                    || !(shared.touched.get() && flag(|b| args.IsUserInitiated(b))) && shared.worked.borrow().as_ref().is_some_and(|w| w.0 == safe && w.1.elapsed().as_secs() < 3);
                if forced {
                    shared.trying.take();
                    post(Ev::NoHttps { id, url });
                } else {
                    shared.replacements.set(shared.replacements.get() + 1);
                    shared.gave_up.set(false);
                    shared.trying_id.set(0);
                    *shared.trying.borrow_mut() = Some((safe.clone(), Instant::now()));
                    post(Ev::Instead(id, safe));
                }
                return Ok(true);
            }
        }
        if !flag(|b| args.IsRedirected(b)) && shields.wanted_on(&url) {
            if let Some(clean) = security::cleaned(&url).filter(|c| *c != *shared.cleaned.borrow()) {
                args.SetCancel(true)?;
                *shared.replaced.borrow_mut() = address::without_fragment(&url).to_string();
                shared.cleaned.borrow_mut().clone_from(&clean);
                post(Ev::Instead(id, clean));
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// After the HTTPS form of an address was tried: did it work?
fn check_attempt(id: u32, args: &ICoreWebView2NavigationCompletedEventArgs, ok: bool, shared: &Shared) {
    let (mut n, mut status) = (0, COREWEBVIEW2_WEB_ERROR_STATUS::default());
    unsafe {
        let _ = args.NavigationId(&mut n);
        let _ = args.WebErrorStatus(&mut status);
    }
    if n != shared.trying_id.get() {
        return;
    }
    let Some((url, _)) = shared.trying.take() else { return };
    let gave_up = shared.gave_up.take();
    if ok {
        return;
    }
    let unrelated = [COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED, COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED, COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED,
        COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED];
    if gave_up || !unrelated.contains(&status) {
        // An answer with an error page also counts as not ok, but then HTTPS itself worked.
        let mut code = 0;
        if let Ok(a) = args.cast::<ICoreWebView2NavigationCompletedEventArgs2>() {
            unsafe { let _ = a.HttpStatusCode(&mut code); }
        }
        if code == 0 {
            post(Ev::NoHttps { id, url: url.replacen("https://", "http://", 1) });
        }
    }
}

/// How long a page has to tell whether it used a shortcut. Frames without scripts can't.
pub const UNANSWERED: Duration = Duration::from_millis(700);

unsafe extern "system" fn unanswered(_: HWND, _: u32, timer: usize, _: u32) {
    unsafe { let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(None, timer); }
    post(Ev::Unanswered);
}

/// Wraps a script so that it runs only once per document. The marker depends on the script, so one
/// left over from the previous site can't stand in for another, and on a random key, so that
/// websites can't look for it.
fn once(shared: &Shared, js: &str) -> String {
    once_in("window", shared, js)
}

/// `place` is what the script marks: the window, or the document if it must run again in each. The first page in a window that
/// another page of its site opened keeps the window of the blank one before it, but what that one used to reach Drakonyx is dead.
fn once_in(place: &str, shared: &Shared, js: &str) -> String {
    use std::hash::{BuildHasher, RandomState};
    // Another one in every tab, or sites could tell by it that they have the same visitor.
    if shared.mark.get() == 0 {
        shared.mark.set(RandomState::new().hash_one(1));
    }
    // The engine gives the scriptlets of a site in another order each time, which doesn't make it another script.
    let mut lines: Vec<&str> = js.lines().collect();
    lines.sort_unstable();
    let name = format!("_{:x}", std::hash::BuildHasherDefault::<std::hash::DefaultHasher>::default().hash_one((shared.mark.get(), lines)));
    format!("if(!{place}.{name}){{Object.defineProperty({place},'{name}',{{value:1}});{js}}}")
}

/// Reports real clicks (for pop-ups), typing (so unsaved text is never unloaded), and sign-ins if `logins` is on.
fn watch_input(shared: &Shared, logins: bool) -> String {
    // Strict, and with nothing in the listeners that a page can replace: otherwise it could get hold of them, and of the key.
    // A page can prepare the window of a frame before our script gets there, so what frames say is good for less: see `note`.
    once_in("(top===window?document:window)", shared, &("(()=>{'use strict';const w=window.chrome?.webview,p=w&&w.postMessage.bind(w);try{".to_string() + "Object.defineProperty(Navigator.prototype,'globalPrivacyControl',{get:()=>true,configurable:true,enumerable:true})}catch{}\
        const o={capture:true,once:true,passive:true},{apply,getOwnPropertyDescriptor:own}=Reflect,path=Event.prototype.composedPath,again=own(KeyboardEvent.prototype,'repeat').get,to=own(HTMLAnchorElement.prototype,'href').get,\
        q=top===window&&window['WIRE'],s=typeof q==='function'?m=>{try{q('WIRE'+m)}catch{}}:m=>{try{p((top===window?'KEY':'INNER')+m)}catch{}};if(q)try{Object.defineProperty(window,'WIRE',{enumerable:false})}catch{}addEventListener('auxclick',e=>{if(e.isTrusted&&e.button===1)s('middle')},{capture:true,passive:true});addEventListener('input',()=>s('typed'),o);\
        for(const n of['drop','paste'])addEventListener(n,e=>{if(e.isTrusted)s('typed')},{capture:true,passive:true});\
        for(const n of['pointerdown','keydown']){if(top===self)addEventListener(n,e=>{if(e.isTrusted)s('touched')},o);\
        addEventListener(n,e=>{if(e.isTrusted&&!(n==='keydown'&&apply(again,e,[])))s(n==='keydown'?'key':'click')},{capture:true,passive:true})}\
        {const get=(o,n)=>own(o.prototype,n).get,used=get(Event,'defaultPrevented'),code=get(KeyboardEvent,'keyCode'),mods=['ctrlKey','shiftKey','altKey'].map(n=>get(KeyboardEvent,n)),wait=setTimeout;\
        addEventListener('keydown',e=>{if(!e.isTrusted||apply(again,e,[]))return;const c=apply(code,e,[]),a=apply(mods[0],e,[]),b=apply(mods[1],e,[]),d=apply(mods[2],e,[]);if(a||d||c>111&&c<124)\
        wait(()=>s(apply(used,e,[])?'used':'unused '+c+' '+(a|0)+(b|0)+(d|0)),0)},{capture:true,passive:true})}\
        CANVAS\
        CALLS\
        try{delete window.documentPictureInPicture}catch{}\
        for(const n of['click','auxclick','contextmenu'])addEventListener(n,e=>{if(!e.isTrusted)return;const all=apply(path,e,[]);\
        for(let i=0;i<all.length;i++){let a;try{a=apply(to,all[i],[])}catch{continue}if(a){if(a.length<8000)s('link '+a);return}}},{capture:true,passive:true})" + ";" + &if logins { vault::capture_script("s") } else { String::new() } + "})()").replace("CANVAS", CANVAS).replace("CALLS", include_str!("../assets/calls.js")).replace("KEY", &keys(shared).0).replace("INNER", &keys(shared).1).replace("WIRE", wire(shared)))
}

const LINK: &str = "link ";
const UNUSED: &str = "unused ";
const BARE: &str = "bare";
const FULL: &str = "full";

/// What is behind a page. Dark while it loads, so that it doesn't start with a white flash, and white after that, which
/// pages without a background count on.
#[derive(Clone, Copy, Default)]
pub struct Canvas {
    pub white: bool,
    /// The page covers it, so it can be dark again as soon as the next one is asked for.
    full: bool,
    /// When its content began to arrive, and when it had loaded.
    began: Option<Instant>,
    done: Option<Instant>,
}
impl Canvas {
    pub fn new() -> Self {
        Canvas { began: Some(Instant::now()), ..Default::default() }
    }
    /// Pages say themselves when they need white. This is for those that can't, or change later on. Apps get some time to appear.
    pub fn settle(self) -> Self {
        let past = |t: Option<Instant>, secs| t.is_some_and(|t| t.elapsed() >= Duration::from_secs(secs));
        Canvas { white: self.white || past(self.done, 3) || past(self.began, 10), ..self }
    }
}

/// Tells when the page has something to read but no background of its own, and once loaded, whether it has one.
/// Uses nothing that a page could have replaced meanwhile to see what this does.
const CANVAS: &str = "if(top===self)try{const css=getComputedStyle,frame=requestAnimationFrame,wait=setTimeout,at=Document.prototype.elementFromPoint,\
    parts=c=>{const o=[];let n='';if(c[0]!=='r')return o;for(let i=0;i<=c.length;i++){const k=c[i];if(k>='0'&&k<='9'||k==='.')n+=k;else if(n){o[o.length]=+n;n=''}}return o},\
    solid=e=>{const c=css(e).backgroundColor,p=parts(c);return p.length?p.length<4||p[3]===1:c!=='transparent'},\
    clear=e=>!solid(e)&&css(e).backgroundImage==='none',\
    bare=()=>{const h=document.documentElement,b=document.body;if(!h||!b||!clear(h)||!clear(b))return false;const p=parts(css(b).color);return!p.length||p[0]*.3+p[1]*.6+p[2]*.1<200},\
    text=b=>{for(let n=b.firstChild;n;n=n.nextSibling)if(n.nodeType===3)for(let i=0;i<n.data.length&&i<200;i++)if(n.data[i]>' ')return true;return false},\
    open=()=>{const b=document.body;for(let i=0;i<18;i++){const y=i/3|0;\
    let e=apply(at,document,[i%3?innerWidth*(i%3*.3):20,y<2?20+y*25:innerHeight*(y*.22-.3)]);if(!e||e===b||e===document.documentElement)continue;\
    for(;e&&e!==b;e=e.parentElement){const t=e.tagName;if(!clear(e)||t==='IMG'||t==='VIDEO'||t==='CANVAS'||t==='IFRAME')break}if(!e||e===b)return true}return text(b)};\
    let told=false,n=0;const step=()=>{try{if(!told&&bare()&&open()){told=true;s('bare')}}catch{}if(!told&&++n<400)frame(step)};frame(step);\
    const full=()=>{try{const b=document.body;if(solid(document.documentElement)||b&&solid(b))s('full');else if(bare()&&open())s('bare')}catch{}};\
    addEventListener('load',()=>{wait(full,100);wait(full,1000)},{once:true});addEventListener('pageshow',e=>{if(e.persisted){told=false;n=0;step();full()}})}catch{}";

/// Marks our own messages, so a website can't claim that the user clicked.
/// Others in every tab, so whatever gets hold of them can only pretend to be itself.
fn keys(shared: &Shared) -> &(String, String) {
    use std::hash::{BuildHasher, RandomState};
    let key = || format!("{:x}{:x} ", RandomState::new().hash_one(1), RandomState::new().hash_one(2));
    shared.keys.get_or_init(|| (key(), key()))
}

/// Returns the user name and password if the message is about a sign-in.
fn note_input(shared: &Shared, args: &ICoreWebView2WebMessageReceivedEventArgs, top: bool) -> Option<(String, String)> {
    let text = string(|p| unsafe { args.TryGetWebMessageAsString(p) });
    text.strip_prefix(if top { &keys(shared).0 } else { &keys(shared).1 }.as_str()).and_then(|m| note(shared, m, &string(|p| unsafe { args.Source(p) }), top))
}

/// `from` is the address of the page or frame that says so, and `top` whether it is the page.
fn note(shared: &Shared, message: &str, from: &str, top: bool) -> Option<(String, String)> {
    let own = shared.quiet.get().is_some_and(|t| Instant::now() < t); // Drakonyx's click, not the user's
    match message {
        "click" | "touched" if own => {}
        m if own && m.starts_with(LINK) => {}
        "touched" | BARE | FULL if !top => {}
        "used" => { shared.offered_key.take(); }
        "typed" => shared.typed.set(true),
        "middle" => shared.middle.set(true),
        "call" => shared.in_call.set(Some(Instant::now())),
        BARE => shared.canvas.set(Canvas { white: true, ..shared.canvas.get() }),
        FULL => shared.canvas.set(Canvas { full: true, ..shared.canvas.get() }),
        what @ ("click" | "key") => {
            shared.clicks.set(shared.clicks.get().wrapping_add(1));
            shared.acted.set(Some(Instant::now()));
            shared.middle.set(false);
            *shared.acted_in.borrow_mut() = address::origin(from);
            if what == "click" {
                shared.clicked.set(Some(Instant::now()));
            }
            shared.detours.borrow_mut().clear(); // the same link again is a new visit
            shared.link.borrow_mut().clear();
        }
        "touched" => {
            shared.touched.set(true);
            shared.replacements.set(0);
            shared.cleaned.borrow_mut().clear(); // the same link again is a new visit
        }
        m if m.starts_with(UNUSED) => {
            let mut parts = m[UNUSED.len()..].split(' ');
            if let (Some(Ok(key)), Some(&[ctrl, shift, alt])) = (parts.next().map(str::parse), parts.next().map(str::as_bytes)) {
                if let Some(cmd) = Cmd::from_chord(key, ctrl == b'1', shift == b'1', alt == b'1').filter(|c| shared.offered_key.get().is_some_and(|o| o.0 == *c)) {
                    // Only for a key that was really pressed.
                    shared.offered_key.take();
                    post(Ev::PageKey(shared.id.get(), cmd));
                }
            }
        }
        m if m.starts_with(LINK) => *shared.link.borrow_mut() = m[LINK.len()..].into(),
        m => return m.strip_prefix(vault::NOTE).and_then(vault::parse_note),
    }
    None
}

/// What the pages of extensions get, in place of everything that is for websites.
fn extension_script(page: &str, shared: &Shared, guard: &Guard) -> Option<String> {
    address::extension(page).filter(|id| guard.extensions.borrow().contains(*id)).map(|id| webext::page_script(id, if shared.panel.borrow().is_some() { "side" } else { "page" }, ""))
}

fn from_main_frame(args: &ICoreWebView2NewWindowRequestedEventArgs) -> bool {
    let kind = || unsafe {
        let info = args.cast::<ICoreWebView2NewWindowRequestedEventArgs3>()?.OriginalSourceFrameInfo()?;
        let mut kind = COREWEBVIEW2_FRAME_KIND_MAIN_FRAME;
        info.cast::<ICoreWebView2FrameInfo2>()?.FrameKind(&mut kind)?;
        Result::Ok(kind)
    };
    kind().is_ok_and(|k| k == COREWEBVIEW2_FRAME_KIND_MAIN_FRAME)
}

/// Everything that has to run before the page's own scripts. Turning the shield off for a site turns all of it off.
fn early_script(page: &str, shields: &Shields, guard: &Guard) -> Option<String> {
    use std::hash::{BuildHasher, RandomState};
    static SEED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let ads = shields.early_script(page);
    if !guard.disguise.get() || !shields.wanted_on(page) {
        return ads.map(|js| js.to_string());
    }
    Some(disguise::script(*SEED.get_or_init(|| RandomState::new().hash_one(3))) + ";" + ads.as_deref().unwrap_or_default())
}

/// Keeps videos from starting by themselves, in the page and in every frame, if the user wants that on this site.
fn autoplay_script(shared: &Shared, guard: &Guard) -> Option<String> {
    autoplay::script(guard.autoplay_on(&shared.owner(&shared.page.borrow()))).map(|js| once(shared, &js))
}

/// Swaps in the ad-disarming script for the site being opened. Running it once the page has
/// started is too late: the page's first scripts have already read the ad settings.
fn set_early_script(view: &ICoreWebView2, shared: &Rc<Shared>, shields: &Rc<Shields>, guard: &Guard) {
    let number = shared.navigation.get().wrapping_add(1);
    shared.navigation.set(number);
    let old = [shared.early_script.take()].into_iter().chain(shared.frames.take().into_values());
    unsafe {
        for old in old.filter(|s| !s.is_empty()) {
            let _ = view.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(old));
        }
    }
    let page = shared.page.borrow();
    if address::is_extension(&page) {
        return extension_script(&page, shared, guard).iter().for_each(|js| register(view, shared, js, |shared, script| *shared.early_script.borrow_mut() = script));
    }
    let js = [early_script(&page, shields, guard).map(|js| once(shared, &js)), autoplay_script(shared, guard), shields.policy(&page, &page)].into_iter().flatten().collect::<Vec<_>>().join(";");
    if js.is_empty() {
        return;
    }
    register(view, shared, &webext::not_in_extensions(&js), |shared, script| *shared.early_script.borrow_mut() = script);
}

/// Loads the page again after a rule for its site changed. A reload is too quick for scripts that are swapped once it
/// has begun, so they are swapped first. The answer to another script tells when the engine has done so.
pub fn reload_with_rules(live: &Live, shared: &Rc<Shared>, shields: &Rc<Shields>, guard: &Guard) {
    set_early_script(&live.view, shared, shields, guard);
    let view = live.view.clone();
    unsafe {
        let _ = live.view.ExecuteScript(w!("0"), &ExecuteScriptCompletedHandler::create(Box::new(move |_, _| view.Reload())));
    }
}

/// Has a script run at the start of every new document, until the next navigation at most. `keep` notes its number.
fn register(view: &ICoreWebView2, shared: &Rc<Shared>, js: &str, keep: impl FnOnce(&Shared, String) + 'static) {
    let number = shared.navigation.get();
    let (again, shared) = (view.clone(), shared.clone());
    unsafe {
        let _ = view.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(js),
            &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |_, script| {
                if shared.navigation.get() == number {
                    keep(&shared, script);
                } else {
                    let _ = again.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(script));
                }
                Ok(())
            })));
    }
}

pub fn run(view: &ICoreWebView2, js: &str) {
    unsafe {
        let _ = view.ExecuteScript(&HSTRING::from(js), &ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(()))));
    }
}

/// How a page script sends the names it found, as JavaScript.
fn send_names(shared: &Shared) -> String {
    // Strict, or what this calls could read its source, and the key in it. That key is good for nothing else.
    format!("((w,q)=>{{'use strict';const p=typeof q==='function'?m=>q(m):w&&w.postMessage.bind(w);return n=>{{if(p&&typeof n==='string')p('{}'+n)}}}})(window.chrome?.webview,top===self&&window['{}'])", names_key(), wire(shared))
}

/// Marks reports of class names. Not `input_key`: a report is made while the page's own code can interfere.
fn names_key() -> &'static str {
    use std::hash::{BuildHasher, RandomState};
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| format!("{:016x}{:016x}", RandomState::new().hash_one(5), RandomState::new().hash_one(6)))
}

fn names_in(args: &ICoreWebView2WebMessageReceivedEventArgs) -> Option<String> {
    let text = string(|p| unsafe { args.TryGetWebMessageAsString(p) });
    text.strip_prefix(names_key()).filter(|n| n.len() < 1_000_000).map(str::to_string)
}

/// Has the ad-disarming script for a frame from another host ready before the frame's own scripts run.
/// It stays until the tab goes to another page.
fn set_frame_script(view: &ICoreWebView2, url: &str, shared: &Rc<Shared>, shields: &Shields, guard: &Guard) {
    if let Some((id, js)) = address::extension(url).zip(extension_script(url, shared, guard)) {
        // Part of an extension's page within a website.
        let name = format!("extension {id}");
        if shared.frames.borrow_mut().insert(name.clone(), String::new()).is_none() {
            register(view, shared, &js, move |shared, script| { shared.frames.borrow_mut().insert(name, script); });
        }
        return;
    }
    let Some(host) = address::host(url) else { return };
    let page = shared.owner(&shared.page.borrow());
    // More than any real page has, so that one can't fill the memory.
    if address::host(&page).as_ref() == Some(&host) || shared.frames.borrow().contains_key(&host) || shared.frames.borrow().len() >= 100 {
        return;
    }
    shared.frames.borrow_mut().insert(host.clone(), String::new());
    if let Some(js) = frame_early_script(shared, url, &page, shields) {
        register(view, shared, &js, move |shared, script| { shared.frames.borrow_mut().insert(host, script); });
    }
}

/// Runs once in the frame's own document, and leaves no trace in others.
fn frame_early_script(shared: &Shared, url: &str, page: &str, shields: &Shields) -> Option<String> {
    let host = serde_json::to_string(&address::host(url)?).ok()?;
    let ads = shields.frame_early_script(url, page).map(|js| format!("if(location.hostname==={host}){{{}}}", once(shared, &js)));
    let all: Vec<_> = [ads, shields.policy(url, page)].into_iter().flatten().collect();
    (!all.is_empty()).then(|| all.join(";"))
}

/// Hides the ads in a frame, and in the frames within it. `around` is the address of the frame that it is in, if it is in one.
fn dress_frame(id: u32, frame: &ICoreWebView2Frame, around: Option<Rc<RefCell<String>>>, shared: &Rc<Shared>, shields: &Rc<Shields>, guard: &Rc<Guard>) -> Result<()> {
    let mut token = 0i64;
    let t = &mut token;
    let url = Rc::new(RefCell::new(String::new()));
    let by_click = Rc::new(Cell::new(false)); // the user clicked just before its page was opened
    let arrived = Rc::new(Cell::new(false)); // it has a page
    unsafe {
        let two: ICoreWebView2Frame2 = frame.cast()?;
        two.add_NavigationStarting(&FrameNavigationStartingEventHandler::create(Box::new({
            let (url, shared, by_click, arrived, around) = (url.clone(), shared.clone(), by_click.clone(), arrived.clone(), around.clone());
            move |_, args| {
                if let Some((args, to)) = args.as_ref().map(|a| (a, string(|p| a.Uri(p)))).filter(|a| handoff::external(&a.1)) {
                    args.SetCancel(true)?;
                    // Ads are in frames too, so it takes a click in the frame itself, or one that the frame was opened with.
                    let own = Some(url.borrow().clone()).filter(|u| address::host(u).is_some() && (arrived.get() || flag(|b| args.IsRedirected(b))))
                        .or_else(|| around.as_ref().map(|u| u.borrow().clone())); // one without a page got it from the frame around it
                    let clicked = own.as_ref().is_none_or(|u| by_click.get() || address::origin(u) == *shared.acted_in.borrow());
                    if clicked && shared.acted_within(5) {
                        shared.hand_over(id, to, true, own.unwrap_or_else(|| shared.owner(&shared.page.borrow())));
                    }
                    return Ok(());
                }
                by_click.set(shared.clicked_within(2));
                *url.borrow_mut() = args.map(|a| string(|p| a.Uri(p))).unwrap_or_default();
                Ok(())
            }
        })), t)?;
        two.add_ContentLoading(&FrameContentLoadingEventHandler::create(Box::new({
            let (url, shared, shields, guard, arrived) = (url.clone(), shared.clone(), shields.clone(), guard.clone(), arrived.clone());
            move |frame, _| {
                arrived.set(true);
                let (Some(frame), url) = (frame, url.borrow()) else { return Ok(()) };
                if address::is_extension(&url) {
                    if let Some(js) = extension_script(&url, &shared, &guard) {
                        run_in_frame(&frame.cast()?, &js); // in case it was too late before
                    }
                    return Ok(());
                }
                let page = shared.owner(&shared.page.borrow());
                if let Some(js) = autoplay_script(&shared, &guard) {
                    run_in_frame(&frame.cast()?, &js);
                }
                if matches!(shields.check_from(&url, &page, &page, "subdocument", "GET"), Verdict::Allow) {
                    let frame: ICoreWebView2Frame2 = frame.cast()?;
                    for js in [frame_early_script(&shared, &url, &page, &shields), shields.page_script(&url, &page, &send_names(&shared))].into_iter().flatten() {
                        run_in_frame(&frame, &js);
                    }
                }
                Ok(())
            }
        })), t)?;
        two.add_WebMessageReceived(&FrameWebMessageReceivedEventHandler::create(Box::new({
            let (shared, shields, guard, url) = (shared.clone(), shields.clone(), guard.clone(), url.clone());
            move |frame, args| {
                let (Some(frame), Some(args)) = (frame, args) else { return Ok(()) };
                if around.is_some() {
                    note_input(&shared, &args, false);
                }
                if let Some(names) = names_in(&args) {
                    if let Some(js) = shields.generic_script(
                        &Some(string(|p| args.Source(p))).filter(|s| address::host(s).is_some()).unwrap_or_else(|| url.borrow().clone()),
                        &shared.owner(&shared.page.borrow()), &names) {
                        run_in_frame(&frame.cast()?, &js);
                    }
                } else if let Some(js) = autoplay::answer(&string(|p| args.TryGetWebMessageAsString(p))).filter(|_| guard.autoplay_on(&shared.owner(&shared.page.borrow())) != autoplay::ALLOW && (by_click.get() || shared.clicked_within(5))) {
                    run_in_frame(&frame.cast()?, &js);
                }
                Ok(())
            }
        })), t)?;
        if let Ok(seven) = frame.cast::<ICoreWebView2Frame7>() {
            let (shared, shields, guard) = (shared.clone(), shields.clone(), guard.clone());
            seven.add_FrameCreated(&FrameChildFrameCreatedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let _ = dress_frame(id, &args.Frame()?, Some(url.clone()), &shared, &shields, &guard);
                }
                Ok(())
            })), t)?;
        }
    }
    Ok(())
}

fn run_in_frame(frame: &ICoreWebView2Frame2, js: &str) {
    unsafe {
        let _ = frame.ExecuteScript(&HSTRING::from(js), &ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(()))));
    }
}

pub fn read(stream: &IStream) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    unsafe {
        loop {
            let mut n = 0u32;
            let hr = stream.Read(buf.as_mut_ptr() as _, buf.len() as u32, Some(&mut n));
            if hr.is_err() || n == 0 || out.len() > 1 << 20 {
                return out;
            }
            out.extend_from_slice(&buf[..n as usize]);
        }
    }
}

impl Live {
    /// The address of the page that is showing.
    pub fn source(&self) -> String {
        string(|p| unsafe { self.view.Source(p) })
    }

    pub fn navigate(&self, url: &str) {
        unsafe { let _ = self.view.Navigate(&HSTRING::from(url)); }
    }
    pub fn can_go(&self) -> (bool, bool) {
        unsafe { (flag(|b| self.view.CanGoBack(b)), flag(|b| self.view.CanGoForward(b))) }
    }
    pub fn zoom(&self) -> f64 {
        let mut z = 1.0;
        unsafe { let _ = self.controller.ZoomFactor(&mut z); }
        z
    }
    pub fn set_zoom(&self, zoom: f64) {
        if zoom.is_finite() {
            unsafe { let _ = self.controller.SetZoomFactor(zoom.clamp(0.25, 5.0)); }
        }
    }
    /// Asks where to save the page. Its window opens within the engine.
    pub fn save_as(&self) {
        if let Ok(v) = self.view.cast::<ICoreWebView2_25>() {
            unsafe { let _ = v.ShowSaveAsUI(&ShowSaveAsUICompletedHandler::create(Box::new(|_, _| Ok(())))); }
        }
    }
    pub fn dev_tools(&self) {
        unsafe { let _ = self.view.OpenDevToolsWindow(); }
    }
    /// Opens the engine's own find bar, which is also what Ctrl+F in a page does.
    pub fn find(&self, text: &str) {
        let _ = (|| unsafe {
            let options = self.view.cast::<ICoreWebView2_2>()?.Environment()?.cast::<ICoreWebView2Environment15>()?.CreateFindOptions()?;
            options.SetFindTerm(&HSTRING::from(text))?;
            options.SetShouldHighlightAllMatches(true)?;
            let find = self.view.cast::<ICoreWebView2_28>()?.Find()?;
            find.Start(&options, &FindStartCompletedHandler::create(Box::new(|_| Ok(()))))
        })();
    }

    /// Posts `Ev::Fetching` again if there is nothing in the window: the page that opened it can write in it.
    pub fn if_empty(&self, id: u32) {
        unsafe {
            let _ = self.view.ExecuteScript(w!("!document.body||!document.body.hasChildNodes()"), &ExecuteScriptCompletedHandler::create(Box::new(move |_, answer| {
                if answer == "true" {
                    post(Ev::Fetching { id, empty: true });
                }
                Ok(())
            })));
        }
    }
    pub fn place(&self, at: RECT) {
        unsafe { let _ = self.controller.SetBounds(at); }
    }

    /// Tells the page that it doesn't fill the screen any more, for when that wasn't its own doing.
    pub fn leave_fullscreen(&self) {
        run(&self.view, "if(document.fullscreenElement)document.exitFullscreen().catch(()=>{})");
    }

    pub fn playing_audio(&self) -> bool {
        self.view.cast::<ICoreWebView2_8>().is_ok_and(|v| unsafe { flag(|b| v.IsDocumentPlayingAudio(b)) })
    }

    /// What is behind the page: seen until it has drawn itself, and wherever it has no background.
    pub fn set_canvas(&self, color: u32) {
        let [_, r, g, b] = color.to_be_bytes();
        unsafe {
            let _ = self.controller.cast::<ICoreWebView2Controller2>().and_then(|c| c.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: r, G: g, B: b }));
        }
    }

    pub fn show(&self, visible: bool) {
        unsafe {
            let _ = self.controller.SetIsVisible(visible);
            if let Ok(v) = self.view.cast::<ICoreWebView2_19>() {
                let _ = v.SetMemoryUsageTargetLevel(if visible { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL } else { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW });
            }
        }
    }

    /// Empties what the page stored for as long as its tab is open, which the engine leaves when it deletes the rest.
    pub fn empty_storage(&self) {
        if let Ok(v) = self.view.cast::<ICoreWebView2_3>() {
            unsafe { let _ = v.Resume(); }
        }
        run(&self.view, "try{sessionStorage.clear()}catch{}");
    }

    /// Asks the page what it stored for as long as its tab is open.
    pub fn stored(&self, done: impl Fn(crate::signin::Answer) + 'static) {
        const JS: &str = "(()=>{let o={};try{const s={...sessionStorage};if(JSON.stringify(s).length<2e6)o=s}catch{}return[o,location.origin]})()";
        let view = self.view.clone();
        unsafe {
            let _ = self.view.ExecuteScript(&HSTRING::from(JS), &ExecuteScriptCompletedHandler::create(Box::new(move |_, answer| {
                let mut answer: serde_json::Value = serde_json::from_str(&answer).unwrap_or_default();
                let items = answer.get_mut(0).map(serde_json::Value::take).unwrap_or_default();
                done(crate::signin::answer(&string(|p| view.Source(p)), &answer[1], items));
                Ok(())
            })));
        }
    }

    /// Notes where the user was (scroll position and history), then posts `Ev::Sleep`. The engine pauses what
    /// a page plays when it sleeps, and leaves it so: what was playing goes on after it, such as a muted video.
    pub fn prepare_sleep(&self, id: u32) {
        // Taken back soon, in case the page doesn't sleep after all. Its timers stand still while it does.
        const RESUME_MEDIA: &str = "try{const m=[...document.querySelectorAll('video,audio')].filter(e=>!e.paused&&!e.ended);\
            if(m.length){const f=()=>m.forEach(e=>{if(e.paused&&e.isConnected)e.play().catch(()=>{})});\
            document.addEventListener('resume',f,{once:true});setTimeout(()=>document.removeEventListener('resume',f),3000)}}catch{}";
        let view = self.view.clone();
        unsafe {
            let _ = self.view.ExecuteScript(&HSTRING::from(format!("(()=>{{let o={{}};try{{const s={{...sessionStorage}};if(JSON.stringify(s).length<2e6)o=s}}catch{{}}{RESUME_MEDIA}let on=false;try{{on=navigator.mediaSession.playbackState==='playing'||[...document.querySelectorAll('video,audio')].some(e=>!e.paused&&!e.ended&&!e.muted&&e.volume>0)}}catch{{}}return[Math.round(scrollY),o,location.origin,{},on]}})()", crate::tools::STILL_OUT)),
                &ExecuteScriptCompletedHandler::create(Box::new(move |_, answer| {
                    let mut answer: serde_json::Value = serde_json::from_str(&answer).unwrap_or_default();
                    if answer[3] == true { // the page popped a video out by itself
                        post(Ev::PoppedOut(id, true));
                        return Ok(());
                    }
                    let on = answer[4] == true;
                    let scroll = answer[0].as_i64().unwrap_or(0);
                    let stored = answer.get_mut(1).map(serde_json::Value::take).unwrap_or_default();
                    let packed = RefCell::new(crate::signin::answer(&string(|p| view.Source(p)), &answer[2], stored));
                    view.CallDevToolsProtocolMethod(&HSTRING::from("Page.getNavigationHistory"), &HSTRING::from("{}"),
                        &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, json| {
                            let (past, future) = parse_history(&json);
                            post(Ev::Sleep { id, scroll, past, future, packed: packed.take(), on });
                            Ok(())
                        })))
                })));
        }
    }

    /// Opens a page in place of the current one, without adding to the engine's own history.
    pub fn replace(&self, url: &str) {
        run(&self.view, &format!("location.replace({})", serde_json::to_string(url).unwrap_or_default()));
    }

    /// Returns to a scroll position, waiting briefly for the page to grow and yielding to the user.
    pub fn scroll_to(&self, y: i64) {
        run(&self.view, &format!("(()=>{{let n=0,stop=scrollY>2;for(const e of['wheel','pointerdown','keydown'])\
            addEventListener(e,()=>stop=true,{{once:true,passive:true,capture:true}});const f=()=>{{if(stop)return;\
            scrollTo({{top:{y},behavior:'instant'}});if(Math.abs(scrollY-{y})>2&&++n<20)setTimeout(f,200)}};f()}})()"));
    }

    pub fn suspend(&self, id: u32) {
        if let Ok(v) = self.view.cast::<ICoreWebView2_3>() {
            unsafe {
                let _ = v.TrySuspend(&TrySuspendCompletedHandler::create(Box::new(move |code, ok| {
                    post(Ev::Slept(id, code.is_ok() && ok));
                    Ok(())
                })));
            }
        }
    }

    /// Sets where downloads go: this folder, or Windows' own.
    pub fn download_to(&self, dir: Option<&Path>) {
        unsafe {
            let dir = match dir {
                Some(d) => HSTRING::from(d),
                None => {
                    let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) else { return };
                    let own = p.to_hstring();
                    CoTaskMemFree(Some(p.0 as _));
                    own
                }
            };
            let _ = self.view.cast::<ICoreWebView2_13>().and_then(|v| v.Profile()).and_then(|p| p.SetDefaultDownloadFolderPath(&dir));
        }
    }

    /// Closes the page as a site would itself: the engine has it ask first, and then reports `Ev::CloseTab`.
    /// `shared.answers` tells a page that is asking from one that hangs.
    pub fn ask_to_close(&self, shared: &Shared) {
        self.wake();
        shared.leaving.set(Some(Instant::now()));
        shared.again.set(false);
        self.ask_if_working(shared);
        tools::ask(&self.view, "Page.close", serde_json::json!({}), |_| {});
    }

    /// `shared.answers` becomes true once the page has time for it.
    pub fn ask_if_working(&self, shared: &Shared) {
        shared.answers.set(false);
        let answers = shared.answers.clone();
        unsafe {
            let _ = self.view.ExecuteScript(w!("1"), &ExecuteScriptCompletedHandler::create(Box::new(move |_, _| {
                answers.set(true);
                Ok(())
            })));
        }
    }

    /// Whether the page would ask before it is left.
    pub fn objects(&self, done: impl FnOnce(bool) + 'static) {
        self.wake();
        const ASK: &str = "(()=>{const e=document.createEvent('BeforeUnloadEvent');e.initEvent('beforeunload',false,true);dispatchEvent(e);return e.defaultPrevented||e.returnValue!==''})()";
        unsafe {
            let _ = self.view.ExecuteScript(&HSTRING::from(ASK), &ExecuteScriptCompletedHandler::create(Box::new(move |_, answer| {
                done(answer == "true");
                Ok(())
            })));
        }
    }

    /// Tells if the page has something in it. A site may write into a window that has no address.
    pub fn filled(&self, done: impl FnOnce(bool) + 'static) {
        const LOOK: &str = "!!document.body&&(document.body.childElementCount>0||document.body.innerText.trim()!=='')";
        unsafe {
            let _ = self.view.ExecuteScript(&HSTRING::from(LOOK), &ExecuteScriptCompletedHandler::create(Box::new(move |_, answer| {
                done(answer == "true");
                Ok(())
            })));
        }
    }

    pub fn suspended(&self) -> bool {
        self.view.cast::<ICoreWebView2_3>().is_ok_and(|v| unsafe { flag(|b| v.IsSuspended(b)) })
    }

    /// Lets a page that sleeps go on, though nobody sees it.
    pub fn wake(&self) {
        if let Ok(v) = self.view.cast::<ICoreWebView2_3>() {
            unsafe { let _ = v.Resume(); }
        }
    }

    /// Posts the sites that were allowed or refused something.
    pub fn list_permissions(&self) -> Result<()> {
        unsafe {
            self.view.cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile4>()?
                .GetNonDefaultPermissionSettings(&GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(|code, list| {
                    let (Ok(()), Some(list)) = (code, list) else { return Ok(()) };
                    let mut n = 0;
                    list.Count(&mut n)?;
                    let mut found = vec![];
                    for i in 0..n {
                        let s = list.GetValueAtIndex(i)?;
                        let (mut kind, mut state) = Default::default();
                        s.PermissionKind(&mut kind)?;
                        s.PermissionState(&mut state)?;
                        found.push(Permission { site: string(|p| s.PermissionOrigin(p)), kind: kind.0, allow: state == COREWEBVIEW2_PERMISSION_STATE_ALLOW });
                    }
                    post(Ev::Permissions(found));
                    Ok(())
                })))
        }
    }

    /// Ends every site's permission of these kinds, also for sites that are no longer open.
    pub fn take_back(&self, kinds: Vec<i32>) -> Result<()> {
        unsafe {
            let profile: ICoreWebView2Profile4 = self.view.cast::<ICoreWebView2_13>()?.Profile()?.cast()?;
            let same = profile.clone();
            profile.GetNonDefaultPermissionSettings(&GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(move |code, list| {
                let (Ok(()), Some(list)) = (code, list) else { return Ok(()) };
                let mut n = 0;
                list.Count(&mut n)?;
                for i in 0..n {
                    let s = list.GetValueAtIndex(i)?;
                    let mut kind = Default::default();
                    s.PermissionKind(&mut kind)?;
                    if kinds.contains(&kind.0) {
                        let _ = same.SetPermissionState(kind, &HSTRING::from(string(|p| s.PermissionOrigin(p))), COREWEBVIEW2_PERMISSION_STATE(0),
                            &SetPermissionStateCompletedHandler::create(Box::new(|_| Ok(()))));
                    }
                }
                Ok(())
            })))
        }
    }

    /// Sets the engine's own tracking protection for the profile of this tab, for what its pages ask for from now on.
    pub fn protect(&self, strict: bool) -> Result<()> {
        let level = if strict { COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_STRICT } else { COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BALANCED };
        unsafe { self.view.cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile3>()?.SetPreferredTrackingPreventionLevel(level) }
    }

    /// `state` is one of WebView2's: 0 to ask again, 1 to allow, 2 to refuse.
    pub fn set_permission(&self, site: &str, kind: i32, state: i32) -> Result<()> {
        unsafe {
            self.view.cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile4>()?.SetPermissionState(
                COREWEBVIEW2_PERMISSION_KIND(kind), &HSTRING::from(site), COREWEBVIEW2_PERMISSION_STATE(state),
                &SetPermissionStateCompletedHandler::create(Box::new(|_| Ok(()))))
        }
    }

    /// `done` is called with whether everything was deleted.
    pub fn clear_data(&self, done: impl Fn(bool) + 'static) -> Result<()> {
        unsafe {
            let profile = self.view.cast::<ICoreWebView2_13>()?.Profile()?;
            profile.cast::<ICoreWebView2Profile2>()?
                .ClearBrowsingDataAll(&ClearBrowsingDataCompletedHandler::create(Box::new(move |code| {
                    done(code.is_ok());
                    Ok(())
                })))
        }
    }
}

/// Splits the engine's history into the addresses before and after the current page.
fn parse_history(json: &str) -> (Vec<String>, Vec<String>) {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let at = v["currentIndex"].as_u64().unwrap_or(0) as usize;
    let urls: Vec<&str> = v["entries"].as_array().into_iter().flatten().map(|e| e["url"].as_str().unwrap_or("")).collect();
    let keep = |part: Option<&[&str]>| part.unwrap_or_default().iter()
        .filter(|u| u.starts_with("http")).map(|u| u.to_string()).collect();
    (keep(urls.get(..at)), keep(urls.get(at + 1..)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn stopped_page_is_harmless() {
        let page = super::stopped_page("https://a.test/?x=\"><script>'&y#top");
        assert!(page.contains("<b>a.test</b>") && page.contains("href=\"https://a.test/?x=&quot;&gt;&lt;script&gt;&#39;&amp;y\""), "{page}");
        assert!(!page.contains("<script"));
    }

    #[test]
    fn splits_history() {
        let json = r#"{"currentIndex":2,"entries":[{"url":"about:blank"},{"url":"https://a.test/"},{"url":"https://b.test/"},{"url":"https://c.test/"}]}"#;
        assert_eq!(super::parse_history(json), (vec!["https://a.test/".into()], vec!["https://c.test/".into()]));
        assert_eq!(super::parse_history("junk"), (vec![], vec![]));
    }
}
