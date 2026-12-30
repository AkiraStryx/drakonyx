//! The window, the tabs and the rules for putting idle tabs to sleep.

mod addons;
mod downloads;
mod extras;
mod forgetting;
mod page;
mod plugins;
mod questions;
pub use plugins::News;
mod settings;

use crate::{detour, extensions, forget, signin, update::{self, Status as Update}, address, autoplay, bookmarks::{self, Bookmark}, chromium, dialog, handoff, dust, limits, sounds::{self, Sound}, tools, vault::{self, Login, Vault}, history::{self, History}, icons::Icons, nord::{self, Account}, security::{self, Guard}, setup, shields::{self, Compiled, Shields}, store::{self, Group, Page, Permission, SideApp, State}, ui::{self, DialView, DropDown, Fonts, Hit, Icon, Panel, Place, Row, SideView, TabView, GroupView, Held, Landing, Lift, View, VpnLight}, vpn::{Server, Status, Vpn}, webext, web::{self, PopUp, Question, Live, Shared}};
use std::{cell::{Cell, RefCell}, collections::{BTreeSet, HashMap, HashSet, VecDeque}, hash::{Hash, Hasher}, path::{Path, PathBuf}, rc::Rc, sync::mpsc, time::{Duration, Instant}};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::core::{w, Interface, Result, HSTRING, PCSTR, PCWSTR};
use windows::Win32::System::Threading;
use windows::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    System::{Com::*, DataExchange::COPYDATASTRUCT, LibraryLoader::*, Registry, SystemInformation::*, Time::SystemTimeToFileTime},
    UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::ShellExecuteW, WindowsAndMessaging::*},
};

const WM_WAKE: u32 = WM_APP + 1;
const WM_FILTERS: u32 = WM_APP + 2;
const WM_NORD: u32 = WM_APP + 3;
const WM_UPDATE: u32 = WM_APP + 40;
const WM_ADDONS: u32 = WM_APP + 50;
/// The timer for `App::parting`.
const PARTING: usize = 77;
/// Looks whether something has arrived in the windows that sites opened.
const VACANT: usize = 92;
/// Looks whether the pages that were asked to go are gone.
const LEAVING: usize = 93;
const GATHER: usize = 90;
/// When some pages may have loaded for long enough to be white behind.
const SETTLE: usize = 81;
const MENU_TIMER: usize = 82;
/// How long the HTTPS form of an address gets before Drakonyx asks about HTTP.
const HTTPS_WAIT: u64 = 12;
const TICK: Duration = Duration::from_secs(5);
/// How long a tab that played something stays awake in silence: a player needs that to go on to the next song.
const BETWEEN_SONGS: Duration = Duration::from_secs(120);
/// How long after its last sound a page is believed that it is still playing. Some never take that back.
const LONGEST_SILENCE: Duration = Duration::from_secs(600);
const OPEN_URL: usize = 0x454d4252;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cmd {
    NewTab, NewPrivate, CloseTab, Reopen, Next, Previous, Go(usize), Last, FocusAddress, Back, Forward, Reload,
    /// Fetches everything again, even what the engine has saved.
    ReloadFresh,
    Certificate, ReportSite,
    Bookmark, Shields, Fullscreen, Print, Downloads, TaskManager, ClearData, Default, About, Source, Quit,
    History, Bookmarks, OpenBookmark(usize), OpenBookmarkTab { index: usize, private: bool }, RemoveBookmark(usize), BookmarksBar,
    ImportBookmarks(usize), ImportHistory(usize), Search(usize), UnloadAfter(u64),
    RenameBookmark(usize), MoveBookmark { index: usize, to: Option<(usize, usize)> }, MoveToNewFolder(usize),
    /// A folder is given as a bookmark inside it and how deep the folder is.
    RenameFolder(usize, usize), RemoveFolder(usize, usize),
    /// 0 asks again, 1 allows, 2 refuses.
    Permissions, SetPermission(usize, i32), RefuseEverywhere(i32), Https,
    /// Tabs are given by their id, because a menu can outlast their place in the strip.
    Activate(u32), Close(u32), CloseOthers(u32), Duplicate(u32), Mute(u32), Split(u32), Unsplit,
    NewGroup(u32), JoinGroup(u32, u32), LeaveGroup(u32), NewTabIn(u32), GroupToWorkspace(u32, usize),
    /// Moves the active tab one place: to the right, or else to the left.
    MoveTab(bool),
    Collapse(u32), RenameGroup(u32), GroupColor(u32, u32), Ungroup(u32), CloseGroup(u32),
    Workspace(usize), NewWorkspace, RenameWorkspace(usize), RemoveWorkspace(usize), MoveToWorkspace(u32, usize),
    TabSearch, VerticalTabs, Sidebar, AddSideApp(usize), AddOtherSideApp, RemoveSideApp(usize), OpenSideApp(usize), PanelReload, PanelOut, PanelClose,
    SpeedDial, DialPage(u32), AddDial, RenameDial(usize), RemoveDial(usize), OpenDial { index: usize, background: bool },
    Theme(usize), Accent, Sounds,
    /// MB, percent, and KB per second. 0 = no limit.
    RamLimit(u64), CpuLimit(u32), NetLimit(u64),
    DarkPages, DarkHere, Reader, PopOut, Screenshot(bool),
    Passwords, ImportPasswords, OfferPasswords, Fill(usize), CopyUser(usize), CopyPassword(usize), RemovePassword(usize),
    ExtraList(usize), AddList, RemoveList(usize), OwnRules, Disguise, ClearOnExit,
    CheckUpdate, UpdatePage, InstallUpdate, AutoUpdate,
    Settings, Welcome, Pin(u32), Unpin(u32),
    /// Block ads and trackers everywhere; block pop-ups everywhere, or on the active tab's site.
    Autoplay(u8), AutoplayHere, StrictTracking(bool),
    BlockAds, BlockPopUps, PopUpsHere, OpenPopUp(usize), ForgetPopUpSite(usize), Detours,
    /// Forget the active tab's site when its last tab closes, or no longer one of those sites.
    ForgetHere, KeepSite(usize), ShieldsBackOn(usize),
    RestoreTabs, Find, SaveAs, DevTools, CopyLink, OpenDownloads, AskWhere, DownloadFolder,
    /// 1 larger, -1 smaller, 0 back to 100%.
    Zoom(i32),
    LinkNord, GetToken, UnlinkNord, Vpn(bool), Country(Option<u32>),
    /// Extensions: their menu, their settings, the stores, and what can be done with one of them.
    Addons, AddonsPage, ChromeStore, OperaStore,
    UseAddon(usize), AddonPanel(usize), SwitchAddon(usize), PinAddon(usize), AddonSettings(usize), AddonRights(usize), RemoveAddon(usize), UpdateAddon(usize),
    /// The extension whose page new tabs show, or Drakonyx's own.
    NewTabPage(Option<usize>),
}

/// The permissions that can be refused everywhere, then the others: (WebView2's number, name, glyph).
const PERMISSIONS: &[(i32, &str, &str)] = &[
    (2, "Camera", "\u{E722}"), (1, "Microphone", "\u{E720}"), (3, "Location", "\u{E81D}"), (4, "Notifications", "\u{EA8F}"),
    (6, "Reading the clipboard", "\u{E77F}"), (5, "Motion sensors", "\u{E957}"), (7, "Several downloads at once", "\u{E896}"),
    (8, "Changing files", "\u{E8A5}"), (9, "Playing sound by itself", "\u{E767}"), (10, "Fonts on this PC", "\u{E8D2}"),
    (11, "Music devices", "\u{E8D6}"), (12, "Arranging windows", "\u{E737}"),
];
const COMMON: usize = 5;

/// What a row of an own page stands for.
enum Item { None, Url(String), Bookmark(usize), Permission(usize), Tab(u32), Closed(usize), Login(usize), Do(Cmd), Choose(settings::Choice) }

/// Answers from NordVPN, fetched on other threads.
enum Reply {
    Linked(std::result::Result<Account, String>),
    /// `apply` is false if they are only for next time.
    Servers { country: Option<u32>, apply: bool, found: std::result::Result<Vec<Server>, String> },
    /// Where the user wants the download that is waiting.
    SaveTo(std::result::Result<Option<PathBuf>, ()>),
    /// Whether this downloads folder is there.
    Folder(bool, PathBuf),
    Fetched(u64, downloads::Found),
}

impl Cmd {
    pub fn from_key(key: u32) -> Option<Cmd> {
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) < 0 };
        Self::from_chord(key, down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU))
    }

    pub fn from_chord(key: u32, ctrl: bool, shift: bool, alt: bool) -> Option<Cmd> {
        const TAB: u32 = VK_TAB.0 as u32;
        const LEFT: u32 = VK_LEFT.0 as u32;
        const RIGHT: u32 = VK_RIGHT.0 as u32;
        const DELETE: u32 = VK_DELETE.0 as u32;
        const PAGE_UP: u32 = VK_PRIOR.0 as u32;
        const PAGE_DOWN: u32 = VK_NEXT.0 as u32;
        const F4: u32 = VK_F4.0 as u32;
        const F5: u32 = VK_F5.0 as u32;
        const F11: u32 = VK_F11.0 as u32;
        const F12: u32 = VK_F12.0 as u32;
        const F9: u32 = VK_F9.0 as u32;
        let letter = char::from_u32(key).unwrap_or('\0');
        Some(match (ctrl, shift, alt, key) {
            (true, false, false, TAB) => Cmd::Next,
            (true, true, false, TAB) => Cmd::Previous,
            (true, true, false, PAGE_UP) => Cmd::MoveTab(false),
            (true, true, false, PAGE_DOWN) => Cmd::MoveTab(true),
            (true, false, false, F4) => Cmd::CloseTab,
            (false, false, true, LEFT) => Cmd::Back,
            (false, false, true, RIGHT) => Cmd::Forward,
            (false, false, false, F5) => Cmd::Reload,
            (true, false, false, F5) | (false, true, false, F5) => Cmd::ReloadFresh,
            (false, false, false, F11) => Cmd::Fullscreen,
            (false, false, false, F9) => Cmd::Reader,
            (false, false, false, F12) => Cmd::DevTools,
            (true, _, false, 0xBB | 0x6B) => Cmd::Zoom(1),
            (true, false, false, 0xBD | 0x6D) => Cmd::Zoom(-1),
            (true, false, false, 0x30 | 0x60) => Cmd::Zoom(0),
            (true, true, false, DELETE) => Cmd::ClearData,
            (true, true, false, _) => match letter { 'O' => Cmd::Bookmarks, 'B' => Cmd::BookmarksBar, 'N' => Cmd::NewPrivate, 'T' => Cmd::Reopen,
                'A' => Cmd::TabSearch, 'E' => Cmd::Sidebar, 'S' => Cmd::Screenshot(false), 'X' => Cmd::Addons, 'R' => Cmd::ReloadFresh, _ => return None },
            (false, false, true, _) if letter == 'D' => Cmd::FocusAddress,
            (true, false, false, _) => match letter {
                'T' => Cmd::NewTab,
                'W' => Cmd::CloseTab,
                'L' => Cmd::FocusAddress,
                'R' => Cmd::Reload,
                'D' => Cmd::Bookmark,
                'H' => Cmd::History,
                'J' => Cmd::Downloads,
                'P' => Cmd::Print,
                'F' => Cmd::Find,
                '1'..='8' => Cmd::Go(letter as usize - '1' as usize),
                '9' => Cmd::Last,
                _ => return None,
            },
            _ => return None,
        })
    }

    /// Shortcuts that a site may use for something of its own. Those that open and close tabs, or load a page again, are never taken away.
    pub fn page_first(self) -> bool {
        matches!(self, Cmd::Bookmark | Cmd::History | Cmd::Downloads | Cmd::Print | Cmd::Bookmarks | Cmd::BookmarksBar | Cmd::Sidebar | Cmd::TabSearch | Cmd::Addons
            | Cmd::Screenshot(_) | Cmd::Reader | Cmd::FocusAddress)
    }

    /// Holding the keys down does it only once.
    pub fn once(self) -> bool {
        matches!(self, Cmd::CloseTab | Cmd::ReloadFresh | Cmd::Reader | Cmd::Screenshot(_) | Cmd::Sidebar | Cmd::BookmarksBar | Cmd::Fullscreen | Cmd::TabSearch | Cmd::Print | Cmd::Bookmark | Cmd::ClearData | Cmd::Addons | Cmd::Downloads)
    }
}

pub enum Ev {
    Cmd(Cmd),
    /// A shortcut pressed in a page.
    PageKey(u32, Cmd),
    /// A download waits until the user has chosen where to save it.
    Save(web::Save),
    /// A page may not have told whether it used a shortcut.
    Unanswered,
    /// Whether a tab in the background that the user closes has something to lose.
    Closing(u32, bool),
    Environment(Result<ICoreWebView2Environment>),
    Controller(u32, Result<ICoreWebView2Controller>),
    Ready(u32),
    Loading(u32, bool),
    Url(u32, String),
    Title(u32, String),
    Favicon { id: u32, url: String, png: Vec<u8> },
    Fullscreen(u32, bool),
    OpenTab { url: String, private: bool, background: bool },
    /// A page has a link for another program.
    HandOver { id: u32, url: String, asked: bool, page: String },
    PopUp { opener: u32, url: String, private: bool, background: bool, sized: bool, pop_up: PopUp },
    CloseTab(u32),
    /// Whether the page of a tab that is to be unloaded would ask before it is left.
    PutAway(u32, bool),
    /// The windows that sites opened are to be looked at.
    Vacant,
    /// Whether there is something in a window without an address.
    Filled(u32, bool), LastLook(u32, bool),
    /// A tab shows another page, so what the last one asked is over.
    NewPage(u32),
    /// The same when Drakonyx is to close.
    Objects(u32, bool),
    /// The page had its chance to hold up a navigation.
    Stayed(u32),
    /// A download started in a window that a page opened. `empty`: there is nothing else in it.
    Fetching { id: u32, empty: bool },
    Crashed(u32),
    EngineDied,
    /// The engine ended because it was asked to.
    EngineGone,
    /// Open this address instead, which is a safer form of the one asked for.
    Instead(u32, String),
    NoHttps { id: u32, url: String },
    Notify(Question),
    /// A page or the sidebar's panel got the focus.
    Focused(u32),
    /// Someone signed in on a page.
    Login { id: u32, login: Login },
    /// The reading view is showing.
    Reading(u32),
    PoppedOut(u32, bool),
    Picture { title: String, png: std::result::Result<Vec<u8>, String> },
    /// Something the user asked for could not be done.
    Tell(&'static str),
    /// What the engine says about the connection of a tab's page, and the address it was asked about.
    Certificate { id: u32, url: String, found: Option<page::Certificate> },
    /// The same for data that should have been deleted earlier.
    Swept(u32, bool),
    /// The data to be deleted on exit is gone, or could not be deleted.
    Cleared(bool),
    /// The data of sites to forget is gone, or not all of it.
    Forgotten(u32, bool),
    ForgetLate,
    /// A site asked for a permission.
    Asked,
    Permissions(Vec<Permission>),
    /// The VPN's status changed, or NordVPN answered.
    Nord,
    Drop(usize, Place), Land(Held, Landing), Fold(u32),
    /// `on`: its player says that it is playing, though there may be no sound just now.
    Sleep { id: u32, scroll: i64, past: Vec<String>, future: Vec<String>, packed: signin::Answer, on: bool },
    /// What has to be behind a page has changed.
    Canvas(u32),
    /// Some pages may have loaded for long enough.
    Settle,
    /// Cookies that would have gone with the engine; they are back in a new one; a tab's own storage is about to be.
    Update,
    /// An extension or updates for them were fetched.
    Addons,
    /// What the page of a tab had stored for it, as Drakonyx closes, and that it has waited long enough for that.
    Stored(u32, signin::Answer), Gathered,
    /// A page has loaded in this tab, so it may have got back what it had stored.
    Given(u32),
    Kept(u32, Vec<serde_json::Value>), Overdue, PutBack, Unpacked { id: u32, script: String },
    Slept(u32, bool),
    Refresh,
    Visited { id: u32, url: String, title: String },
    /// The user typed in the address bar.
    Typed,
    /// Up or down through the suggestions.
    Pick(i32),
    PickRow(usize),
    HideSuggestions,
    ShowAddress,
    /// The search box of an own page changed.
    Find,
    OpenFirst,
    Scroll(i32),
    ScrollPage(i32),
    /// On the welcome page: to the next row or the one before, and what a click on it does.
    Step(i32),
    Press,
    Address(String),
    ResetAddress,
    Click(Hit),
    MiddleClick(Hit),
    RightClick(Hit, POINT),
    Layout,
    Dpi(u32, RECT),
    Tick,
    FocusPage,
    Filters,
    /// About extensions.
    Plugins(News),
    Close,
    /// A download goes on. Then: time to look at them, a click in their window, and the browser's own window was moved.
    Fetched(web::Fetch, bool), GoesOn(web::Fetch, web::Fetch), Watch, Fly(u64, ui::FlyDo), PlaceFly, FlyLeft,
    /// A page asks something, and what the user said.
    Asks(u32, web::PageQuestion), Reply(ui::Reply, Instant), Leaving,
}

enum Content {
    /// Nothing loaded: a new tab, or one whose memory was freed. Uses no engine memory.
    Empty,
    Creating,
    Live(Live),
}

struct Tab {
    id: u32,
    url: String,
    title: String,
    icon: Option<Rc<Icon>>,
    /// The page the icon came from, and its data, in case the page gets bookmarked.
    icon_from: (String, Vec<u8>),
    private: bool,
    content: Content,
    loading: bool,
    crashed: bool,
    asleep: bool,
    scroll: i64,
    /// Engine history (before, after) noted when the tab went to sleep.
    resting: Option<(Vec<String>, Vec<String>)>,
    /// What its page had stored for this tab when it went to sleep, and the script that gives it back.
    packed: Option<signin::Packed>,
    unpacking: Option<String>,
    /// What that script gives back, until a page of the same site has loaded.
    giving: Option<signin::Packed>,
    /// Where to scroll once a page that had been unloaded is back.
    return_to: Option<i64>,
    /// History from before the tab was unloaded, nearest page last. The engine only knows what came after.
    past: Vec<String>,
    future: Vec<String>,
    left_at: Instant,
    /// When it last made a sound that the user could hear.
    heard: Option<Instant>,
    /// When its page last said that it is playing, though it was silent.
    claimed: Option<Instant>,
    /// When it was opened as the window of another page.
    opened: Instant,
    /// How often the engine refused to pause it since it was hidden, and when to ask again.
    refusals: (u32, Instant),
    shared: Rc<Shared>,
    /// The origins of the pages it has shown. Never of private ones.
    been: BTreeSet<String>,
    /// The window request this tab is still to answer.
    pop_up: Option<PopUp>,
    /// The tab whose page opened this one as a small window, such as for signing in.
    opener: Option<u32>,
    /// The tab with the page that opened this one.
    from: Option<u32>,
    /// A site opened it then, and nothing has arrived in it yet.
    vacant: Option<Instant>,
    /// It was opened without an address, and is shown once something arrives.
    unseen: bool,
    /// When its page was asked whether something is in it, if it hasn't said so yet.
    looked: Option<Instant>,
    /// This site has no HTTPS. To be asked about once the user looks at the tab.
    no_https: Option<String>,
    /// Failed while the VPN had no connection. Tried again once it has.
    retry: Option<String>,
    /// The user refused to open this without HTTPS. Reload asks again.
    refused: Option<String>,
    /// Where a tab opened by a page is going, until something of it arrives.
    wanted: Option<String>,
    /// A page opened this tab, and may have written into it while it had no address.
    by_page: bool,
    /// The user has just opened an address here, and it hasn't started loading yet.
    going: bool,
    group: Option<u32>,
    pinned: bool,
    workspace: usize,
    /// The address of the sidebar entry this belongs to. Such a page is not in the tab strip.
    side: Option<String>,
    /// Whether the engine was last told to show it.
    shown: bool,
    muted: bool,
    /// What the engine was last told: 0 nothing, 1 dark, 2 keep this one light.
    dark: u8,
    /// The colour behind the page, if the engine was told one.
    canvas: Option<u32>,
    reading: bool,
    /// Its video may be in a small window of its own, so the page has to stay awake.
    popped: bool,
    /// The page of an extension that it opened with in place of Drakonyx's own new tab page.
    new_tab: Option<String>,
}

impl Tab {
    /// Whether it still is a new tab, with Drakonyx's own page or an extension's.
    fn is_new(&self) -> bool {
        let bare = |url: &str| url.split(['?', '#']).next().map(String::from);
        self.url.is_empty() || self.new_tab.as_ref().is_some_and(|n| bare(n) == bare(&self.url))
    }
    /// The address to come back to, which isn't the blank one a new window starts with.
    fn lasting_url(&self) -> &str {
        match &self.wanted {
            Some(w) if self.url == "about:blank" => w,
            _ => &self.url,
        }
    }
    /// Notes what the user didn't want without HTTPS, unless another page is still on screen: Reload is about that one.
    fn note_refused(&mut self, url: String) {
        let real = self.live().map(Live::source).filter(|u| !u.is_empty() && u != "about:blank");
        if real.is_none_or(|r| address::host(&r) == address::host(&url)) {
            self.refused = Some(url);
        }
    }
    fn live(&self) -> Option<&Live> {
        if let Content::Live(l) = &self.content { Some(l) } else { None }
    }
    /// Whether Back and Forward can do anything.
    fn can_go(&self) -> (bool, bool) {
        let Some(l) = self.live() else { return (false, false) };
        let (back, forward) = l.can_go();
        (back || !self.past.is_empty(), forward || !back && !self.future.is_empty())
    }
    fn go(&mut self, back: bool) {
        let Content::Live(l) = &self.content else { return };
        let (engine_back, engine_forward) = l.can_go();
        if if back { engine_back } else { engine_forward } {
            unsafe { let _ = if back { l.view.GoBack() } else { l.view.GoForward() }; }
        } else if back || !engine_back {
            let (from, to) = if back { (&mut self.past, &mut self.future) } else { (&mut self.future, &mut self.past) };
            if let Some(url) = from.pop() {
                to.push(std::mem::replace(&mut self.url, url));
                l.replace(&self.url);
            }
        }
    }
    /// Without an answer, what was kept before is still right.
    fn note_stored(&mut self, a: signin::Answer) {
        match a {
            Some(p) => (self.packed, self.giving) = (p.filter(|_| !self.private), None),
            None if self.packed.is_none() => self.packed = self.giving.clone(),
            None => {}
        }
    }
    fn stop_giving(&mut self) {
        self.giving = None;
        if let (Some(script), Some(l)) = (self.unpacking.take(), self.live()) {
            unsafe { let _ = l.view.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(script)); }
        }
    }
    /// Whether it is there again when Drakonyx starts the next time.
    /// A window opened without an address says it is loading for as long as it is there.
    fn awaits_page(&self) -> bool {
        self.loading && !nothing(&self.shared.heading_for())
    }
    fn lasts(&self) -> bool {
        !self.private && !self.unseen && !self.url.is_empty() && self.side.is_none() && !passing(&self.url) && !self.shared.sign_in.borrow().as_ref().is_some_and(|s| s.ticket.is_none())
    }
    fn unload(&mut self) {
        self.content = Content::Empty;
        self.unpacking = None;
        self.packed = self.packed.take().or(self.giving.take()); // its page never came
        self.shared.downloads.set(0); // they ended with the page, which may not have said so
        self.shared.asking.take().iter().for_each(|over| over.set(true));
        self.pop_up = None;
        self.loading = false;
        self.asleep = false;
        (self.shown, self.dark, self.reading, self.popped) = (false, 0, false, false);
        (self.canvas, self.heard, self.claimed) = (None, None, None);
        self.shared.canvas.take();
    }
}

struct App {
    hwnd: HWND,
    edit: HWND,
    /// Search box of the history and bookmarks pages.
    find: HWND,
    find_for: u32,
    find_page: String,
    drop_down: HWND,
    /// The downloads and their window, what is open of it, and until when.
    /// What pages ask, each with its tab. The window is for the one on screen, which came up then.
    questions: Vec<(u32, web::PageQuestion)>,
    question: HWND,
    question_since: Option<Instant>,
    fetches: Vec<downloads::Fetched>,
    fetch_count: u64,
    fly: HWND,
    /// What had the keyboard before the list of downloads, if it wasn't the page.
    fly_from: Option<HWND>,
    fly_open: downloads::Open,
    fly_until: Instant,
    /// What each suggestion opens, and what the user had typed.
    suggested: Vec<String>,
    typed: String,
    history: History,
    icons: Icons,
    history_saved: Instant,
    window_title: String,
    /// Goes up when an own page needs to be rebuilt.
    list_version: u32,
    list_shown: Option<(u32, u32)>,
    /// The entries on the bookmarks bar, and the (version, dpi) they were made for.
    marks: Vec<Mark>,
    marks_shown: Option<(u32, u32)>,
    list_items: Vec<Item>,
    dir: PathBuf,
    state: State,
    changed: bool,
    tabs: Vec<Tab>,
    active: usize,
    next_id: u32,
    closed: Vec<Page>,
    env: Option<ICoreWebView2Environment>,
    env_pending: bool,
    engine_tries: u8,
    /// The proxy the engine was started with, and whether nothing may go around it.
    env_proxy: Option<(u16, bool)>,
    /// Set while the engine shuts down to be started again: how long to wait for that at most.
    closing: Option<Instant>,
    /// Kept until then, because it reports the end.
    old_env: Option<ICoreWebView2Environment>,
    /// Pages that are closed as soon as `Ev::Kept` arrives, and their numbers in it.
    parting: Vec<(Live, u32)>,
    partings: u32,
    /// Closed tabs that were only there for a download. Their pages stay until it ends, unseen, so that it isn't cut off.
    fetching: Vec<(Live, Rc<Shared>, bool, Instant)>,
    /// The same for pages of sites that are being forgotten first.
    held_back: Vec<(u32, Rc<Shared>)>,
    /// Drakonyx closes for an update, and will be back at once.
    updating: bool,
    /// Where `layout` last put things.
    placed: Option<[RECT; 4]>,
    /// Cookies for the next start of the engine, and until when pages wait for them to be back.
    cookies: Vec<serde_json::Value>,
    putting_back: Option<Instant>,
    /// How far updating is, news about it from another thread, and when to ask next.
    update: Update,
    updates: (mpsc::Sender<Update>, mpsc::Receiver<Update>),
    update_at: Instant,
    /// When to look next whether a block list is due.
    lists_at: Instant,
    /// Until then, pages wait for the first filters: the very first start has to fetch them.
    filters_by: Instant,
    /// Drakonyx closes once the cookies are kept.
    leaving: bool,
    guard: Rc<Guard>,
    /// Permissions may have changed until this time.
    asked: Option<Instant>,
    /// The site the user last refused to open without HTTPS.
    declined: Option<(u32, String, Instant, u32)>,
    /// Say so once the VPN is connected for the first time.
    tell_linked: bool,
    addons: addons::Addons,
    vpn: Option<Vpn>,
    linking: bool,
    servers_asked: Instant,
    replies: (mpsc::Sender<Reply>, mpsc::Receiver<Reply>),
    shields: Rc<Shields>,
    filters: mpsc::Receiver<Compiled>,
    filters_to: mpsc::Sender<Compiled>,
    /// When the user's own blocking rules were last changed.
    rules_from: Option<std::time::SystemTime>,
    /// The tabs in the strip and the groups, as last drawn.
    strip_shown: Vec<u32>,
    groups_shown: Vec<u32>,
    /// The tab that was last used in each workspace.
    last_in: HashMap<usize, u32>,
    /// Two tabs side by side: left and right.
    split: Option<(u32, u32)>,
    /// The sidebar entry whose panel is open.
    side_open: Option<u32>,
    vault: Vault,
    /// A sign-in to offer to save, once the next page has arrived.
    offer: Option<(u32, Login, Instant)>,
    /// A password was put on the clipboard: its number, and when to take it away.
    copied: Option<(u32, Instant)>,
    cpu: Option<limits::CpuLimit>,
    /// Set while site data is being deleted before Drakonyx ends: how long to wait at most.
    ending: Option<Instant>,
    /// The window is gone.
    gone: bool,
    /// Drakonyx is closing, and these tabs haven't told yet what their pages stored.
    gathering: Option<Vec<u32>>,
    /// The download whose question is open, and those that wait for theirs.
    saving: Option<web::Save>,
    saves: std::collections::VecDeque<web::Save>,
    /// The downloads folder the user chose is missing.
    no_folder: bool,
    /// The page that is being emptied before that.
    emptying: Option<u32>,
    /// Old site data is being deleted, and until when to wait for that. These pages open afterwards.
    sweeping: Option<Instant>,
    /// The number of the last sweep, so that the answer to an older one is not taken for it.
    sweep: u32,
    held: Vec<u32>,
    /// Sites that are being forgotten right now, and whether Drakonyx closes after that.
    going: Vec<forgetting::Going>,
    goings: u32,
    quitting: bool,
    /// Pages that haven't said yet whether Drakonyx may close, and since when. Empty once it may.
    objecting: Option<(Vec<u32>, Instant)>,
    /// A page of the sidebar that fills the screen.
    full: Option<u32>,
    /// For which tab and window size the strip was last scrolled to the active tab.
    revealed: (u32, i32, i32, bool),
    /// The site and user name behind each entry of the menu for filling in passwords.
    picks: Vec<(String, String)>,
    restore_to: Option<WINDOWPLACEMENT>,
    /// The user chose full screen, so it doesn't end with a video's.
    by_key: bool,
    minimized: bool,
    plugins: plugins::Plugins,
}

thread_local! {
    /// Belong to the menu that is showing.
    static MENU_PICTURES: RefCell<Vec<HBITMAP>> = const { RefCell::new(vec![]) };
    static MENU_OPENED: Cell<Option<Instant>> = const { Cell::new(None) };
    /// The menus on the screen: each one's window, the menu in it, when it was first seen, and how often it was drawn since.
    static MENUS_DRAWN: RefCell<Vec<(HWND, isize, Instant, usize)>> = const { RefCell::new(vec![]) };
    static QUEUE: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) };
    static WAKING: Cell<bool> = const { Cell::new(false) };
    static WINDOW: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
    static FIND: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static DROP: RefCell<DropDown> = const { RefCell::new(DropDown { rows: Vec::new(), selected: None }) };
    /// The entry of the bookmarks bar under the pressed button, where it was pressed, and whether it has moved.
    static DRAG: Cell<Option<(usize, i32, bool)>> = const { Cell::new(None) };
    /// The tab or group under the pressed button, before and while it is dragged.
    static CARRY: Cell<Option<Carry>> = const { Cell::new(None) };
    static CANCELLED: Cell<bool> = const { Cell::new(false) };
    static PANEL_BRUSH: Cell<HBRUSH> = const { Cell::new(HBRUSH(std::ptr::null_mut())) };
    static FIELD_BRUSH: Cell<HBRUSH> = const { Cell::new(HBRUSH(std::ptr::null_mut())) };
}

#[derive(Clone, Copy)]
struct Carry {
    held: Held,
    grip: (i32, i32),
    start: (i32, i32),
    /// Where the tab was when it was pressed.
    from: RECT,
    at: (i32, i32),
    moving: bool,
    /// Where the mouse has been resting, and since when.
    rest: ((i32, i32), Instant),
}

/// In a mouse message: the left button is down.
const MK_LBUTTON: usize = 1;
/// Runs while something is dragged, for a mouse that rests and a column that scrolls.
const CARRY_TIMER: usize = 80;

/// Whether that tab's question, or whether it has one, is among what is still to be handled.
fn coming(id: u32) -> bool {
    QUEUE.with_borrow(|q| q.iter().any(|e| matches!(e, Ev::Asks(n, _) | Ev::Closing(n, _) if *n == id)))
}

/// Whether an address is that of an empty page.
fn nothing(url: &str) -> bool {
    matches!(address::without_fragment(url), "" | "about:blank") || url.trim_start().get(..11).is_some_and(|s| s.eq_ignore_ascii_case("javascript:"))
}

/// The mouse is at (x, y), with a tab or group under the pressed button.
fn carry(hwnd: HWND, (x, y): (i32, i32)) {
    let Some(mut c) = CARRY.get() else { return };
    let scale = |v: i32| v * unsafe { GetDpiForWindow(hwnd) } as i32 / 96;
    if !c.moving {
        if (x - c.start.0).abs().max((y - c.start.1).abs()) <= scale(6) {
            return;
        }
        // Showing the pressed tab can fold another one away, so that this one is no longer under the mouse. A click with a small movement
        // must not take it anywhere then.
        let (r, slipped) = (c.from, VIEW.with_borrow(|v| v.as_ref().is_some_and(|v| v.held_rect(c.held) != c.from)));
        if slipped && x >= r.left && x < r.right && y >= r.top && y < r.bottom {
            return;
        }
        c.moving = true;
        unsafe {
            GetAsyncKeyState(VK_ESCAPE.0 as i32); // forgets one from before
            SetTimer(Some(hwnd), CARRY_TIMER, 60, None);
        }
    }
    // The page has the keyboard, so Esc doesn't come here as a key. This also tells of a short press since the last time.
    if unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } != 0 {
        return put_down(hwnd);
    }
    if (x - c.rest.0.0).abs().max((y - c.rest.0.1).abs()) > scale(4) {
        c.rest = ((x, y), Instant::now());
    }
    c.at = (x, y);
    CARRY.set(Some(c));
    let changed = VIEW.with_borrow_mut(|v| v.as_mut().is_some_and(|v| {
        let by = v.drag_scroll(y);
        v.scroll_tabs(by);
        let to = v.landing(c.held, c.grip, x, y, c.rest.1.elapsed().as_millis() >= 500);
        let lift = Some(Lift { held: c.held, grip: c.grip, at: (x, y), to });
        std::mem::replace(&mut v.lift, lift) != lift || by != 0
    }));
    if changed {
        unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
    }
}

/// Ends a drag without moving anything.
fn put_down(hwnd: HWND) {
    if CARRY.take().is_none() {
        return;
    }
    unsafe {
        let _ = KillTimer(Some(hwnd), CARRY_TIMER);
        if GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
        if VIEW.with_borrow_mut(|v| v.as_mut().is_some_and(|v| v.lift.take().is_some())) {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

/// Queues an event. Handled from the window procedure, so it also works while a menu or resize loop runs.
pub fn post(ev: Ev) {
    QUEUE.with_borrow_mut(|q| q.push_back(ev));
    if !WAKING.replace(true) {
        unsafe { let _ = PostMessageW(Some(WINDOW.get()), WM_WAKE, WPARAM(0), LPARAM(0)); }
    }
}

fn drain() {
    WAKING.set(false);
    APP.with(|cell| {
        // Already handling events further up the stack: that loop will pick these up.
        let Ok(mut app) = cell.try_borrow_mut() else { return };
        let Some(app) = app.as_mut() else { return };
        while let Some(ev) = QUEUE.with_borrow_mut(|q| q.pop_front()) {
            app.handle(ev);
        }
    });
}

pub fn ctrl_down() -> bool {
    unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 }
}

pub fn shift_down() -> bool {
    unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 }
}

pub fn alert(text: &str) {
    // Owned by the window (if there is one yet), so it can't be lost behind it.
    let owner = Some(WINDOW.get()).filter(|w| !w.is_invalid());
    unsafe { MessageBoxW(owner, &HSTRING::from(text), w!("Drakonyx"), MB_OK | MB_ICONINFORMATION) };
}

/// One window per profile: the name lets a second launch find the first.
pub fn window_class(dir: &Path) -> HSTRING {
    let mut h = std::hash::DefaultHasher::new();
    dir.hash(&mut h);
    // An Ember that is still open must be found too: two of them on the same data would undo each other's changes.
    let name = if dir.file_name().is_some_and(|n| n == "Ember") { "Ember" } else { "Drakonyx" };
    HSTRING::from(format!("{name}Window{:x}", h.finish()))
}

pub fn run() -> Result<()> {
    let dir = store::data_dir();
    let urls: Vec<String> = std::env::args_os().skip(1).filter_map(|a| setup::link(&a.to_string_lossy())).collect();
    unsafe {
        // A second launch hands its links to the first.
        let class = window_class(&dir);
        // Several that start at once wait here for each other. It is let go when there is a window, or by ending.
        let turn = Threading::CreateMutexW(None, true, &HSTRING::from(format!("Local\\{}-start", class.to_string_lossy())));
        if let (Ok(turn), true) = (&turn, GetLastError() == ERROR_ALREADY_EXISTS) {
            Threading::WaitForSingleObject(*turn, 20_000);
        }
        let start = Instant::now();
        while let Ok(other) = FindWindowW(&class, PCWSTR::null()) {
            // A hidden one is about to appear, or is deleting data before it ends.
            if !IsWindowVisible(other).as_bool() && start.elapsed().as_secs() < 12 {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            for u in urls.iter().map(String::as_str).chain(urls.is_empty().then_some("")) {
                let data = COPYDATASTRUCT { dwData: OPEN_URL, cbData: u.len() as u32, lpData: u.as_ptr() as _ };
                SendMessageW(other, WM_COPYDATA, None, Some(LPARAM(&data as *const _ as isize)));
            }
            if IsIconic(other).as_bool() {
                let _ = ShowWindow(other, SW_RESTORE);
            }
            let _ = SetForegroundWindow(other);
            return Ok(());
        }

        let _ = std::fs::create_dir_all(&dir);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        ui::start_gdiplus();
        dark_menus();

        // All before there is a window: if a file can't be read, Drakonyx only says so and ends.
        let new = store::is_new(&dir);
        let state = store::load(&dir);
        // Before anything opens: a downloaded update is installed first, and then Drakonyx is started again.
        let Some(urls) = update::at_start(&dir, state.auto_update, urls) else { return Ok(()) };
        let vault = Vault::load(&dir);
        ui::set_theme(state.theme, state.accent);
        FIELD_BRUSH.set(CreateSolidBrush(ui::colorref(ui::field())));
        PANEL_BRUSH.set(CreateSolidBrush(ui::colorref(ui::surface())));
        let history = History::load(&dir);
        let icons = Icons::load(&dir);
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: PCWSTR(class.as_ptr()),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as _)).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let [x, y, width, height] = state.window.unwrap_or([CW_USEDEFAULT, CW_USEDEFAULT, 1280, 860]);
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), &class, w!("Drakonyx"), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x, y, width, height, None, None, Some(instance), None)?;
        WINDOW.set(hwnd);
        let (dark, color) = (BOOL_TRUE, ui::colorref(ui::bg()));
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &color as *const _ as _, 4);

        if let Ok(turn) = turn {
            let _ = Threading::ReleaseMutex(turn);
        }
        let edit = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), PCWSTR::null(),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32), 0, 0, 10, 10, Some(hwnd), None, Some(instance), None)?;
        SendMessageW(edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(w!("Search or enter address").as_ptr() as isize)));
        SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(32_000)), None);

        let find = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), PCWSTR::null(),
            WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL as u32), 0, 0, 10, 10, Some(hwnd), None, Some(instance), None)?;
        SendMessageW(find, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(w!("Search this list").as_ptr() as isize)));
        FIND.set(find);

        let popup = WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(drop_down_proc),
            hInstance: instance,
            lpszClassName: w!("DrakonyxSuggestions"),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&popup);
        let drop_down = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("DrakonyxSuggestions"), PCWSTR::null(),
            WS_POPUP, 0, 0, 10, 10, Some(hwnd), None, Some(instance), None)?;
        let corners = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(drop_down, DWMWA_WINDOW_CORNER_PREFERENCE, &corners as *const _ as _, 4);
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(downloads::proc), lpszClassName: w!("DrakonyxDownloads"), ..popup });
        let fly = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("DrakonyxDownloads"), PCWSTR::null(),
            WS_POPUP, 0, 0, 10, 10, Some(hwnd), None, Some(instance), None)?;
        let question = questions::create(hwnd, instance.into())?;
        let _ = DwmSetWindowAttribute(fly, DWMWA_WINDOW_CORNER_PREFERENCE, &corners as *const _ as _, 4);

        let dpi = GetDpiForWindow(hwnd);
        VIEW.set(Some(View {
            width: 0, height: 0, dpi, tabs: vec![], active: 0, back: false, forward: false, starred: false,
            shield_on: true, shield_ready: false, blocked: 0, insecure: false, vpn: None, blank: None, again: false, logo: None, panel: None, marks: vec![], drop: None, fullscreen: false, hover: Hit::None,
            fonts: Fonts::new(dpi), lift: None, groups: vec![], vertical: false, tab_scroll: 0, partner: None, partner_blank: None, side_blank: None, workspace: None, side_on: false, side: vec![], side_open: None, split: None, chosen: None,
            key: false, pop_ups: 0, engine: String::new(), typing_on_top: false, dials: vec![], dial_add: false, addons: Default::default(),
        }));

        let (tx, filters) = mpsc::channel();
        let target = hwnd.0 as isize;
        // Before anything uses the internet: with an account linked, all of it goes through here.
        // A speed limit also needs the proxy, even without the VPN.
        let vpn = if state.nord.is_some() || state.net_limit > 0 { start_vpn(hwnd) } else { None };
        let proxy = state.nord.as_ref().map(|_| vpn.as_ref().map_or(NOWHERE, |v| v.port));
        let rules_from = extras::changed_at(&shields::rules_file(&dir));
        shields::load_in_background(&dir, state.lists.clone(), proxy, false, tx.clone(), move || {
            let _ = PostMessageW(Some(HWND(target as _)), WM_FILTERS, WPARAM(0), LPARAM(0));
        });
        let shields = Rc::new(Shields::default());
        *shields.off.borrow_mut() = state.shields_off.clone();
        shields.all_off.set(!state.block_ads);

        let guard = Rc::new(Guard::default());
        guard.https.set(state.https);
        guard.disguise.set(state.disguise);
        guard.block_popups.set(state.block_popups);
        guard.popup_sites.borrow_mut().clone_from(&state.popup_sites);
        guard.autoplay.set(state.autoplay);
        guard.autoplay_sites.borrow_mut().clone_from(&state.autoplay_sites);
        guard.detours.set(state.skip_detours);
        guard.logins.set(state.offer_passwords);
        guard.refused.borrow_mut().clone_from(&state.refused);
        let maximized = state.maximized;
        let cookies = signin::load(&dir);
        let mut stored = signin::load_tabs(&dir);
        if state.clear_on_exit || state.clear_pending { stored.clear() }
        stored.retain(|s| detour::site_of(&s.1).is_none_or(|s| !state.forget_pending.contains_key(&s)));
        let update = update::status(&dir);
        let cookies = if state.clear_on_exit || state.clear_pending { vec![] } else { cookies.into_iter().filter(|c| !forget::takes(&state.forget_pending, c)).collect() };
        let mut app = App {
            questions: vec![], question, question_since: None,
            fetches: vec![], fetch_count: 0, fly, fly_from: None, fly_open: downloads::Open::No, fly_until: Instant::now(),
            hwnd, edit, find, find_for: 0, find_page: String::new(), drop_down, suggested: vec![], typed: String::new(), history, icons,
            history_saved: Instant::now(), window_title: String::new(), list_version: 0, list_shown: None, marks: vec![], marks_shown: None, list_items: vec![], dir, state, changed: false, tabs: vec![], active: 0, next_id: 0, closed: vec![],
            by_key: false, env: None, env_pending: false, engine_tries: 0, env_proxy: None, closing: None, old_env: None, parting: vec![], partings: 0, fetching: vec![], held_back: vec![], updating: false, placed: None, cookies, putting_back: None, leaving: false, update, updates: mpsc::channel(), update_at: Instant::now() + Duration::from_secs(20), lists_at: Instant::now() + Duration::from_secs(3600), filters_by: Instant::now() + Duration::from_secs(4), guard, asked: None, declined: None, tell_linked: false, vpn, linking: false, servers_asked: Instant::now(), replies: mpsc::channel(), shields, filters, restore_to: None, minimized: false,
            filters_to: tx, rules_from, strip_shown: vec![], groups_shown: vec![], last_in: HashMap::new(), split: None, side_open: None, vault, offer: None, copied: None,
            cpu: None, ending: None, gone: false, gathering: None, saving: None, saves: Default::default(), no_folder: false, emptying: None, sweeping: None, sweep: 0, held: vec![], going: vec![], goings: 0, quitting: false, objecting: None, full: None, revealed: (u32::MAX, 0, 0, false), picks: vec![], addons: Default::default(), plugins: Default::default(),
        };
        app.apply_font();
        app.apply_vpn();
        app.check_downloads();
        // Restored tabs cost nothing until they are opened.
        let restore = app.state.restore_tabs;
        extensions::complete(&app.dir, &mut app.state.extensions);
        for (n, p) in std::mem::take(&mut app.state.tabs).into_iter().enumerate().filter(|(_, p)| restore || p.pinned) {
            let packed = stored.iter().position(|s| s.0 == n && s.1 == p.url).map(|i| stored.remove(i).2);
            let at = app.add_tab(p.url, p.title, false);
            app.tabs[at].packed = packed;
            (app.tabs[at].group, app.tabs[at].workspace, app.tabs[at].pinned) = (p.group, p.workspace, p.pinned);
        }
        // A group whose tabs weren't kept is over.
        app.state.groups.retain(|g| app.tabs.iter().any(|t| t.group == Some(g.id)));
        app.tabs.iter_mut().for_each(|t| t.group = t.group.filter(|g| app.state.groups.iter().any(|o| o.id == *g)));
        let mut show = app.state.active.min(app.tabs.len().saturating_sub(1));
        if !restore && urls.is_empty() {
            show = app.add_tab(String::new(), String::new(), false);
        }
        if new && urls.is_empty() {
            app.add_tab(address::WELCOME.into(), String::new(), false); // not beside a link, which is all that was asked for
        }
        for u in urls {
            show = app.tabs.len();
            // After an update, tabs that aren't restored come back as links.
            // With the same address twice, it isn't known which is whose.
            let twice = stored.iter().filter(|s| s.1 == u).count() > 1;
            let packed = stored.iter().position(|s| !restore && !twice && s.1 == u).map(|i| stored.remove(i).2);
            app.add_tab(u, String::new(), false);
            app.tabs[show].packed = packed;
        }
        if app.tabs.is_empty() {
            app.add_tab(String::new(), String::new(), false);
        }
        if std::mem::replace(&mut app.state.running, true) {
            if app.state.clear_on_exit {
                app.history.clear(); // Drakonyx was ended before it could do this
                app.state.clear_pending = true;
            }
            app.forget_what_is_gone();
        }
        app.changed = true;
        app.apply_limits();
        // The active tab may not have been saved, being blank or private. The workspace stays the same.
        let here = app.state.workspace;
        let near = (0..app.tabs.len()).filter(|&i| app.tabs[i].workspace == here).min_by_key(|&i| i.abs_diff(show));
        let show = near.unwrap_or_else(|| app.add_tab(String::new(), String::new(), false));
        app.settle_updates();
        app.activate(show);
        if app.state.clear_on_exit {
            app.save(); // from now on, an end by force is noticed
        }
        if app.vault.damaged {
            alert("Drakonyx can't read your saved passwords any more, perhaps because Windows was reinstalled or the file came from another PC.\n\nThe old file was kept, and new passwords can be saved as usual.");
        }
        APP.set(Some(app));
        SetTimer(Some(hwnd), 1, TICK.as_millis() as u32, None);
        let _ = ShowWindow(hwnd, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if !questions::key(&msg) && !own_key(&msg, edit) && !address_click(&msg, edit) {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        APP.set(None);
    }
    Ok(())
}

const BOOL_TRUE: i32 = 1;
/// A port where nothing listens. Used if the VPN's proxy can't start, so that nothing gets out.
const NOWHERE: u16 = 1;

fn start_vpn(hwnd: HWND) -> Option<Vpn> {
    let target = hwnd.0 as isize;
    Vpn::start(move || unsafe { let _ = PostMessageW(Some(HWND(target as _)), WM_NORD, WPARAM(0), LPARAM(0)); }).ok()
}

/// Clicks in the address box. The one that brings the user there selects the whole address, unless a part of it was
/// selected by dragging, and so does every double-click. Any other click puts the cursor there.
fn address_click(msg: &MSG, edit: HWND) -> bool {
    thread_local! {
        /// Where and when the button went down, if its release is to select everything.
        static PRESSED: Cell<Option<(i32, Instant)>> = const { Cell::new(None) };
        static DOUBLE: Cell<Option<Instant>> = const { Cell::new(None) };
    }
    if msg.hwnd != edit {
        return false;
    }
    let x = msg.lParam.0 as i16 as i32;
    unsafe {
        let all = || { SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1))); };
        match msg.message {
            WM_LBUTTONDOWN => {
                // The third click in a row.
                let again = DOUBLE.take().is_some_and(|t| t.elapsed().as_millis() < GetDoubleClickTime() as u128);
                PRESSED.set((!again && GetFocus() != edit).then(|| (x, Instant::now())));
                if again {
                    all();
                }
                again
            }
            WM_LBUTTONDBLCLK => {
                DOUBLE.set(Some(Instant::now()));
                PRESSED.set(None);
                all();
                true
            }
            WM_LBUTTONUP => {
                let Some((from, when)) = PRESSED.take() else { return false };
                // The mouse often slips a little during a quick click.
                if (x - from).abs() > 6 * GetDpiForWindow(edit) as i32 / 96 && when.elapsed().as_millis() > 200 {
                    return false;
                }
                DispatchMessageW(msg);
                all();
                true
            }
            _ => false,
        }
    }
}

/// Keys pressed while the toolbar (not a page) has the focus.
fn own_key(msg: &MSG, edit: HWND) -> bool {
    let find = FIND.get();
    if msg.hwnd != edit && msg.hwnd != find && msg.hwnd != WINDOW.get() {
        return false;
    }
    if msg.hwnd != WINDOW.get() && msg.message == WM_CHAR && [9, 13, 27, 127].contains(&msg.wParam.0) {
        return true; // would only beep, or insert a box for Ctrl+Backspace
    }
    if msg.message != WM_KEYDOWN && msg.message != WM_SYSKEYDOWN {
        return false;
    }
    let key = VIRTUAL_KEY(msg.wParam.0 as u16);
    let welcome = msg.hwnd == WINDOW.get() && msg.message == WM_KEYDOWN && !ctrl_down() && VIEW.with_borrow(|v| v.as_ref().is_some_and(View::welcoming));
    let own = match key {
        VK_TAB if welcome => Some(Ev::Step(if unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0 { -1 } else { 1 })),
        VK_DOWN if welcome => Some(Ev::Step(1)),
        VK_UP if welcome => Some(Ev::Step(-1)),
        VK_RETURN | VK_SPACE if welcome => if msg.lParam.0 >> 30 & 1 == 0 { Some(Ev::Press) } else { return true },
        VK_DOWN if msg.hwnd == edit => Some(Ev::Pick(1)),
        VK_UP if msg.hwnd == edit => Some(Ev::Pick(-1)),
        VK_RETURN if msg.hwnd == find => Some(Ev::OpenFirst),
        VK_ESCAPE if msg.hwnd == find => {
            unsafe { let _ = SetWindowTextW(find, w!("")); }
            Some(Ev::Find)
        }
        VK_DOWN if msg.hwnd != edit => Some(Ev::Scroll(1)),
        VK_UP if msg.hwnd != edit => Some(Ev::Scroll(-1)),
        VK_NEXT | VK_PRIOR if Cmd::from_key(key.0 as u32).is_some() => None, // moves the tab
        VK_NEXT if msg.hwnd != edit => Some(Ev::ScrollPage(1)),
        VK_PRIOR if msg.hwnd != edit => Some(Ev::ScrollPage(-1)),
        _ => None,
    };
    if let Some(ev) = own {
        post(ev);
        return true;
    }
    if msg.hwnd == edit && key == VK_RETURN {
        post(Ev::Address(text_of(edit)));
        return true;
    }
    if msg.hwnd == edit && key == VK_ESCAPE {
        post(Ev::ResetAddress);
        return true;
    }
    match Cmd::from_key(key.0 as u32) {
        Some(cmd) => if !(cmd.once() && msg.lParam.0 >> 30 & 1 == 1) { post(Ev::Cmd(cmd)) },
        None => {
            let own = msg.lParam.0 >> 30 & 1 == 0;
            let Some(s) = APP.with(|a| a.try_borrow().ok().and_then(|a| webext::shortcut(&a.as_ref()?.guard, key.0 as u32))).filter(|_| own) else { return false };
            post(Ev::Plugins(News::Shortcut(s)));
        }
    }
    true
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let point = || (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    let hit = |(x, y)| VIEW.with_borrow(|v| v.as_ref().map_or(Hit::None, |v| v.hit(x, y)));
    let set_hover = |h: Hit| {
        let changed = VIEW.with_borrow_mut(|v| v.as_mut().is_some_and(|v| std::mem::replace(&mut v.hover, h) != h));
        if changed {
            let _ = InvalidateRect(Some(hwnd), None, false);
            addons::tip(hwnd, h);
        }
    };
    match msg {
        WM_WAKE => drain(),
        WM_FILTERS => post(Ev::Filters),
        WM_NORD => post(Ev::Nord),
        WM_UPDATE => post(Ev::Update),
        WM_ADDONS => post(Ev::Addons),
        WM_TIMER if wp.0 == dust::TIMER => dust::frame(hwnd),
        WM_TIMER if wp.0 == GATHER => {
            let _ = KillTimer(Some(hwnd), GATHER);
            post(Ev::Gathered);
        }
        WM_TIMER if wp.0 == LEAVING => post(Ev::Leaving),
        WM_TIMER if wp.0 == VACANT => post(Ev::Vacant),
        WM_TIMER if wp.0 == PARTING => {
            let _ = KillTimer(Some(hwnd), PARTING);
            post(Ev::Overdue);
        }
        WM_TIMER if wp.0 == SETTLE => {
            let _ = KillTimer(Some(hwnd), SETTLE); // set again if it is still needed
            post(Ev::Settle);
        }
        WM_TIMER if wp.0 == forgetting::TIMER => post(Ev::ForgetLate),
        WM_TIMER if wp.0 == downloads::TIMER => post(Ev::Watch),
        WM_TIMER if wp.0 == plugins::ASK => post(Ev::Plugins(News::Windows)),
        WM_TIMER if wp.0 == plugins::TIMER => post(Ev::Plugins(News::Time)),
        // Without the button, its release went elsewhere.
        WM_MOUSEMOVE if CARRY.get().is_some() => if wp.0 & MK_LBUTTON != 0 { carry(hwnd, point()) } else { put_down(hwnd) },
        // The mouse is where it last was, as every move comes here meanwhile.
        WM_TIMER if wp.0 == CARRY_TIMER => match CARRY.get() {
            Some(c) => carry(hwnd, c.at),
            None => { let _ = KillTimer(Some(hwnd), CARRY_TIMER); }
        },
        WM_LBUTTONUP if CARRY.get().is_some() => {
            carry(hwnd, point());
            let held = CARRY.get();
            let to = VIEW.with_borrow(|v| v.as_ref().and_then(|v| v.lift)).and_then(|l| l.to);
            put_down(hwnd);
            match (held, to) {
                (Some(c), Some(to)) if c.moving => post(Ev::Land(c.held, to)),
                (Some(Carry { held: Held::Group(g), moving: false, .. }), _) => post(Ev::Fold(g)),
                _ => {}
            }
        }
        WM_TIMER if wp.0 == MENU_TIMER => {
            draw_menus();
            if MENU_OPENED.get().is_none_or(|t| t.elapsed().as_millis() > 1000) {
                let _ = KillTimer(Some(hwnd), MENU_TIMER);
            }
        }
        WM_TIMER => post(Ev::Tick),
        WM_SIZE => {
            post(Ev::Plugins(News::Close(0)));
            post(Ev::Layout);
        }
        WM_SETFOCUS => post(Ev::FocusPage),
        WM_CLOSE => post(Ev::Close),
        WM_DESTROY => PostQuitMessage(0),
        WM_ENDSESSION if wp.0 != 0 => {
            // The engine still has what keeps the user signed in. Windows waits a few seconds.
            let found = Rc::new(RefCell::new(None));
            let to = found.clone();
            let stored = Rc::new(RefCell::new(vec![]));
            let pages = APP.with(|a| a.try_borrow().ok().and_then(|a| {
                let a = a.as_ref()?;
                a.any_page()?;
                Some(a.to_gather().map(|(id, l)| { let to = stored.clone(); l.stored(move |p| to.borrow_mut().push((id, p))); }).count())
            })).unwrap_or(0);
            let asked = APP.with(|a| a.try_borrow().ok().and_then(|a| a.as_ref()?.any_page().map(|l| signin::collect(l, move |c| *to.borrow_mut() = Some(c)))).is_some());
            let start = Instant::now();
            while (asked && found.borrow().is_none() || stored.borrow().len() < pages) && start.elapsed().as_millis() < 1500 {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let found = found.take().unwrap_or_default();
            APP.with(|a| if let Ok(mut a) = a.try_borrow_mut() { if let Some(a) = a.as_mut() {
                a.end_of_session();
                for (id, p) in stored.take() { a.with(id, |t| t.note_stored(p)) }
                a.forget_later(lp);
                a.save_signin(found);
                a.save();
                a.save_tab_storage();
                a.history.save(&a.dir);
                a.finish_downloads();
            } });
        }
        WM_INITMENUPOPUP => menu_opens(hwnd, wp.0 as isize),
        // A menu is open, and there is nothing else to do.
        WM_ENTERIDLE if wp.0 == MSGF_MENU as usize => draw_menus(),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            VIEW.with_borrow(|v| if let Some(v) = v { v.paint(dc) });
            let _ = EndPaint(hwnd, &ps);
        }
        WM_MOUSEMOVE if DRAG.get().is_some() => if let Some((i, start, moving)) = DRAG.get() {
            let (x, y) = point();
            if moving || (x - start).abs() > 6 * GetDpiForWindow(hwnd) as i32 / 96 {
                DRAG.set(Some((i, start, true)));
                let moved = VIEW.with_borrow_mut(|v| v.as_mut().is_some_and(|v| {
                    // Away from the bar, letting go changes nothing.
                    let place = v.near_marks(y).then(|| v.drop_place(x, i));
                    std::mem::replace(&mut v.drop, place) != place
                }));
                if moved {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
        },
        WM_LBUTTONUP => if let Some((i, _, moving)) = DRAG.take() {
            let place = VIEW.with_borrow_mut(|v| v.as_mut().and_then(|v| v.drop.take()));
            let _ = ReleaseCapture();
            match place {
                Some(place) if moving => post(Ev::Drop(i, place)),
                None if moving => {}
                _ => post(Ev::Click(Hit::Mark(i))),
            }
        },
        WM_MBUTTONUP if CARRY.get().is_some() => {}
        WM_RBUTTONDOWN => {
            CANCELLED.set(CARRY.get().is_some());
            put_down(hwnd);
        }
        // Only ended a drag, so no menu.
        WM_RBUTTONUP if CANCELLED.take() => {}
        WM_CAPTURECHANGED => {
            put_down(hwnd);
            DRAG.set(None);
            if VIEW.with_borrow_mut(|v| v.as_mut().is_some_and(|v| v.drop.take().is_some())) {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
        WM_MOUSEMOVE => {
            set_hover(hit(point()));
            dust::mouse(hwnd, Some(point()));
            let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut t);
        }
        WM_MOUSELEAVE => {
            set_hover(Hit::None);
            dust::mouse(hwnd, None);
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => match hit(point()) {
            // Opens when the button is released, unless it is dragged somewhere first.
            Hit::Mark(i) => {
                SetCapture(hwnd);
                DRAG.set(Some((i, point().0, false)));
            }
            h @ (Hit::Tab(_) | Hit::Group(_)) => {
                let (x, y) = point();
                if let Some((held, from)) = VIEW.with_borrow(|v| v.as_ref()?.hold(h)) {
                    SetCapture(hwnd);
                    CARRY.set(Some(Carry { held, grip: (x - from.left, y - from.top), from, start: (x, y), at: (x, y), moving: false, rest: ((x, y), Instant::now()) }));
                }
                // A tab shows at once. A group folds when the button is released, unless it is dragged.
                if matches!(h, Hit::Tab(_)) {
                    post(Ev::Click(h));
                }
            }
            h => {
                if h == Hit::None {
                    dust::knock(point());
                }
                post(Ev::Click(h));
            }
        },
        WM_MBUTTONUP => post(Ev::MiddleClick(hit(point()))),
        WM_RBUTTONUP => post(Ev::RightClick(hit(point()), POINT { x: point().0, y: point().1 })),
        WM_MOVE => {
            post(Ev::PlaceFly);
            post(Ev::Plugins(News::Close(0)));
            post(Ev::HideSuggestions);
        }
        WM_ACTIVATE => {
            if wp.0 & 0xffff == 0 {
                post(Ev::HideSuggestions);
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        WM_MOUSEWHEEL => {
            let by = -3 * ((wp.0 >> 16) as i16 as i32) / 120;
            let mut p = POINT { x: point().0, y: point().1 }; // this message counts from the corner of the screen
            let _ = ScreenToClient(hwnd, &mut p);
            let tabs = VIEW.with_borrow_mut(|v| v.as_mut().is_some_and(|v| v.over_tabs(p.x, p.y) && { v.scroll_tabs(by); true }));
            if tabs { let _ = InvalidateRect(Some(hwnd), None, false); } else { post(Ev::Scroll(by)) }
        }
        WM_COMMAND if lp.0 != 0 => {
            let (what, from) = ((wp.0 >> 16) as u32, HWND(lp.0 as _));
            if from == FIND.get() {
                if what == EN_CHANGE {
                    post(Ev::Find);
                }
            } else if what == EN_KILLFOCUS {
                post(Ev::HideSuggestions);
                // Back to the page: show where it really is. Another program coming to the front leaves the text.
                if GetForegroundWindow() == hwnd {
                    post(Ev::ShowAddress);
                }
            } else if what == EN_CHANGE && SendMessageW(from, EM_GETMODIFY, None, None).0 != 0 {
                post(Ev::Typed); // not when Drakonyx itself changes the text
            }
        }
        WM_CTLCOLOREDIT => {
            let dc = HDC(wp.0 as _);
            SetTextColor(dc, ui::colorref(ui::text()));
            if HWND(lp.0 as _) == FIND.get() {
                SetBkColor(dc, ui::colorref(ui::surface()));
                return LRESULT(PANEL_BRUSH.get().0 as isize);
            }
            SetBkColor(dc, ui::colorref(ui::field()));
            return LRESULT(FIELD_BRUSH.get().0 as isize);
        }
        WM_DPICHANGED => post(Ev::Dpi(wp.0 as u32 & 0xffff, *(lp.0 as *const RECT))),
        WM_GETMINMAXINFO => (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize = {
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            POINT { x: 420 * dpi / 96, y: 300 * dpi / 96 }
        },
        WM_COPYDATA => {
            let data = &*(lp.0 as *const COPYDATASTRUCT);
            if data.dwData == OPEN_URL && data.cbData > 0 && !data.lpData.is_null() {
                let bytes = std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize);
                if let Some(url) = std::str::from_utf8(bytes).ok().and_then(setup::link) {
                    post(Ev::OpenTab { url, private: false, background: false });
                }
            }
            return LRESULT(1);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

/// The suggestions list. It never takes the focus, so typing continues in the address bar.
unsafe extern "system" fn drop_down_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let row = || {
        let rows = DROP.with_borrow(|d| d.rows.len());
        VIEW.with_borrow(|v| v.as_ref().and_then(|v| v.drop_down_row((lp.0 >> 16) as i16 as i32, rows)))
    };
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            VIEW.with_borrow(|v| if let Some(v) = v { DROP.with_borrow(|d| v.paint_drop_down(dc, d)) });
            let _ = EndPaint(hwnd, &ps);
        }
        WM_MOUSEMOVE => {
            // Only when the mouse really moves: the list can also open underneath it.
            thread_local!(static LAST: Cell<isize> = const { Cell::new(-1) });
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let at = (p.y as isize) << 32 | p.x as isize & 0xffff_ffff;
            if LAST.replace(at) != at {
                let row = row();
                if DROP.with_borrow_mut(|d| std::mem::replace(&mut d.selected, row) != row) {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
        }
        WM_LBUTTONUP => if let Some(i) = row() {
            post(Ev::PickRow(i));
        },
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

fn text_of(edit: HWND) -> String {
    unsafe {
        let mut buf = vec![0u16; GetWindowTextLengthW(edit) as usize + 1];
        let n = GetWindowTextW(edit, &mut buf) as usize;
        String::from_utf16_lossy(&buf[..n])
    }
}

/// Seconds that local time is ahead of UTC.
fn time_zone() -> i64 {
    let ticks = |t: &SYSTEMTIME| unsafe {
        let mut f = FILETIME::default();
        let _ = SystemTimeToFileTime(t, &mut f);
        ((f.dwHighDateTime as i64) << 32 | f.dwLowDateTime as i64) / 10_000_000
    };
    let (local, utc) = unsafe { (GetLocalTime(), GetSystemTime()) };
    // The two clocks are read a moment apart, so round to the minute.
    (ticks(&local) - ticks(&utc) + 30).div_euclid(60) * 60
}

/// Whether Windows shows programs dark, which is also what websites are told.
fn windows_dark() -> bool {
    let (mut light, mut size) = (1u32, 4u32);
    unsafe {
        let _ = Registry::RegGetValueW(Registry::HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), w!("AppsUseLightTheme"),
            Registry::RRF_RT_REG_DWORD, None, Some(&mut light as *mut _ as _), Some(&mut size));
    }
    light == 0
}

/// Milliseconds after a menu appears when it is drawn. More than once, as Windows may still be fading it in.
const MENU_DRAWINGS: [u128; 5] = [0, 60, 150, 300, 500];

/// Draws the menus that have just opened. Windows at times leaves them white, apart from the items the mouse has been
/// over: above all submenus, which it fades in as a picture without ever drawing the window itself.
unsafe fn draw_menus() {
    const MN_GETHMENU: u32 = 0x1e1;
    unsafe extern "system" fn found(w: HWND, all: LPARAM) -> windows::core::BOOL {
        let mut name = [0u16; 8];
        let n = GetClassNameW(w, &mut name) as usize;
        if String::from_utf16_lossy(&name[..n]) == "#32768" && IsWindowVisible(w).as_bool() {
            (*(all.0 as *mut Vec<HWND>)).push(w);
        }
        true.into()
    }
    let mut open: Vec<HWND> = vec![];
    let _ = EnumThreadWindows(Threading::GetCurrentThreadId(), Some(found), LPARAM(&mut open as *mut _ as isize));
    let open: Vec<(HWND, isize)> = open.into_iter().map(|w| (w, SendMessageW(w, MN_GETHMENU, None, None).0)).collect();
    let due: Vec<HWND> = MENUS_DRAWN.with_borrow_mut(|m| {
        m.retain(|m| open.contains(&(m.0, m.1)));
        for &(w, menu) in &open {
            if !m.iter().any(|m| (m.0, m.1) == (w, menu)) {
                m.push((w, menu, Instant::now(), 0));
            }
        }
        m.iter_mut().filter(|m| MENU_DRAWINGS.get(m.3).is_some_and(|t| m.2.elapsed().as_millis() >= *t)).map(|m| { m.3 += 1; m.0 }).collect()
    });
    for w in due {
        // While it is faded in, what is drawn in the window isn't shown.
        let style = GetWindowLongPtrW(w, GWL_EXSTYLE);
        if style & WS_EX_LAYERED.0 as isize != 0 {
            SetWindowLongPtrW(w, GWL_EXSTYLE, style & !(WS_EX_LAYERED.0 as isize));
        }
        let _ = RedrawWindow(Some(w), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_UPDATENOW);
    }
}

/// A menu or submenu is about to open. For a moment, its drawing is looked after.
unsafe fn menu_opens(hwnd: HWND, menu: isize) {
    MENUS_DRAWN.with_borrow_mut(|m| m.retain(|m| m.1 != menu)); // the same one can open again, in the same window
    MENU_OPENED.set(Some(Instant::now()));
    SetTimer(Some(hwnd), MENU_TIMER, 10, None);
}

/// Dark pop-up menus. Windows has no documented switch for this, so do nothing if it is missing.
unsafe fn dark_menus() {
    if let Ok(lib) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) {
        if let Some(f) = GetProcAddress(lib, PCSTR(135 as _)) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            set_mode(2);
        }
    }
}

impl App {
    fn handle(&mut self, ev: Ev) {
        match ev {
            Ev::Loading(id, false) if self.going.iter().any(|g| g.is_waiting(id)) => return self.blanked(id),
            Ev::Forgotten(n, ok) => return self.forgotten(n, ok),
            Ev::ForgetLate => return self.forget_late(),
            // The page is only blank so that it can't store anything. The tab keeps its address for next time.
            // Nothing may ask or open while Drakonyx closes. `Ev::Url` still counts: what a page stored goes with its address.
            Ev::OpenTab { .. } | Ev::HandOver { .. } | Ev::PopUp { .. } | Ev::Login { .. } | Ev::Notify(..) | Ev::Tell(..) if self.gathering.is_some() => return,
            Ev::OpenTab { .. } | Ev::HandOver { .. } | Ev::PopUp { .. } | Ev::Login { .. } | Ev::Url(..) | Ev::Title(..) | Ev::Visited { .. } if self.ending.is_some() || self.quitting => return,
            Ev::Loading(id, false) if self.ending.is_some() => return self.emptied(id),
            Ev::Cmd(c) => self.command(c),
            Ev::PageKey(id, c) => self.page_key(id, c),
            Ev::Save(s) => self.save_where(s),
            Ev::Fetched(op, private) => self.fetched(op, private),
            Ev::GoesOn(before, op) => self.goes_on(before, op),
            Ev::Watch => self.watch_downloads(),
            Ev::Fly(n, what) => self.fly_click(n, what),
            Ev::PlaceFly => {
                self.show_fly();
                self.show_question();
            }
            Ev::Asks(id, q) => return self.asks(id, q),
            Ev::Reply(r, since) => return self.question_answered(r, since),
            Ev::NewPage(id) => {
                if self.has_question(id) {
                    self.drop_questions(id);
                }
                // The page before is gone, and with it the only one that could still put something in these.
                for t in self.tabs.iter().filter(|t| t.unseen && t.from == Some(id) && !t.awaits_page() && t.shared.downloads.get() == 0) {
                    // It may have done so just before.
                    let n = t.id;
                    if let Some(l) = t.live() { l.filled(move |yes| post(Ev::LastLook(n, yes))) }
                }
            }
            Ev::Leaving => self.close_hanging(),
            Ev::FlyLeft => self.fly_left(),
            Ev::Unanswered => {
                let late = |t: &Tab| t.shared.offered_key.get().filter(|o| o.1.elapsed() + Duration::from_millis(50) >= web::UNANSWERED).map(|o| (t.id, o.0));
                if let Some((id, c)) = self.tabs.iter().find_map(late) {
                    if let Some(i) = self.index(id) { self.tabs[i].shared.offered_key.take(); }
                    self.page_key(id, c);
                }
            }
            Ev::Closing(id, objects) => if let Some(i) = self.index(id) {
                if objects {
                    self.activate(i); // the question is in the page
                }
                if let Some(l) = self.tabs.get(i).and_then(Tab::live) { l.ask_to_close(&self.tabs[i].shared) }
            },
            Ev::Environment(r) => {
                self.env_pending = false;
                match r {
                    Ok(env) => {
                        self.env = Some(env);
                        if self.env_proxy != self.proxy() {
                            self.restart_engine(); // an account was linked or unlinked meanwhile
                        }
                        for i in 0..self.tabs.len() {
                            if matches!(self.tabs[i].content, Content::Creating) {
                                self.create(i);
                            }
                        }
                        self.start_bubble();
                    }
                    Err(e) if self.engine_busy(&e) => {}
                    Err(e) => {
                        self.closing = None;
                        self.close_popup();
                        self.tabs.iter_mut().filter(|t| matches!(t.content, Content::Creating)).for_each(Tab::unload);
                        alert(&format!("The web engine could not start.\n\n{e}"));
                    }
                }
            }
            Ev::Controller(id, r) => self.controller_ready(id, r),
            // Old data goes before anything opens.
            Ev::Ready(id) if (self.sweeping.is_some() || self.putting_back.is_some() || !self.going.is_empty()) && self.tabs.iter().any(|t| t.id == id && !t.private) => self.held.push(id),
            Ev::Ready(id) if self.plugins.holding() && self.tabs.iter().any(|t| t.id == id && !t.private) => self.held.push(id),
            Ev::Ready(id) if self.no_filters_yet() && self.tabs.iter().any(|t| t.id == id && !t.url.is_empty()) => self.held.push(id),
            Ev::Ready(id) => if let (Some(env), Some(i)) = (self.env.clone(), self.index(id)) {
                let born = self.birth();
                let t = &mut self.tabs[i];
                // Its page finds what it had stored, unless the tab went somewhere else meanwhile.
                let packed = t.packed.take().filter(|p| t.pop_up.is_none() && !t.shared.ready.get() && address::origin(&t.url).as_ref() == Some(&p.origin));
                if let (Some(p), Content::Live(l)) = (packed, &t.content) {
                    if signin::unpack(l, id, &p).is_ok() {
                        t.giving = Some(p);
                        return; // `Ev::Unpacked` continues
                    }
                }
                let pop_up = t.pop_up.take();
                if pop_up.is_some() {
                    t.shared.born.set(born); // the engine puts another page in its place
                }
                if let Content::Live(l) = &t.content {
                    let page = t.url.clone();
                    if pop_up.is_some() {
                        // Until its page arrives, the window is blank and belongs to the page that opened it.
                        t.wanted = address::host(&page).map(|_| page.clone());
                        t.url = "about:blank".into();
                        t.by_page = true;
                    }
                    if let (false, Some(dir)) = (t.shared.ready.get(), &self.state.download_dir) { l.download_to(Some(&**dir).filter(|_| !self.no_folder)) }
                    if !t.shared.ready.replace(true) && web::open_first(&env, l, t.shared.clone(), self.shields.clone(), &self.guard, pop_up, &page).is_err() {
                        // Without blocking and its other protections, a page must not open.
                        self.empty(i);
                        self.tabs[i].crashed = true;
                    }
                }
                self.apply_dark(i);
                self.apply_canvas(i);
                if i == self.active && !self.composing() {
                    self.show_address();
                }
            },
            Ev::Unpacked { id, script } => {
                self.with(id, |t| t.unpacking = Some(script));
                post(Ev::Ready(id));
            }
            Ev::Update => while let Ok(s) = self.updates.1.try_recv() { self.update = s; },
            Ev::Addons => self.addons_news(),
            Ev::Kept(n, cookies) => return self.kept(n, cookies),
            Ev::Stored(id, packed) => return self.stored(id, packed),
            Ev::Given(id) => return self.with(id, |t| {
                if t.live().is_some_and(|l| address::origin(&l.source()) == t.giving.as_ref().map(|g| g.origin.clone())) { t.stop_giving() }
            }),
            Ev::Gathered => {
                if self.gathering.as_mut().is_some_and(|g| !std::mem::take(g).is_empty()) { self.close_now() }
                return;
            }
            Ev::Overdue => return if let Some(n) = self.parting.first().map(|p| p.1) {
                self.kept(n, vec![]);
                if !self.parting.is_empty() {
                    post(Ev::Overdue);
                }
            },
            Ev::PutBack => if self.putting_back.take().is_some() {
                self.held.drain(..).for_each(|id| post(Ev::Ready(id)));
            },
            Ev::Loading(id, on) => {
                // Only for the first page: later the site may have emptied its storage on purpose.
                if let Some(l) = self.tabs.iter().find(|t| t.id == id && !on && t.giving.is_some()).and_then(Tab::live) {
                    l.stored(move |a| if a.is_some() { post(Ev::Given(id)) }); // not from an error, or the blank page a tab begins with
                }
                if !on {
                    self.note_frames(id);
                }
                // Nothing came of an address that led to a download, or that the page held up:
                // the address bar must show what is really on screen.
                if let Some(i) = self.index(id).filter(|_| !on) {
                    let t = &self.tabs[i];
                    let real = t.live().filter(|_| t.shared.ready.get() && t.shared.trying.borrow().is_none() && !t.shared.being_replaced() && !t.going).map(Live::source);
                    if let Some(real) = real.filter(|r| !r.is_empty() && (t.by_page || r != "about:blank") && *r != t.url) {
                        self.tabs[i].url = real;
                        self.changed = true;
                        if i == self.active && !self.composing() {
                            self.show_address();
                        }
                    }
                }
                self.with(id, |t| {
                t.loading = on;
                if on {
                    (t.no_https, t.retry, t.refused, t.going, t.reading, t.popped) = (None, None, None, false, false, false);
                }
                if let (false, Content::Live(l)) = (on, &t.content) {
                    if let Some(y) = t.return_to.take() {
                        l.scroll_to(y);
                    }
                }
                });
                if !on && self.offer.as_ref().is_some_and(|o| o.0 == id) {
                    self.offer_login();
                }
            }
            Ev::Url(id, url) => {
                self.note_site(id, &url);
                self.with(id, |t| {
                    if url != "about:blank" {
                        t.wanted = None;
                    }
                    t.url = url;
                });
                self.changed = true;
                self.list_version += 1;
                if let Some(i) = self.index(id) {
                    self.apply_dark(i);
                    self.apply_canvas(i);
                }
                if self.tabs[self.active].id == id && !self.composing() {
                    self.show_address();
                }
            }
            Ev::Title(id, title) => {
                if let Some(t) = self.tabs.iter().find(|t| t.id == id && !t.private) {
                    self.history.set_title(&t.url, &title);
                }
                // Saved along with the next real change. Some pages change their title all the time.
                self.with(id, |t| t.title = title);
            }
            Ev::Favicon { id, url, png } => {
                if self.tabs.iter().any(|t| t.id == id && !t.private) && self.icons.visited(&url, &png, &self.kept_icons()) {
                    self.changed = true;
                    self.list_version += 1;
                }
                self.with(id, |t| {
                    t.icon = Icon::from_png(&png);
                    t.icon_from = (url, png);
                });
            }
            Ev::Fullscreen(id, on) => {
                // A video in the other half of a split view becomes the active tab first.
                if let Some(i) = self.index(id).filter(|_| on && self.partner() == Some(id)) {
                    self.activate(i);
                }
                if self.side_open == Some(id) && on != self.restore_to.is_some() {
                    self.full = on.then_some(id);
                    self.set_fullscreen(on);
                } else if self.tabs[self.active].id == id && (on || !self.by_key) {
                    self.set_fullscreen(on);
                }
            }
            Ev::OpenTab { url, private, background } => {
                let at = self.add_tab(url, String::new(), private);
                if background { self.load(at) } else { self.activate(at) }
            }
            Ev::HandOver { id, url, asked, page } => self.hand_over(id, &url, asked, &page),
            Ev::PopUp { opener, url, private, background, sized, pop_up } => {
                if address::is_own_page(&url) {
                    return; // not for websites to open
                }
                // The page that waits for a sign-in stays awake, also if that is in a tab of the usual size.
                let tied = sized || security::sign_in(&url);
                // Many sites open an empty window at each click, for an ad that is blocked. It isn't shown before something is in it.
                let unseen = !background && nothing(&url);
                if unseen {
                    self.few_vacant(opener);
                }
                let at = self.add_tab(if url.is_empty() { "about:blank".into() } else { url }, String::new(), private);
                self.tabs[at].pop_up = Some(pop_up);
                self.tabs[at].opener = Some(opener).filter(|_| tied);
                self.tabs[at].from = Some(opener);
                (self.tabs[at].vacant, self.tabs[at].unseen) = (Some(Instant::now()), unseen);
                unsafe { SetTimer(Some(self.hwnd), VACANT, 300, None); }
                let id = self.tabs[at].id;
                // Links stay with the tabs they came from.
                if let Some(from) = self.index(opener).filter(|&i| self.tabs[i].side.is_none()) {
                    self.tabs[at].workspace = self.tabs[from].workspace;
                    if !unseen { self.set_group(id, self.tabs[from].group) }
                }
                let Some(at) = self.index(id) else { return };
                if background || unseen { self.load(at) } else { self.activate(at) }
            }
            Ev::CloseTab(id) => {
                if let Some(i) = self.index(id) {
                    // The engine asks for this too, if all that a new window got is a download.
                    if self.tabs[i].shared.fetched.get() && self.tabs[i].shared.untouched_window() {
                        if self.only_a_download(i) {
                            self.close_but_fetch(i);
                        }
                        return self.refresh();
                    }
                    // If it wasn't the user who closed it, they go back to where they were.
                    if self.tabs[i].shared.leaving.get().is_none() {
                        self.tabs[i].opener = self.tabs[i].from;
                    }
                    self.close_tab(i);
                }
            }
            Ev::Vacant => self.watch_vacant(),
            Ev::Filled(id, true) | Ev::LastLook(id, true) => self.arrived(id),
            Ev::LastLook(id, false) => if let Some(i) = self.index(id).filter(|&i| self.tabs[i].unseen && !self.tabs[i].awaits_page() && self.tabs[i].shared.downloads.get() == 0) {
                self.close_tab(i);
            },
            Ev::Filled(id, false) => self.with(id, |t| t.looked = None),
            Ev::PutAway(id, objects) => if let Some(i) = self.index(id) {
                self.tabs[i].shared.objects.set(objects);
                if self.may_unload(i) { self.put_away(i) }
            },
            Ev::Objects(id, objects) => self.may_close(id, objects),
            Ev::Stayed(id) => if let Some(i) = self.index(id) {
                let t = &self.tabs[i];
                let real = t.live().filter(|_| t.going && t.shared.trying.borrow().is_none() && !t.shared.being_replaced()).map(Live::source);
                if let Some(real) = real.filter(|r| !r.is_empty() && r != "about:blank") {
                    self.tabs[i].going = false;
                    self.tabs[i].url = real;
                    self.changed = true;
                    if i == self.active && !self.composing() {
                        self.show_address();
                    }
                }
            },
            Ev::Fetching { id, empty } => if let Some(i) = self.index(id).filter(|&i| self.only_a_download(i)) {
                if empty { self.close_but_fetch(i) } else if let Some(l) = self.tabs[i].live() { l.if_empty(id) }
            },
            Ev::Crashed(id) => if let Some(i) = self.index(id) {
                self.drop_questions(id);
                self.tabs[i].url = self.tabs[i].lasting_url().into();
                self.empty(i);
                self.tabs[i].crashed = true;
                self.after_crash(&[id]);
            },
            Ev::EngineDied if self.closing.is_some() => {}
            Ev::EngineDied => {
                self.end_questions();
                self.close_popup();
                self.plugins.engine_gone();
                self.env = None;
                self.fetching.clear();
                self.going.clear(); // `forget_late` goes on, and what is left is deleted when it runs again
                for p in &self.parting {
                    post(Ev::Kept(p.1, vec![]));
                }
                // The other tabs load when they are opened, like any that was put away.
                let seen = [Some(self.tabs[self.active].id), self.partner(), self.side_open];
                let mut stopped = vec![];
                for t in &mut self.tabs {
                    if !matches!(t.content, Content::Empty) {
                        t.url = t.lasting_url().into();
                        t.unload();
                        t.crashed = seen.contains(&Some(t.id));
                        stopped.push(t.id);
                    }
                }
                self.after_crash(&stopped);
            }
            Ev::EngineGone => self.engine_gone(),
            Ev::Instead(id, url) => self.with(id, |t| {
                if let Some(l) = t.live() { l.navigate(&url) }
                t.wanted = t.wanted.take().map(|_| url);
            }),
            Ev::NoHttps { id, url } => self.offer_http(id, url),
            Ev::Notify(q) => {
                let Some(origin) = address::origin(&q.site()) else { return };
                let host = site_name(&origin);
                if dialog::confirm(self.hwnd, "Notifications", &format!("Let {host} show notifications?\n\nYou can change this under Security > Site permissions.")) {
                    q.allow();
                }
            }
            Ev::Asked => {
                self.asked = Some(Instant::now() + Duration::from_secs(120));
                return;
            }
            Ev::Permissions(found) => {
                // Ones that are still to be changed were already updated here.
                if self.state.permission_changes.is_empty() && self.state.permissions != found {
                    self.state.permissions = found;
                    self.state.permissions.sort_by(|a, b| (site_name(&a.site), a.kind).cmp(&(site_name(&b.site), b.kind)));
                    self.changed = true;
                    self.list_version += 1;
                    self.take_back_permissions();
                }
            }
            Ev::Nord => self.nord_news(),
            // Nothing may open any more, or it would seem to hold what keeps the user signed in.
            Ev::Plugins(_) if self.ending.is_some() || self.quitting || self.leaving => return,
            Ev::Plugins(news) => {
                let quiet = matches!(news, News::Time | News::Told(..));
                self.plugin_news(news);
                if quiet {
                    return;
                }
            }
            Ev::Land(held, to) => self.land(held, to),
            Ev::Fold(g) => self.command(Cmd::Collapse(g)),
            Ev::Drop(from, place) => self.drop_mark(from, place),
            // The page may have started something since it was asked.
            Ev::Sleep { id, .. } if !self.index(id).is_some_and(|i| self.may_rest(i)) => {}
            // Between two songs, or while the next one loads.
            Ev::Sleep { id, on: true, .. } if self.index(id).is_some_and(|i| self.tabs[i].heard.is_some_and(|h| h.elapsed() < LONGEST_SILENCE) && (!self.tabs[i].muted || self.may_call(&self.tabs[i]))) => self.with(id, |t| t.claimed = Some(Instant::now())),
            Ev::Canvas(id) => if let Some(i) = self.index(id) { self.apply_canvas(i) },
            Ev::Settle => (0..self.tabs.len()).for_each(|i| self.apply_canvas(i)),
            Ev::Sleep { id, scroll, past, future, packed, .. } => {
                self.with(id, |t| {
                    if let Content::Live(l) = &t.content {
                        l.suspend(id);
                        t.scroll = scroll;
                        t.resting = Some((past, future));
                        t.note_stored(packed);
                    }
                });
            }
            Ev::Slept(id, ok) => {
                self.with(id, |t| {
                    // Asked of the engine, as the answer may be from before the page was last shown.
                    t.asleep = !t.shown && t.live().is_some_and(Live::suspended);
                    if let (false, false, false, Some(l)) = (ok, t.asleep, t.shown, t.live()) {
                        l.show(false); // in case the engine missed that it is hidden, one reason to refuse
                        t.refusals = (t.refusals.0 + 1, Instant::now() + Duration::from_secs((5 << t.refusals.0.min(4)).min(60)));
                    }
                });
            }
            Ev::Refresh => {}
            Ev::ShowAddress => if !self.editing() {
                self.show_address();
            },
            Ev::Visited { id, url, title } => {
                if self.tabs.iter().any(|t| t.id == id && !t.private && t.side.is_none()) {
                    self.history.visit(&url, &title, history::now());
                    self.list_version += 1;
                }
                return;
            }
            Ev::Typed => {
                self.typed = text_of(self.edit);
                self.sound(Sound::Key);
                self.show_suggestions();
                return;
            }
            Ev::Pick(by) => {
                self.pick(by);
                return;
            }
            Ev::PickRow(i) => {
                if let Some(url) = self.suggested.get(i).cloned() {
                    self.go(url);
                }
            }
            Ev::HideSuggestions => {
                self.hide_suggestions();
                return;
            }
            Ev::Find => {
                self.list_version += 1;
                self.list_shown = None;
            }
            Ev::OpenFirst => {
                if let Some(i) = self.list_items.iter().position(|u| self.item_url(u).is_some()) {
                    self.open_row(i, false);
                }
            }
            Ev::Scroll(rows) => VIEW.with_borrow_mut(|v| if let Some(v) = v { v.scroll_panel(rows) }),
            Ev::ScrollPage(by) => VIEW.with_borrow_mut(|v| if let Some(v) = v { v.scroll_panel(by * v.page_rows()) }),
            Ev::Step(by) => VIEW.with_borrow_mut(|v| if let Some(v) = v { v.step(by) }),
            Ev::Press => if let Some((i, x, y)) = VIEW.with_borrow(|v| v.as_ref().and_then(View::chosen_row)) {
                match self.list_items.get(i) {
                    Some(&Item::Choose(c)) => self.choose(c, Some(POINT { x, y })),
                    _ => self.open_row(i, false),
                }
            }
            Ev::Address(text) => {
                self.hide_suggestions();
                self.sound(Sound::Enter);
                if !text.is_empty() && address::is_extension(&self.tabs[self.active].url) && text == self.shown_address() {
                    self.command(Cmd::Reload); // the name of the extension, not something to search for
                } else if !text.trim().is_empty() {
                    let url = self.extension_address(&text).unwrap_or_else(|| address::to_url(&text, &self.state.search));
                    self.go(url);
                }
            }
            Ev::ResetAddress if self.hide_suggestions() => unsafe {
                // The first Esc only closes the list and brings back what was typed.
                let _ = SetWindowTextW(self.edit, &HSTRING::from(self.typed.as_str()));
                SendMessageW(self.edit, EM_SETMODIFY, Some(WPARAM(1)), None); // still the user's text
                SendMessageW(self.edit, EM_SETSEL, Some(WPARAM(i32::MAX as usize)), Some(LPARAM(-1)));
            },
            Ev::ResetAddress => {
                self.show_address();
                self.focus_page();
            }
            Ev::Click(h) => self.click(h),
            Ev::MiddleClick(Hit::Tab(i) | Hit::Close(i)) => if let Some(i) = self.from_strip(i) {
                self.sound(Sound::Close);
                self.ask_and_close(i);
            },
            Ev::MiddleClick(Hit::Dial(index)) => self.command(Cmd::OpenDial { index, background: true }),
            Ev::MiddleClick(Hit::Row(i)) => if !matches!(self.list_items.get(i), Some(Item::Do(_) | Item::Choose(_))) {
                self.open_row(i, true);
            },
            Ev::MiddleClick(Hit::Mark(i)) => self.open_mark(i, true),
            Ev::MiddleClick(_) => {}
            Ev::RightClick(h @ (Hit::Mark(_) | Hit::More | Hit::Marks), at) => self.mark_options(h, at),
            Ev::RightClick(Hit::Row(i) | Hit::Remove(i), at) => self.row_options(i, at),
            Ev::RightClick(h, at) => self.options(h, at),
            Ev::Focused(id) => {
                self.fly_left();
                self.focused(id)
            }
            Ev::Login { id, login } => self.signed_in(id, login),
            Ev::Picture { title, png } => self.keep_picture(&title, png),
            Ev::Tell(text) => {
                self.sound(Sound::Error);
                alert(text);
            }
            Ev::Certificate { id, url, found } => self.show_certificate(id, &url, found),
            Ev::PoppedOut(id, out) => self.with(id, |t| t.popped = out),
            Ev::Reading(id) => self.with(id, |t| t.reading = true),
            Ev::Swept(n, _) if n != self.sweep => {}
            // An answer that comes late still means that it is done.
            Ev::Swept(_, ok) => {
                self.state.clear_pending &= !ok;
                if ok { self.state.forget_pending.clear() }
                self.changed = true;
                self.sweeping = None;
                self.held.drain(..).for_each(|id| post(Ev::Ready(id)));
            },
            Ev::Cleared(ok) => return self.finish(ok),
            Ev::Layout => {
                self.hide_suggestions();
                self.layout();
                self.show_fly();
            }
            Ev::Dpi(dpi, r) => {
                self.keep_typed();
                self.question_since = None; // drawn anew
                VIEW.with_borrow_mut(|v| if let Some(v) = v { v.dpi = dpi; v.fonts = Fonts::new(dpi); });
                self.apply_font();
                unsafe { let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE); }
                self.layout();
            }
            Ev::Tick => {
                if let Some(o) = self.objecting.as_mut().filter(|o| !o.0.is_empty() && o.1.elapsed().as_secs() >= 3) {
                    // Pages that don't answer. One may still be asking the user something itself.
                    let silent = std::mem::take(&mut o.0);
                    let lose = self.tabs.iter().any(|t| silent.contains(&t.id) && (t.shared.typed.get() || self.has_question(t.id) || t.shared.leaving.get().is_some()));
                    if !lose || dialog::either(self.hwnd, "Drakonyx", "Close Drakonyx?", "A page you used doesn't respond. Changes in it may not be saved.", "Close", "Stay") {
                        post(Ev::Close);
                    } else {
                        self.objecting = None;
                    }
                }
                self.rest_idle_tabs();
                self.keep_limits();
                self.end_fetched();
                self.look_after();
                self.look_after_addons();
                dust::wake(self.hwnd);
                self.watch_attempts();
                for t in self.tabs.iter().filter(|t| !t.private && t.side.is_none()) {
                    if let Some(url) = t.shared.passed.take() {
                        self.history.visit(&url, if url == t.url { &t.title } else { "" }, history::now());
                        self.list_version += 1;
                    }
                }
                if self.closing.is_some_and(|t| Instant::now() >= t) {
                    self.engine_gone();
                    self.refresh();
                }
                if let Some(until) = self.asked {
                    self.fetch_permissions();
                    if Instant::now() > until {
                        self.asked = None;
                    }
                }
                let unknown = self.state.nord.as_ref().is_some_and(|n| n.on && n.servers().is_empty());
                let failing = self.vpn_status() == Some(Status::Failing);
                if unknown && self.servers_asked.elapsed().as_secs() >= 20 || failing && self.servers_asked.elapsed().as_secs() >= 60 {
                    self.fetch_servers(true);
                }
                if std::mem::take(&mut self.changed) {
                    self.save();
                }
                // It can grow to several hundred KB, so it is written at most once a minute.
                if self.history.changed && self.history_saved.elapsed().as_secs() >= 60 {
                    self.history.save(&self.dir);
                    self.history_saved = Instant::now();
                }
                return;
            }
            Ev::FocusPage if self.focus_bubble() => {}
            // It went on to the address box or the downloads meanwhile, as when one of them is what brought the window to the front.
            Ev::FocusPage if [self.edit, self.find, self.fly].contains(&unsafe { GetFocus() }) => {}
            Ev::FocusPage => {
                self.focus_page();
                if !self.editing() {
                    self.show_address(); // not what was being typed before switching to another program
                }
            }
            Ev::Filters => {
                while let Ok(c) = self.filters.try_recv() {
                    self.shields.install(c);
                }
                self.held.drain(..).for_each(|id| post(Ev::Ready(id)));
            }
            Ev::Close if self.gathering.is_some() || self.ending.is_some() || self.quitting || self.leaving && !self.parting.is_empty() => return,
            Ev::Close if self.ask_before_exit() => return,
            Ev::Close if !self.leaving && !self.updating && self.downloading()
                && !dialog::confirm(self.hwnd, "Close Drakonyx", "Downloads that haven't finished will stop.\n\nClose Drakonyx now?") => self.objecting = None,
            Ev::Close => {
                update::stop();
                self.stop_adding();
                self.close_popup();
                if self.gather_before_exit() {
                    return; // `Ev::Stored` continues
                }
                return self.close_now();
            }
        }
        self.refresh();
    }

    fn close_now(&mut self) {
        if self.clear_before_exit() {
            return; // `Ev::Cleared` continues
        }
        if self.forget_before_exit() {
            return; // `Ev::Forgotten` continues
        }
        if self.keep_before_exit() {
            return; // `Ev::Kept` continues
        }
        self.finish(false);
    }

    /// Saves everything and closes the window. `cleared` if the site data was deleted just now.
    fn finish(&mut self, cleared: bool) {
        self.gone = true;
        self.saves.clear();
        self.saving = None;
        self.show_fly();
        self.finish_downloads();
        if cleared {
            self.state.clear_pending = false;
            self.state.forget_pending.clear();
        }
        if self.state.clear_on_exit {
            self.history.clear(); // pages may have reported more meanwhile
        }
        self.state.running = false;
        if self.leaving {
            signin::save(&self.dir, &self.cookies);
        }
                // Another program, such as a virus scanner, may have a file open for a moment.
                for _ in 0..20 {
                    self.changed = false;
                    self.save();
                    self.history.save(&self.dir);
                    if !self.changed && !self.history.changed && self.vault.save(&self.dir) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                if self.leaving {
                    self.save_tab_storage();
                }
                self.tabs.iter_mut().for_each(Tab::unload);
                self.fetching.clear();
                unsafe { let _ = DestroyWindow(self.hwnd); }
    }

    fn command(&mut self, c: Cmd) {
        if matches!(c, Cmd::Reload | Cmd::ReloadFresh | Cmd::Back | Cmd::Forward | Cmd::Shields) {
            self.drop_questions(self.tabs[self.active].id);
        }
        let live = self.tabs[self.active].live();
        match c {
            Cmd::NewTab | Cmd::NewPrivate => {
                self.sound(Sound::Open);
                let at = self.add_tab(String::new(), String::new(), c == Cmd::NewPrivate);
                self.activate(at);
            }
            Cmd::CloseTab => {
                self.sound(Sound::Close);
                self.ask_and_close(self.active);
            }
            Cmd::Reopen => {
                if !self.closed.is_empty() {
                    self.reopen(self.closed.len() - 1);
                }
            }
            Cmd::Next | Cmd::Previous | Cmd::Go(_) | Cmd::Last => {
                let strip = self.strip();
                let (n, at) = (strip.len(), strip.iter().position(|&i| i == self.active).unwrap_or(0));
                let to = match c { Cmd::Next => (at + 1) % n, Cmd::Previous => (at + n - 1) % n, Cmd::Go(i) => i, _ => n - 1 };
                if let Some(&i) = strip.get(to) {
                    self.activate(i);
                }
            }
            Cmd::FocusAddress => self.focus_address(),
            Cmd::Back => self.tabs[self.active].go(true),
            Cmd::Forward => self.tabs[self.active].go(false),
            Cmd::Reload | Cmd::ReloadFresh if live.is_some() && self.tabs[self.active].refused.is_some() => {
                let t = &mut self.tabs[self.active];
                t.shared.fresh_start();
                self.declined = None;
                if let (Some(url), Some(l)) = (t.refused.take(), t.live()) {
                    l.navigate(&url);
                }
            }
            Cmd::Reload => match live {
                Some(l) => unsafe { let _ = l.view.Reload(); },
                None => self.load(self.active),
            },
            Cmd::ReloadFresh => match live {
                Some(l) => tools::reload_fresh(&l.view),
                None => self.load(self.active),
            },
            Cmd::Bookmark => self.toggle_bookmark(),
            Cmd::Shields => {
                if let Some(h) = address::host(&self.tabs[self.active].url) {
                    let off = !self.shields.off.borrow().contains(&h);
                    if off { self.shields.off.borrow_mut().insert(h.clone()); } else { self.shields.off.borrow_mut().remove(&h); }
                    // What is done in a private tab lasts only until Drakonyx closes.
                    if !self.tabs[self.active].private {
                        if off { self.state.shields_off.insert(h); } else { self.state.shields_off.remove(&h); }
                        self.changed = true;
                    }
                    if let Some(l) = self.tabs[self.active].live() {
                        unsafe { let _ = l.view.Reload(); }
                    }
                }
            }
            Cmd::Fullscreen => {
                let on = self.restore_to.is_none();
                self.set_fullscreen(on);
                self.by_key = on;
            }
            Cmd::Print => if let Some(Ok(v)) = live.map(|l| l.view.cast::<ICoreWebView2_16>()) {
                unsafe { let _ = v.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER); }
            },
            Cmd::Downloads => self.list_downloads(),
            // Any page will do: the window covers all of them.
            Cmd::TaskManager => if let Some(Ok(v)) = live.or_else(|| self.tabs.iter().find_map(Tab::live)).map(|l| l.view.cast::<ICoreWebView2_6>()) {
                unsafe { let _ = v.OpenTaskManagerWindow(); }
            } else {
                alert("No page is open, so there is nothing to show. Open a website first.");
            },
            Cmd::ClearData => self.clear_data(),
            Cmd::Default => setup::choose_default(),
            Cmd::About => alert(concat!("Drakonyx ", env!("CARGO_PKG_VERSION"),
                "\n\nInterface, tabs and blocking: Rust\nAd blocking: EasyList and uBlock filters\nWeb engine: Microsoft WebView2 (Chromium)")),
            Cmd::Source => {
                let at = self.add_tab("https://github.com/AkiraStryx/drakonyx".into(), "Drakonyx".into(), false);
                self.activate(at);
            },
            Cmd::Quit => post(Ev::Close),
            Cmd::OpenBookmark(i) => if let Some(p) = self.state.bookmarks.get(i) {
                let url = p.url.clone();
                self.go(url);
            },
            Cmd::OpenBookmarkTab { index, private } => if let Some(b) = self.state.bookmarks.get(index) {
                let at = self.add_tab(b.url.clone(), b.title.clone(), private);
                if private { self.activate(at) } else { self.load(at) }
            },
            Cmd::RemoveBookmark(i) => if i < self.state.bookmarks.len() {
                self.state.bookmarks.remove(i);
                self.bookmarks_changed();
            },
            Cmd::BookmarksBar => {
                self.state.bookmarks_bar = !self.state.bookmarks_bar;
                self.changed = true;
                self.list_version += 1;
            }
            Cmd::RenameBookmark(i) => if let Some(b) = self.state.bookmarks.get(i) {
                let name = dialog::ask(self.hwnd, "Rename bookmark", "Name:", &b.title, false);
                if let (Some(name), Some(b)) = (name.filter(|n| !n.is_empty()), self.state.bookmarks.get_mut(i)) {
                    b.title = name;
                    self.bookmarks_changed();
                }
            },
            Cmd::MoveBookmark { index, to } => {
                let folder = to.and_then(|(i, depth)| Some(self.state.bookmarks.get(i)?.folder.get(..depth)?.to_vec())).unwrap_or_default();
                bookmarks::put(&mut self.state.bookmarks, index, folder);
                self.bookmarks_changed();
            }
            Cmd::MoveToNewFolder(i) => if i < self.state.bookmarks.len() {
                if let Some(name) = dialog::ask(self.hwnd, "New folder", "Name of the folder:", "", false).filter(|n| !n.is_empty()) {
                    bookmarks::put(&mut self.state.bookmarks, i, vec![name]);
                    self.bookmarks_changed();
                }
            },
            Cmd::RenameFolder(i, depth) => if let Some(path) = self.folder(i, depth) {
                let name = dialog::ask(self.hwnd, "Rename folder", "Name of the folder:", &path[depth - 1], false);
                let taken = |n: &String| *n != path[depth - 1] && {
                    let mut new = path.clone();
                    new[depth - 1].clone_from(n);
                    self.state.bookmarks.iter().any(|b| b.folder.starts_with(&new))
                };
                let name = name.filter(|n| !n.is_empty()).filter(|n| !taken(n) || dialog::confirm(self.hwnd, "Rename folder",
                    &format!("There is already a folder “{n}” here. Put everything into that one?\n\nThis can't be undone.")));
                if let Some(name) = name {
                    bookmarks::rename_folder(&mut self.state.bookmarks, &path, &name);
                    self.bookmarks_changed();
                }
            },
            Cmd::RemoveFolder(i, depth) => if let Some(path) = self.folder(i, depth) {
                let n = self.state.bookmarks.iter().filter(|b| b.folder.starts_with(&path)).count();
                let text = format!("Remove the folder “{}” and the {} in it?\n\nThis can't be undone.", path[depth - 1], count(n, "bookmark"));
                if dialog::confirm(self.hwnd, "Remove folder", &text) {
                    self.state.bookmarks.retain(|b| !b.folder.starts_with(&path));
                    self.bookmarks_changed();
                }
            },
            Cmd::Permissions => {
                self.fetch_permissions();
                self.open_own_page(address::PERMISSIONS);
            }
            Cmd::SetPermission(i, state) => self.set_permission(i, state),
            Cmd::RefuseEverywhere(kind) => {
                if !self.state.refused.remove(&kind) {
                    self.state.refused.insert(kind);
                }
                self.guard.refused.borrow_mut().clone_from(&self.state.refused);
                self.changed = true;
                self.take_back_permissions();
                self.fetch_permissions();
                // Private tabs aren't listed anywhere, so what they were allowed is simply taken back.
                if let Some(l) = self.tabs.iter().filter(|t| t.private).find_map(Tab::live) {
                    let _ = l.take_back(self.state.refused.iter().copied().collect());
                }
            }
            Cmd::Https => {
                self.state.https = !self.state.https;
                self.guard.https.set(self.state.https);
                self.changed = true;
            }
            Cmd::LinkNord => self.link_nord(),
            Cmd::GetToken => {
                let at = self.add_tab(nord::ACCOUNT.into(), String::new(), false);
                self.activate(at);
            }
            Cmd::UnlinkNord => if dialog::confirm(self.hwnd, "Unlink NordVPN",
                "Unlink your NordVPN account?\n\nDrakonyx will use your normal connection, open pages will reload and private tabs will lose their data.") {
                self.state.nord = None;
                if let Some(v) = &self.vpn {
                    v.off();
                }
                self.save();
                self.restart_engine();
            },
            Cmd::Vpn(on) => self.switch_vpn(on, |n| n.on = on),
            Cmd::Country(c) => self.switch_vpn(true, |n| {
                n.choose(c);
                n.on = true;
            }),
            Cmd::History => self.open_own_page(address::HISTORY),
            Cmd::Bookmarks => self.open_own_page(address::BOOKMARKS),
            Cmd::ImportBookmarks(i) => self.import_bookmarks(i),
            Cmd::ImportHistory(i) => self.import_history(i),
            Cmd::Search(i) => {
                self.state.search = address::ENGINES[i].1.into();
                self.changed = true;
            }
            Cmd::UnloadAfter(secs) => {
                self.state.discard_secs = secs;
                self.changed = true;
            }
            _ => self.extra(c),
        }
    }

    fn click(&mut self, h: Hit) {
        match h {
            Hit::Tab(i) => if let Some(i) = self.from_strip(i) {
                if i != self.active {
                    self.sound(Sound::Switch);
                }
                self.activate(i);
            },
            Hit::Close(i) => if let Some(i) = self.from_strip(i) {
                self.sound(Sound::Close);
                self.ask_and_close(i);
            },
            Hit::Group(i) => if let Some(&g) = self.groups_shown.get(i) { self.command(Cmd::Collapse(g)) },
            Hit::Workspace | Hit::SideAdd | Hit::Key => self.menu_below(h),
            Hit::Side(i) => self.command(Cmd::OpenSideApp(i)),
            Hit::PanelReload => self.command(Cmd::PanelReload),
            Hit::PanelOut => self.command(Cmd::PanelOut),
            Hit::PanelClose => self.command(Cmd::PanelClose),
            Hit::Dial(index) => self.command(Cmd::OpenDial { index, background: ctrl_down() }),
            Hit::DialAdd if self.hidden_dials() > 0 => self.menu_below(h),
            Hit::DialAdd => self.command(Cmd::AddDial),
            Hit::Partner => if let Some(id) = self.partner() { self.command(Cmd::Activate(id)) },
            Hit::Plus => self.command(Cmd::NewTab),
            Hit::Back => self.command(Cmd::Back),
            Hit::Forward => self.command(Cmd::Forward),
            Hit::Reload if self.tabs[self.active].loading && self.tabs[self.active].live().is_some() => if let Some(l) = self.tabs[self.active].live() {
                unsafe { let _ = l.view.Stop(); }
            },
            Hit::Reload | Hit::Again => self.command(Cmd::Reload),
            Hit::Star => self.command(Cmd::Bookmark),
            Hit::Vpn => self.vpn_menu(),
            Hit::Field => self.type_at(true),
            Hit::Menu => self.open_menu(),
            Hit::Row(i) => self.open_row(i, ctrl_down()),
            Hit::Remove(i) => self.remove_row(i),
            Hit::Mark(i) => self.open_mark(i, ctrl_down()),
            Hit::More => self.open_hidden_marks(),
            Hit::SearchBox => self.type_at(false),
            Hit::Engine | Hit::PopUps | Hit::Shield | Hit::RowMenu(_) => self.menu_below(h),
            Hit::Offer | Hit::Addon(_) | Hit::Addons => self.addon_clicked(h),
            Hit::Section(i) => {
                VIEW.with_borrow_mut(|v| if let Some(v) = v { v.show_section(i); });
                unsafe { let _ = InvalidateRect(Some(self.hwnd), None, false); }
            }
            Hit::Marks | Hit::None => {}
        }
    }

    fn index(&self, id: u32) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }
    fn with(&mut self, id: u32, f: impl FnOnce(&mut Tab)) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
            f(t);
        }
    }

    fn add_tab(&mut self, url: String, title: String, private: bool) -> usize {
        let new_tab = self.new_tab_page().filter(|n| !private && (url.is_empty() || url == *n));
        let url = new_tab.clone().unwrap_or(url);
        self.next_id += 1;
        self.tabs.push(Tab {
            id: self.next_id, url, title, icon: None, icon_from: Default::default(), private, content: Content::Empty, loading: false,
            crashed: false, asleep: false, scroll: 0, return_to: None, resting: None, packed: None, unpacking: None, giving: None, past: vec![], future: vec![], left_at: Instant::now(), heard: None, claimed: None, opened: Instant::now(), refusals: (0, Instant::now()), shared: Rc::default(),
            been: BTreeSet::new(), pop_up: None, opener: None, from: None, vacant: None, unseen: false, looked: None, no_https: None, retry: None, refused: None, wanted: None, by_page: false, going: false,
            group: None, pinned: false, workspace: self.state.workspace, side: None, shown: false, muted: false, dark: 0, canvas: None, reading: false, popped: false, new_tab,
        });
        self.changed = true;
        self.tabs.len() - 1
    }

    /// Closes a tab as the user asked, unless its page has something to lose and they decide to stay.
    fn ask_and_close(&mut self, i: usize) {
        let Some(id) = self.tabs.get(i).map(|t| t.id) else { return };
        if self.close_asking(id) {
            return;
        }
        let t = &self.tabs[i];
        if t.live().is_none() || !t.shared.used() {
            return self.close_tab(i);
        }
        if t.shared.leaving.get().is_some_and(|at| at.elapsed().as_secs() < 1) {
            return; // a double-click
        }
        unsafe { SetTimer(Some(self.hwnd), LEAVING, 500, None); }
        if let Some(l) = t.live() {
            if i == self.active {
                return l.ask_to_close(&t.shared);
            }
            // The user stays where they are, unless there is something to ask.
            t.shared.leaving.set(Some(Instant::now()));
            t.shared.answers.set(false);
            l.objects(move |o| post(Ev::Closing(id, o)));
        }
    }

    /// Something is in a window that a site opened.
    fn arrived(&mut self, id: u32) {
        let Some(i) = self.index(id) else { return };
        let t = &mut self.tabs[i];
        let from = t.from;
        let soon = t.vacant.take().is_some_and(|v| v.elapsed().as_secs() < 10);
        if !std::mem::take(&mut t.unseen) {
            return;
        }
        if let Some(f) = from.and_then(|f| self.index(f)).filter(|&f| self.tabs[f].side.is_none()) {
            self.set_group(id, self.tabs[f].group);
        }
        let Some(i) = self.index(id) else { return };
        // Not if the user has gone on to something else meanwhile. An app beside the page can open one too.
        let still = from == Some(self.tabs[self.active].id) || soon && (from.is_some() && from == self.side_open || from.is_none_or(|f| self.index(f).is_none()));
        if still && !self.composing() {
            self.activate(i);
        } else {
            self.list_version += 1;
            self.refresh(); // it is among the tabs now
        }
    }

    /// Closes the empty windows that sites opened, if nothing arrives in them.
    fn watch_vacant(&mut self) {
        let waiting: Vec<u32> = self.tabs.iter().filter(|t| t.vacant.is_some()).map(|t| t.id).collect();
        if waiting.is_empty() {
            unsafe { let _ = KillTimer(Some(self.hwnd), VACANT); }
        }
        for id in waiting {
            let Some(i) = self.index(id) else { continue };
            let t = &self.tabs[i];
            // What opened it waits for the user, and both can wait together.
            let held = t.looked.is_some() && t.from.is_some_and(|f| self.has_question(f));
            if matches!(t.content, Content::Empty) {
                // The engine stopped meanwhile, and there is nothing to load again.
                if t.unseen { self.close_tab(i) } else { self.tabs[i].vacant = None }
                continue;
            }
            if held {
                self.tabs[i].looked = Some(Instant::now());
                continue;
            }
            let Some(l) = t.live() else { continue };
            // One that doesn't answer is busy with something the user should see, such as printing. The page that opened it can
            // keep it from answering as well, when it has much to do.
            let busy = t.looked.is_some_and(|l| l.elapsed().as_millis() > if t.unseen { 3500 } else { 1500 });
            // Something else decides about those: a question about its address, the VPN, or the user.
            let decided = t.no_https.is_some() || t.retry.is_some() || t.refused.is_some() || t.pinned || self.partner() == Some(id) || i == self.active && self.composing();
            if !t.shared.untouched_window() || !nothing(&l.source()) || busy || decided || self.has_question(id) {
                self.arrived(id);
                continue;
            }
            // A site may take its time, as before a payment. One that is on screen and got nothing has nothing more to come.
            let long = if t.unseen { 120 } else { 8 };
            if !t.awaits_page() && t.shared.downloads.get() == 0 && !t.shared.fetched.get() && t.vacant.is_some_and(|v| v.elapsed().as_secs() >= long) {
                self.tabs[i].opener = self.tabs[i].from;
                self.close_tab(i);
                self.refresh();
            } else if t.looked.is_none() && t.shared.ready.get() {
                l.filled(move |yes| post(Ev::Filled(id, yes)));
                self.tabs[i].looked = Some(Instant::now());
            }
        }
    }

    /// A page that opens one at each click doesn't fill the memory with them. The oldest is the least likely to be used.
    fn few_vacant(&mut self, from: u32) {
        let of = |t: &Tab| t.unseen && t.from == Some(from);
        while self.tabs.iter().filter(|t| of(t)).count() >= 4 {
            // One that something is on its way to is kept, up to a point.
            let many = self.tabs.iter().filter(|t| of(t)).count() >= 10;
            // Not in the order of the tabs: a new one goes right beside the page that opened it.
            let Some(i) = (0..self.tabs.len()).filter(|&i| { let t = &self.tabs[i]; of(t) && (many || !t.awaits_page() && t.shared.downloads.get() == 0) }).min_by_key(|&i| self.tabs[i].vacant) else { return };
            self.close_tab(i);
        }
    }

    /// Tabs that the user closed and that are still there.
    fn close_hanging(&mut self) {
        // A page with a question isn't among them: `asks` ends the wait. That event can still be on its way.
        let late = |t: &Tab, seconds| t.shared.leaving.get().is_some_and(|at| at.elapsed().as_secs() >= seconds) && !coming(t.id);
        while let Some(i) = self.tabs.iter().position(|t| late(t, if t.shared.answers.get() { 3 } else if t.shared.again.get() { 8 } else { 4 })) {
            let s = self.tabs[i].shared.clone();
            // It worked when it was asked to go. It may still be saving something, or have nothing to say: whether it answers now tells.
            if s.answers.get() && !s.again.replace(true) {
                s.leaving.set(Some(Instant::now()));
                if let Some(l) = self.tabs[i].live() { l.ask_if_working(&s) }
                continue;
            }
            s.leaving.set(None);
            s.again.set(false);
            self.close_tab(i);
        }
        // Asked twice, it answered at once.
        while let Some(i) = self.tabs.iter().position(|t| t.shared.again.get() && t.shared.answers.get() && late(t, 0)) {
            self.tabs[i].shared.leaving.set(None);
            self.tabs[i].shared.again.set(false);
            self.close_tab(i);
        }
        if self.tabs.iter().all(|t| t.shared.leaving.get().is_none()) {
            unsafe { let _ = KillTimer(Some(self.hwnd), LEAVING); }
        }
    }

    /// Asks the pages that the user did something in whether Drakonyx may close. Returns whether to wait for that.
    fn ask_before_exit(&mut self) -> bool {
        self.end_questions(); // a page that waits for an answer can't say anything else
        if self.updating || self.leaving {
            return false; // asked already
        }
        if let Some((waiting, _)) = &self.objecting {
            return !waiting.is_empty();
        }
        let ids: Vec<u32> = self.tabs.iter().filter(|t| t.shared.used()).filter_map(|t| t.live().map(|l| {
            let id = t.id;
            l.objects(move |o| post(Ev::Objects(id, o)));
            id
        })).collect();
        let wait = !ids.is_empty();
        self.objecting = wait.then(|| (ids, Instant::now()));
        wait
    }

    /// One question is enough, however many pages have something to lose.
    fn may_close(&mut self, id: u32, objects: bool) {
        let Some((waiting, _)) = &mut self.objecting else { return };
        if !waiting.contains(&id) {
            return;
        }
        waiting.retain(|w| *w != id);
        if objects {
            waiting.clear();
            if let Some(i) = self.index(id) { self.activate(i) }
            if self.minimized {
                unsafe { let _ = ShowWindow(self.hwnd, SW_RESTORE); }
            }
            if !dialog::either(self.hwnd, "Drakonyx", "Close Drakonyx?", "This page has changes that may not be saved.", "Close", "Stay") {
                self.objecting = None;
                return;
            }
        }
        if self.objecting.as_ref().is_some_and(|o| o.0.is_empty()) { post(Ev::Close) }
    }

    fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        let (was, strip) = (self.tabs[self.active].id, self.strip());
        let place = strip.iter().position(|&s| s == i);
        // Who comes next: the page that opened a sign-in window, the other half of a split view, or the neighbour.
        let opener = self.tabs[i].opener.filter(|&o| self.index(o).is_some_and(|o| strip.contains(&o)));
        let beside = place.and_then(|p| strip.get(p + 1).or(p.checked_sub(1).and_then(|p| strip.get(p)))).map(|&n| self.tabs[n].id);
        let next = opener.or(self.partner()).or(beside);
        let mut t = self.tabs.remove(i);
        if self.split.is_some_and(|(a, b)| a == t.id || b == t.id) {
            self.split = None;
        }
        if self.side_open == Some(t.id) {
            self.side_open = None;
        }
        let sign_in = t.shared.sign_in.take();
        if !t.private && !t.is_new() && t.side.is_none() && !passing(&t.url) && !sign_in.as_ref().is_some_and(|s| s.ticket.is_none()) && t.lasting_url() != "about:blank" {
            self.closed.push(Page { title: t.title.clone(), url: t.lasting_url().into(), group: t.group, workspace: t.workspace, pinned: t.pinned });
            if self.closed.len() > 25 {
                self.closed.remove(0);
            }
        }
        if let Some(s) = sign_in {
            self.sign_in_ended(s);
        }
        let id = t.id;
        let content = std::mem::replace(&mut t.content, Content::Empty);
        let gone = self.closed_with(&t);
        // The engine ends a page's downloads with it.
        let keep = matches!(content, Content::Live(_)) && t.shared.downloads.get() > 0;
        t.shared.kept.set(keep || t.shared.kept.get());
        match content {
            Content::Live(l) if keep && gone.is_empty() => self.hold(l, t.shared.clone(), t.private),
            content if gone.is_empty() => self.let_go(content, t.private),
            content => {
                if keep { self.held_back.push((id, t.shared.clone())) } // `forgotten` continues
                self.forget(gone, &t, content);
            }
        }
        drop(t);
        self.changed = true;
        self.list_version += 1;
        if id != was {
            self.active = self.index(was).unwrap_or(0);
            if self.full == Some(id) {
                self.set_fullscreen(false); // a video in the side panel
            }
            return self.layout();
        }
        // Set before anything draws the active tab.
        self.active = match next.and_then(|n| self.index(n)) {
            Some(n) => n,
            None => self.add_tab(String::new(), String::new(), false),
        };
        if self.restore_to.is_some() {
            self.set_fullscreen(false);
        }
        self.activate(self.active);
    }

    fn activate(&mut self, i: usize) {
        if self.tabs[i].side.is_some() {
            return self.open_panel(self.tabs[i].id);
        }
        self.leave_popup();
        self.tabs[i].unseen = false;
        if i != self.active && self.restore_to.is_some() {
            self.set_fullscreen(false);
        }
        if self.tabs[i].id != self.tabs[self.active].id || self.tabs[i].is_new() {
            VIEW.with_borrow_mut(|v| if let Some(v) = v { v.typing_on_top = false; });
        }
        self.active = i;
        self.changed = true;
        self.state.workspace = self.tabs[i].workspace;
        self.last_in.insert(self.state.workspace, self.tabs[i].id);
        // A page that stopped working is only loaded again when the user asks for it.
        for i in [Some(i), self.partner().and_then(|p| self.index(p))].into_iter().flatten().filter(|&i| !self.tabs[i].crashed).collect::<Vec<_>>() {
            self.load(i);
        }
        self.layout();
        self.show_address();
        self.focus_page();
        if let Some(url) = self.tabs[i].no_https.take() {
            post(Ev::NoHttps { id: self.tabs[i].id, url });
        }
    }

    /// Starts the engine for a tab that has an address but no page.
    fn load(&mut self, i: usize) {
        let t = &mut self.tabs[i];
        if t.url.is_empty() || address::is_own_page(&t.url) || !matches!(t.content, Content::Empty) {
            return;
        }
        t.content = Content::Creating;
        t.crashed = false;
        t.shared.ready.set(false);
        t.loading = true;
        if self.closing.is_some() {
            // `engine_gone` continues.
        } else if self.env.is_some() {
            self.create(i);
        } else if !std::mem::replace(&mut self.env_pending, true) {
            self.start_engine();
        }
    }

    fn start_engine(&mut self) {
        self.env_proxy = self.proxy();
        self.ready_extensions();
        if let Err(e) = web::create_environment(&self.dir, self.env_proxy) {
            post(Ev::Environment(Err(e)));
        }
    }

    /// Closes the engine and starts it again with the proxy that is needed now.
    fn restart_engine(&mut self) {
        let popup = self.close_popup();
        self.plugins.engine_gone();
        let any = popup || !self.fetching.is_empty() || self.tabs.iter().any(|t| !matches!(t.content, Content::Empty));
        let last = self.tabs.iter().position(|t| !t.private && t.live().is_some());
        let last = last.map(|i| std::mem::replace(&mut self.tabs[i].content, Content::Empty)).or_else(|| self.page_without_tab());
        self.fetching.clear();
        self.tabs.iter_mut().for_each(Tab::unload);
        if let Some(content) = last {
            self.let_go(content, false);
        }
        self.going.clear(); // what is left is deleted when the engine is back
        if let Some(env) = self.env.take() {
            // Usually it says when it is gone. This is in case it doesn't.
            let told = web::watch_exit(&env).is_ok();
            self.closing = Some(Instant::now() + Duration::from_secs(if (any || !self.parting.is_empty()) && told { 10 } else { 2 }));
            self.old_env = Some(env);
        }
        for i in [Some(self.tabs[self.active].id), self.partner(), self.side_open].into_iter().flatten().filter_map(|id| self.index(id)).collect::<Vec<_>>() {
            self.load(i);
        }
        self.place_all();
    }

    /// The engine of a Drakonyx that has just ended, such as the version before an update, may take a moment to go, and
    /// lets nobody in who wants other options. Returns whether it is tried again, by `engine_gone`.
    fn engine_busy(&mut self, e: &windows::core::Error) -> bool {
        let again = e.code() == windows::Win32::Foundation::ERROR_INVALID_STATE.to_hresult() && self.engine_tries < 6;
        if again {
            self.engine_tries += 1;
            self.closing = Some(Instant::now() + Duration::from_secs(1));
        }
        again
    }

    fn engine_gone(&mut self) {
        if self.closing.take().is_none() {
            return;
        }
        self.old_env = None;
        if self.tabs.iter().any(|t| matches!(t.content, Content::Creating)) {
            self.env_pending = true;
            self.start_engine();
        }
    }

    fn no_filters_yet(&self) -> bool {
        self.state.block_ads && !self.shields.ready() && Instant::now() < self.filters_by
    }

    /// The port that the engine has to send everything through, if an account is linked.
    /// So does a speed limit, but without the VPN's strictness.
    fn proxy(&self) -> Option<(u16, bool)> {
        let nord = self.state.nord.is_some();
        (nord || self.state.net_limit > 0).then(|| (self.vpn.as_ref().map_or(NOWHERE, |v| v.port), nord))
    }

    fn vpn_status(&self) -> Option<Status> {
        self.state.nord.as_ref().map(|_| self.vpn.as_ref().map_or(Status::Failing, Vpn::status))
    }

    /// Makes the tunnel match the settings.
    fn apply_vpn(&mut self) {
        let Some(v) = &self.vpn else { return };
        let Some(n) = &self.state.nord else { return v.off() };
        if !n.on {
            return v.off();
        }
        let Some(key) = n.key() else {
            v.hold(); // never fall back to the normal connection by itself
            return alert("Drakonyx can't read your NordVPN key any more, so pages are blocked.\n\nIn the menu, unlink NordVPN and link it again, or turn it off.");
        };
        let servers = n.servers();
        let known = !servers.is_empty();
        if known { v.on(key, servers) } else { v.hold() }
        // Even if they are known, get newer ones for next time.
        self.fetch_servers(!known);
    }

    fn fetch_servers(&mut self, apply: bool) {
        let Some(country) = self.state.nord.as_ref().map(|n| n.country) else { return };
        self.servers_asked = Instant::now();
        self.in_background(move || Reply::Servers { country, apply, found: nord::servers(country) });
    }

    fn in_background(&self, work: impl FnOnce() -> Reply + Send + 'static) {
        let (tx, target) = (self.replies.0.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            let _ = tx.send(work());
            unsafe { let _ = PostMessageW(Some(HWND(target as _)), WM_NORD, WPARAM(0), LPARAM(0)); }
        });
    }

    fn link_nord(&mut self) {
        let label = "Paste an access token from your Nord Account.\n\
            To make one, choose “Get an access token” in the menu.\n\
            Open pages reload once it is linked, and private tabs lose their data.";
        if let Some(token) = dialog::ask(self.hwnd, "Link NordVPN", label, "", true).filter(|t| !t.is_empty()) {
            self.linking = true;
            self.in_background(move || Reply::Linked(nord::link(&token)));
        }
    }

    fn nord_news(&mut self) {
        if self.tell_linked && matches!(self.vpn_status(), Some(Status::On(_))) {
            self.tell_linked = false;
            self.refresh();
            alert("NordVPN is linked, and Drakonyx is connected through it.\n\nThe VPN button next to the address bar shows its state. \
                While it is on, pages only load through NordVPN. Other programs are not affected.");
        }
        if matches!(self.vpn_status(), Some(Status::On(_) | Status::Off)) {
            for t in &mut self.tabs {
                // What the user has typed since matters more than the page that didn't come.
                if let (Some(url), Some(l), false) = (t.retry.take(), t.live(), t.shared.typed.get()) {
                    l.navigate(&url);
                }
            }
        }
        while let Ok(reply) = self.replies.1.try_recv() {
            match reply {
                Reply::SaveTo(chosen) => self.save_to(chosen),
                Reply::Fetched(n, what) => self.found(n, what),
                Reply::Folder(there, dir) => if self.state.download_dir.as_ref() == Some(&dir) {
                    self.no_folder = !there;
                    self.tabs.iter().filter_map(Tab::live).for_each(|l| l.download_to(Some(&*dir).filter(|_| there)));
                },
                Reply::Linked(result) => {
                    self.linking = false;
                    match result {
                        Ok(account) => {
                            self.state.nord = Some(account);
                            if self.vpn.is_none() {
                                self.vpn = start_vpn(self.hwnd);
                            }
                            self.save();
                            self.apply_vpn();
                            // Both stop downloads that don't use the VPN yet.
                            self.reload_filters();
                            update::stop();
                            self.update_at = Instant::now() + Duration::from_secs(10);
                            self.restart_without_held();
                            self.tell_linked = true;
                        }
                        Err(e) => alert(&format!("NordVPN could not be linked.\n\n{e}")),
                    }
                }
                Reply::Servers { country, apply, found } => {
                    let Some(n) = self.state.nord.as_mut().filter(|n| n.country == country) else { continue };
                    let Ok(servers) = found else { continue }; // tried again while it is failing
                    n.remember(&servers);
                    self.changed = true;
                    if let (true, true, Some(v), Some(key)) = (apply, n.on, &self.vpn, n.key()) {
                        // It may have recovered by itself meanwhile. Starting again would cut every connection.
                        if !matches!(v.status(), Status::On(_)) {
                            v.on(key, servers);
                        }
                    }
                }
            }
        }
    }

    /// Stops waiting for HTTPS on sites that never answer it.
    fn watch_attempts(&mut self) {
        for t in &self.tabs {
            let late = t.shared.trying.borrow().as_ref().is_some_and(|a| a.1.elapsed().as_secs() >= HTTPS_WAIT);
            if let (true, true, Some(l)) = (late, t.loading, t.live()) {
                t.shared.gave_up.set(true);
                unsafe { let _ = l.view.Stop(); }
            }
        }
    }

    fn offer_http(&mut self, id: u32, url: String) {
        self.arrived(id); // it has something to show: this question, and then the site
        // Without the VPN's connection nothing answers, which says nothing about the site.
        let blocked = matches!(self.vpn_status(), Some(Status::Connecting | Status::Failing));
        if blocked {
            return self.with(id, |t| t.retry = Some(url));
        }
        let Some(host) = address::host(&url) else { return };
        // A page can cause many of these while the question is open. One answer is enough.
        if self.guard.plain.borrow().contains(&host) { // agreed to in another tab
            return self.with(id, |t| if let Some(l) = t.live() { l.navigate(&url) });
        }
        if self.tabs[self.active].id != id && self.partner() != Some(id) && self.side_open != Some(id) {
            return self.with(id, |t| t.no_https = Some(url));
        }
        if self.declined.as_ref().is_some_and(|d| d.0 == id && d.2.elapsed().as_secs() < if d.3 >= 2 { 30 } else if d.1 == host { 3 } else { 0 }) {
            return self.with(id, |t| t.note_refused(url));
        }
        let text = format!("{host} doesn't offer a secure connection.\n\nOthers on the network could read or change what you see and send, \
            so don't enter passwords or card details.\n\nOpen it anyway?");
        if dialog::confirm(self.hwnd, "Not secure", &text) {
            self.guard.plain.borrow_mut().insert(host);
            self.with(id, |t| match t.live() {
                Some(l) if t.shared.ready.get() => l.navigate(&url),
                _ => t.url = url, // opens when the tab is ready
            });
        } else {
            // A page that keeps causing the question gets a rest after two refusals.
            let before = self.declined.as_ref().filter(|d| d.0 == id && d.2.elapsed().as_secs() < 30).map_or(0, |d| d.3);
            self.declined = Some((id, host, Instant::now(), before + 1));
            // What is on screen is still the page from before.
            self.with(id, |t| {
                if let Some(u) = t.live().map(Live::source).filter(|u| !u.is_empty() && (t.by_page || u != "about:blank")) {
                    t.url = u;
                }
                t.note_refused(url);
            });
            if !self.composing() {
                self.show_address();
            }
        }
    }

    fn fetch_permissions(&self) {
        // Private tabs keep theirs apart.
        if let Some(l) = self.tabs.iter().filter(|t| !t.private).find_map(Tab::live) {
            let _ = l.list_permissions();
        }
    }

    fn set_permission(&mut self, i: usize, state: i32) {
        let Some(p) = self.state.permissions.get_mut(i) else { return };
        if state == 1 && self.state.refused.contains(&p.kind) {
            return alert("This is refused on every site. To allow it here, first switch that off in the menu under Security > Refuse on every site.");
        }
        let change = (p.site.clone(), p.kind, state);
        if state == 0 { drop(self.state.permissions.remove(i)) } else { p.allow = state == 1 }
        self.state.permission_changes.retain(|c| (&c.0, c.1) != (&change.0, change.1));
        self.state.permission_changes.push(change);
        self.send_permissions();
        self.changed = true;
        self.list_version += 1;
    }

    /// What a site was allowed before no longer counts once that is refused on every site.
    fn take_back_permissions(&mut self) {
        while let Some(i) = self.state.permissions.iter().position(|p| p.allow && self.state.refused.contains(&p.kind)) {
            self.set_permission(i, 0);
        }
    }

    /// Tells the engine what was changed here. If it isn't running, that waits until it is.
    fn send_permissions(&mut self) {
        if let Some(l) = self.tabs.iter().filter(|t| !t.private).find_map(Tab::live) {
            self.state.permission_changes.retain(|(site, kind, state)| l.set_permission(site, *kind, *state).is_err());
        }
    }

    fn bookmarks_changed(&mut self) {
        self.changed = true;
        self.list_version += 1;
    }

    fn folder(&self, i: usize, depth: usize) -> Option<Vec<String>> {
        Some(self.state.bookmarks.get(i)?.folder.get(..depth)?.to_vec()).filter(|p| !p.is_empty())
    }

    /// Finishes dragging an entry of the bookmarks bar.
    fn drop_mark(&mut self, from: usize, place: Place) {
        let Some(moved) = self.marks.get(from).cloned() else { return };
        match (place, &moved) {
            (Place::Into(n), Mark::Page(i)) => if let Some(Mark::Folder(name)) = self.marks.get(n) {
                bookmarks::put(&mut self.state.bookmarks, *i, vec![name.clone()]);
            },
            (Place::Into(_), _) => return,
            (Place::Before(n), _) => {
                let groups = reordered(&self.marks, &self.state.bookmarks, from, n);
                bookmarks::regroup(&mut self.state.bookmarks, &groups);
            }
        }
        self.bookmarks_changed();
    }

    fn create(&mut self, i: usize) {
        let t = &self.tabs[i];
        if let Some(env) = &self.env {
            if let Err(e) = web::create_controller(env, self.hwnd, t.id, t.private) {
                post(Ev::Controller(t.id, Err(e)));
            }
        }
    }

    fn controller_ready(&mut self, id: u32, r: Result<ICoreWebView2Controller>) {
        let closing = self.closing.is_some(); // it belongs to the engine that is going away
        let i = self.index(id).filter(|&i| !closing && matches!(self.tabs[i].content, Content::Creating));
        let (Some(i), true) = (i, self.env.is_some()) else {
            if let Ok(c) = r { // the tab was closed while its engine started
                unsafe { let _ = c.Close(); }
            }
            return;
        };
        let (others, born) = (self.tabs.iter().any(|t| !t.private && t.live().is_some()), self.birth());
        let t = &mut self.tabs[i];
        t.shared.born.set(born);
        match r.and_then(|c| web::attach(c, id, t.private, t.shared.clone(), self.shields.clone(), self.guard.clone())) {
            Ok(live) => {
                // Only as the first page. Later, the user may have signed in somewhere again.
                let n = self.sweep + 1;
                if !t.private && self.state.clear_pending && self.sweeping.is_none() && !others && live.clear_data(move |ok| post(Ev::Swept(n, ok))).is_ok() {
                    self.sweep = n;
                    self.sweeping = Some(Instant::now() + Duration::from_secs(15));
                }
                let _ = live.protect(self.state.strict_tracking);
                webext::watch_windows(&live.view);
                // Opens its page once `Ev::Ready` arrives.
                if t.muted {
                    tools::mute(&live.view, true);
                }
                // The limit holds best for what the engine starts after this, so it joins even while there is no limit.
                if let (Some(c), Some(env)) = (&self.cpu, &self.env) {
                    c.hold(&tools::process_ids(env));
                }
                if self.state.clear_pending {
                    self.cookies.clear();
                }
                let old = !t.private && !others && !self.state.clear_pending;
                let first = !t.private && self.parting.is_empty();
                t.content = Content::Live(live);
                t.shown = true; // as the engine makes it, so that a background tab is hidden next
                if first && !self.cookies.is_empty() && self.tabs.iter().filter(|t| !t.private && t.live().is_some()).count() == 1 {
                    if let Some(l) = self.tabs[i].live() {
                        self.putting_back = Some(Instant::now() + Duration::from_secs(4));
                        signin::put_back(l, std::mem::take(&mut self.cookies));
                    }
                }
                if old {
                    self.forget_first(i);
                }
                self.send_permissions();
                self.tabs[i].shared.canvas.set(web::Canvas::new());
                self.apply_canvas(i); // before anybody sees it
                self.place_all();
                if !self.tabs[i].private && !others {
                    self.sync_extensions(); // the engine may have only just started
                }
                if let Some(l) = self.tabs[i].live() {
                    tools::prefers_dark(&l.view, self.state.dark_pages);
                }
                if i == self.active && !self.editing() && unsafe { GetFocus() } != self.fly {
                    self.focus_page();
                }
            }
            Err(e) => {
                if self.engine_busy(&e) {
                    self.env = None;
                    return;
                }
                let t = &mut self.tabs[i];
                t.unload();
                t.crashed = true;
            }
        }
        self.show_sign_in(id);
    }

    /// Closes the page of a tab, which stays.
    fn empty(&mut self, i: usize) {
        let t = &mut self.tabs[i];
        let (content, private) = (std::mem::replace(&mut t.content, Content::Empty), t.private);
        t.unload();
        self.let_go(content, private);
    }

    fn go(&mut self, url: String) {
        self.drop_questions(self.tabs[self.active].id);
        let i = self.active;
        self.hide_suggestions();
        if address::is_own_page(&url) {
            self.empty(i);
        }
        let t = &mut self.tabs[i];
        if address::is_own_page(&url) {
            t.packed = None;
            t.title.clear();
            t.icon = None;
            t.icon_from = Default::default();
            t.past.clear();
        } else if address::is_own_page(&t.url) {
            t.title.clear();
        }
        t.url = url;
        t.future.clear();
        t.return_to = None;
        t.shared.fresh_start();
        t.pop_up = None;
        self.declined = None;
        if let Some(s) = t.shared.sign_in.take() {
            self.sign_in_ended(s);
        }
        let t = &mut self.tabs[i];
        (t.no_https, t.retry, t.refused, t.wanted) = (None, None, None, None);
        self.changed = true;
        match self.tabs[i].live() {
            Some(l) if self.tabs[i].shared.ready.get() => {
                l.navigate(&self.tabs[i].url);
                self.tabs[i].going = true;
                // Can only be answered once the page has asked whether to leave, and a moment later it is on its way if it may.
                let id = self.tabs[i].id;
                if let Some(l) = self.tabs[i].live() {
                    tools::ask(&l.view, "Runtime.evaluate", serde_json::json!({ "expression": "new Promise(r=>setTimeout(r,700))", "awaitPromise": true }), move |_| post(Ev::Stayed(id)));
                }
            }
            Some(_) => {} // opens the new address when ready
            None => self.load(i),
        }
        self.show_address();
        self.focus_page();
    }

    /// Sizes the pages the user can see, and hides the others.
    fn place_all(&mut self) {
        let (active, partner, side) = (self.tabs[self.active].id, self.partner(), self.side_open);
        let whole = self.restore_to.is_some();
        let active = self.full.filter(|_| whole).unwrap_or(active);
        let Some((page, other, panel)) = VIEW.with_borrow(|v| v.as_ref().map(|v| (v.page_rect(), v.partner_rect(), v.side_page_rect()))) else { return };
        for t in &mut self.tabs {
            let at = if self.minimized { None } else if t.id == active { Some(page) }
                else if whole { None } else if Some(t.id) == partner { Some(other) } else if Some(t.id) == side { Some(panel) } else { None };
            let Content::Live(l) = &t.content else { continue };
            if let Some(r) = at {
                l.place(r);
                t.asleep = false;
                // From now on, the page may change what it stores.
                if t.shared.ready.get() && self.gathering.is_none() {
                    t.packed = None;
                }
            }
            if std::mem::replace(&mut t.shown, at.is_some()) != at.is_some() {
                if at.is_none() {
                    t.left_at = Instant::now();
                    t.refusals = (0, Instant::now());
                    t.shared.objects.set(false);
                }
                l.show(at.is_some());
            }
        }
        // A sign-in window may need the page that opened it, which can have gone to sleep behind it.
        let openers: Vec<u32> = self.tabs.iter().filter(|t| t.shown).filter_map(|t| t.opener).collect();
        for t in self.tabs.iter_mut().filter(|t| t.asleep && openers.contains(&t.id)) {
            t.asleep = false;
            if let Some(l) = t.live() {
                l.wake();
            }
        }
    }

    fn layout(&mut self) {
        let mut r = RECT::default();
        unsafe {
            let minimized = IsIconic(self.hwnd).as_bool();
            if minimized != std::mem::replace(&mut self.minimized, minimized) {
                let t = &mut self.tabs[self.active];
                t.left_at = Instant::now();
                t.asleep = false;
            }
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        self.shape();
        let now = (self.tabs[self.active].id, r.right, r.bottom, self.state.vertical_tabs);
        if !self.minimized {
            let e = VIEW.with_borrow_mut(|v| {
                let v = v.as_mut().unwrap();
                (v.width, v.height, v.fullscreen) = (r.right, r.bottom, self.restore_to.is_some());
                if std::mem::replace(&mut self.revealed, now) != now {
                    v.reveal_tab();
                }
                self.placed = Some(places(v));
                v.edit_rect()
            });
            unsafe {
                let _ = SetWindowPos(self.edit, None, e.left, e.top, e.right - e.left, e.bottom - e.top, SWP_NOZORDER | SWP_NOACTIVATE);
                let _ = ShowWindow(self.edit, if self.restore_to.is_some() { SW_HIDE } else { SW_SHOWNA });
            }
        }
        self.place_all();
        self.show_question();
    }

    fn set_fullscreen(&mut self, on: bool) {
        if on == self.restore_to.is_some() {
            return;
        }
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE);
            let frame = WS_OVERLAPPEDWINDOW.0 as isize;
            if on {
                let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(self.hwnd, &mut p);
                self.restore_to = Some(p);
                let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut m);
                let r = m.rcMonitor;
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, style & !frame);
                let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_FRAMECHANGED);
            } else if let Some(p) = self.restore_to.take() {
                self.by_key = false;
                let id = self.full.take().unwrap_or(self.tabs[self.active].id);
                if let Some(l) = self.index(id).and_then(|i| self.tabs[i].live()) {
                    l.leave_fullscreen();
                }
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, style | frame);
                let _ = SetWindowPlacement(self.hwnd, &p);
                let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
            }
        }
        self.layout();
    }

    /// Whether nothing is lost if this tab sleeps now.
    fn may_rest(&self, i: usize) -> bool {
        let t = &self.tabs[i];
        let Some(l) = t.live() else { return false };
        !(t.shown || t.popped || t.vacant.is_some() || t.shared.in_call() || t.loading && (t.left_at.elapsed().as_secs() < 120 || t.shared.sent_much()) || t.shared.downloads.get() > 0 || security::awaits_approval(&t.url) && t.left_at.elapsed().as_secs() < 600 || t.shared.uploading() || (l.playing_audio() || t.heard.max(t.claimed).is_some_and(|h| h.elapsed() < BETWEEN_SONGS)) && (!t.muted || self.may_call(t))
            // It waits for the answer of a sign-in window, but not for ever.
            || self.linked(i, Some(Duration::from_secs(600))))
    }

    /// Its site may use the camera or microphone, so it can be a call that the user only doesn't want to hear.
    fn may_call(&self, t: &Tab) -> bool {
        let site = address::origin(&t.url).unwrap_or_default();
        // What a private tab was allowed isn't known here.
        t.private || t.shared.calls.get() || self.state.permissions.iter().any(|p| p.allow && matches!(p.kind, 1 | 2)
            && (site_name(&p.site) == site_name(&site) || address::host(&p.site).is_some_and(|h| t.shared.has_frame_of(&h))))
    }

    /// Whether the page and another open one belong together, as a site and its sign-in window do. `within`: only
    /// if the window was opened that recently, or is on screen.
    fn linked(&self, i: usize, within: Option<Duration>) -> bool {
        let t = &self.tabs[i];
        let recent = |o: &Tab| within.is_none_or(|w| o.shown || o.opened.elapsed() < w);
        self.tabs.iter().any(|o| o.live().is_some() && (o.opener == Some(t.id) && recent(o) || t.opener == Some(o.id) && recent(t)))
    }

    /// The same for freeing its memory. What the user sees again when the window is restored stays.
    fn may_unload(&self, i: usize) -> bool {
        let t = &self.tabs[i];
        self.may_rest(i) && !self.linked(i, None) && !t.shared.sent_much() && !t.shared.typed.get() && !t.shared.posted.get() && !t.shared.objects.get() && !t.private && i != self.active && self.partner() != Some(t.id) && self.side_open != Some(t.id)
    }

    /// Frees a tab's memory, noting where the user was.
    fn put_away(&mut self, i: usize) {
        let t = &mut self.tabs[i];
        let engine_back = t.live().is_some_and(|l| l.can_go().0);
        if let Some((past, future)) = t.resting.take() {
            if engine_back || !future.is_empty() {
                t.future = future.into_iter().rev().collect(); // the user moved on since the last unload
            }
            t.past.extend(past);
        }
        t.return_to = Some(t.scroll).filter(|y| *y > 0);
        t.url = t.lasting_url().into();
        self.empty(i);
        self.refresh();
    }

    /// Background tabs are suspended first (no CPU, little memory), and unloaded later.
    fn rest_idle_tabs(&mut self) {
        let (mut sleep, mut discard) = (self.state.sleep_secs, self.state.discard_secs);
        if self.minimized {
            sleep = sleep.min(10); // the user is doing something else
            // Background tabs give their memory back sooner as well, but not when the window is only away for a moment.
            let sooner = (discard / 5).max(60).min(discard);
            if self.tabs[self.active].left_at.elapsed().as_secs() >= sooner {
                discard = sooner;
            }
        }
        let openers: Vec<u32> = self.tabs.iter().filter(|t| t.shown).filter_map(|t| t.opener).collect();
        for i in 0..self.tabs.len() {
            let t = &mut self.tabs[i];
            t.asleep &= t.live().is_some_and(Live::suspended);
            if !t.muted && t.live().is_some_and(Live::playing_audio) {
                t.heard = Some(Instant::now());
            }
            // Fell asleep just as its sign-in window was shown.
            if t.asleep && openers.contains(&t.id) {
                t.asleep = false;
                t.live().iter().for_each(|l| l.wake());
            }
            // The small video window has a button of its own that closes it.
            if let (true, false, Some(l)) = (self.tabs[i].popped, self.tabs[i].shown, self.tabs[i].live()) {
                let id = self.tabs[i].id;
                tools::still_out(&l.view, move |out| if !out { post(Ev::PoppedOut(id, false)) });
            }
            // The front tab may sleep while the window is minimised, but is never unloaded.
            if !self.may_rest(i) {
                continue;
            }
            let t = &self.tabs[i];
            let idle = t.left_at.elapsed().as_secs();
            if discard > 0 && idle >= discard && t.asleep && self.may_unload(i) {
                let id = t.id;
                match t.live().filter(|_| t.shared.used()) {
                    Some(l) => l.objects(move |o| post(Ev::PutAway(id, o))),
                    None => self.put_away(i),
                }
            } else if let (true, false, Some(l)) = (sleep > 0 && idle >= sleep && Instant::now() >= t.refusals.1, t.asleep, t.live()) {
                l.prepare_sleep(t.id);
            }
        }
    }

    /// The user is changing the text in the address bar, not just looking at it.
    fn composing(&self) -> bool {
        self.editing() && unsafe { SendMessageW(self.edit, EM_GETMODIFY, None, None).0 != 0 }
    }

    fn editing(&self) -> bool {
        unsafe { GetFocus() == self.edit }
    }

    /// Asks about a link for another program, and gives it to that.
    fn hand_over(&mut self, id: u32, url: &str, asked: bool, page: &str) {
        // A window without a page isn't shown. What it asks for comes from the page that opened it.
        let there = |i: usize| i == self.active || self.tabs[i].unseen && self.tabs[i].from == Some(self.tabs[self.active].id);
        let shown = self.index(id).is_some_and(there) && !self.minimized;
        if !shown {
            return; // not over another page
        }
        let shared = match self.index(id) { Some(i) => self.tabs[i].shared.clone(), None => return };
        // After two refusals the page has to wait, longer each time.
        let (times, last) = Some(shared.refusals.get()).filter(|r| r.1.is_some_and(|t| t.elapsed().as_secs() < 600)).unwrap_or_default();
        if times > 1 && last.is_some_and(|t| t.elapsed().as_secs() < 3 << (times - 2).min(7)) {
            return;
        }
        let refused = || shared.refusals.set((times + 1, Some(Instant::now())));
        let site = address::host(page).unwrap_or_else(|| "This page".into());
        let heading = "Open this link in another program?";
        match handoff::way(url) {
            handoff::Way::Program(name, like) => {
                let vpn = if self.state.nord.is_some() { "\n\nThat program doesn't use Drakonyx's VPN connection." } else { "" };
                let private = if self.index(id).is_some_and(|i| self.tabs[i].private) { "\n\nYou are in a private tab, but that program may remember what you open." } else { "" };
                let text = format!("{site} wants to open a link in {name}. Only go ahead if you expected this.{private}{vpn}");
                if !dialog::unhurried(self.hwnd, "Drakonyx", heading, &text, &format!("Open {name}"), "Cancel") {
                    refused();
                } else {
                    shared.refusals.set((0, None));
                    if !handoff::open(self.hwnd, url, like) {
                        alert(&format!("Windows couldn't open this link in {name}."));
                    }
                }
            }
            handoff::Way::Page(map) => {
                let text = "No Second Life viewer on this PC is set up to open teleport links. Installing one again usually fixes that.\n\nMeanwhile, the Second Life map can show you the place.";
                if dialog::unhurried(self.hwnd, "Drakonyx", "No program opens this link", text, "Show it on the map", "Cancel") {
                    post(Ev::OpenTab { url: map, private: self.index(id).is_some_and(|i| self.tabs[i].private), background: false });
                } else {
                    refused();
                }
            }
            _ if !asked => {}
            handoff::Way::Nothing(kind) => { alert(&format!("{site} wants to open a link in another program, but no program on this PC opens \"{kind}\" links.\n\nInstall the program it is for, then try again.")); refused() }
            handoff::Way::Refused => { alert(&format!("Drakonyx didn't open this link from {site}, as websites can use links of this kind to harm your PC.")); refused() }
        }
    }

    /// Puts the text box in the address field, or in the search box of a new tab, and goes there.
    fn type_at(&mut self, top: bool) {
        self.hide_suggestions();
        VIEW.with_borrow_mut(|v| if let Some(v) = v { v.typing_on_top = top; });
        self.layout();
        self.focus_address();
        unsafe { let _ = InvalidateRect(Some(self.hwnd), None, false); }
    }

    fn focus_address(&self) {
        unsafe {
            let _ = SetFocus(Some(self.edit));
            SendMessageW(self.edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
    }

    fn focus_page(&self) {
        if self.focus_question() {
            return;
        }
        let t = &self.tabs[self.active];
        match t.live() {
            // An extension's page gets the keyboard once the user is busy in it.
            Some(_) if t.is_new() && !t.shared.typed.get() => self.focus_address(),
            Some(l) if !self.minimized => unsafe { let _ = l.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC); },
            None if t.url.is_empty() => self.focus_address(),
            None if t.url == address::WELCOME => unsafe { let _ = SetFocus(Some(self.hwnd)); },
            None if address::is_own_page(&t.url) && self.find_for == t.id => unsafe { let _ = SetFocus(Some(self.find)); },
            // Leaves the address box, so the new page can take the focus once it is ready.
            None if self.editing() => unsafe { let _ = SetFocus(Some(self.hwnd)); },
            _ => {}
        }
    }

    fn show_address(&self) {
        unsafe { let _ = SetWindowTextW(self.edit, &HSTRING::from(self.shown_address())); }
    }

    fn apply_font(&self) {
        let font = VIEW.with_borrow(|v| v.as_ref().unwrap().fonts.field);
        for e in [self.edit, self.find] {
            unsafe { SendMessageW(e, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1))) };
        }
    }

    fn toggle_bookmark(&mut self) {
        let t = &self.tabs[self.active];
        if t.is_new() || address::is_own_page(&t.url) {
            return;
        }
        let before = self.state.bookmarks.len();
        self.state.bookmarks.retain(|b| b.url != t.url);
        if self.state.bookmarks.len() == before {
            let title = if t.title.is_empty() { t.url.clone() } else { t.title.clone() };
            self.state.bookmarks.push(Bookmark { title, url: t.url.clone(), folder: vec![] });
            if !t.private {
                self.icons.visited(&t.icon_from.0, &t.icon_from.1, &self.kept_icons());
            }
        }
        self.bookmarks_changed();
    }

    fn clear_data(&mut self) {
        let sure = unsafe {
            MessageBoxW(Some(self.hwnd),
                w!("Delete all cookies, saved site data, cached files and history?\n\nYou will be signed out of websites. This can't be undone. Bookmarks and saved passwords are kept."),
                w!("Clear browsing data"), MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2)
        };
        if sure == IDOK {
            self.history.clear();
            self.history.save(&self.dir);
            self.list_version += 1;
            self.cookies.clear();
            signin::forget_all(&self.dir);
            for t in self.tabs.iter_mut().filter(|t| !t.private) {
                t.packed = None;
                t.stop_giving();
                if let Some(l) = t.live() {
                    l.empty_storage();
                    t.asleep = false;
                }
            }
            let n = self.sweep + 1;
            // Private tabs keep their data apart, so any ordinary page will do.
            match self.tabs.iter().filter(|t| !t.private).find_map(Tab::live) {
                Some(l) => match l.clear_data(move |ok| {
                    post(Ev::Swept(n, true)); // or else the user is told, and tries again
                    if !ok { post(Ev::Tell("Some browsing data could not be deleted. Close other tabs and try again.")) }
                }) {
                    // Until it is done, nothing old is kept, and closing Drakonyx doesn't undo it.
                    Ok(()) => {
                        self.sweep = n;
                        self.state.clear_pending = true;
                        self.sweeping = Some(Instant::now() + Duration::from_secs(15));
                        self.save();
                    }
                    Err(e) => alert(&format!("The data could not be cleared.\n\n{e}")),
                },
                None => {
                    self.state.clear_pending = true;
                    self.save();
                }
            }
        }
    }

    fn open_menu(&mut self) {
        let mut cmds: Vec<Cmd> = vec![];
        let has_page = self.tabs[self.active].live().is_some();
        let sources = other_browsers();
        let mut pictures = Pictures::new(&self.state.bookmarks, &self.icons);
        let mut item = |menu: HMENU, text: &str, cmd: Cmd, checked: bool| unsafe {
            cmds.push(cmd);
            let label: String = text.replace('&', "&&").chars().take(80).collect();
            let needs_page = matches!(cmd, Cmd::Bookmark | Cmd::Print | Cmd::Reader | Cmd::PopOut | Cmd::Screenshot(_) | Cmd::Find | Cmd::SaveAs | Cmd::DevTools | Cmd::Zoom(_) | Cmd::CopyLink | Cmd::ReloadFresh);
            let usable = if needs_page && !has_page { MF_GRAYED } else { MF_STRING };
            let _ = AppendMenuW(menu, usable | if checked { MF_CHECKED } else { MF_STRING }, cmds.len(), &HSTRING::from(label));
            pictures.add(menu, cmds.len(), cmd);
        };
        let picked = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            self.fill_main(menu, &sources, &mut item);
            let (x, y) = VIEW.with_borrow(|v| v.as_ref().unwrap().menu_anchor());
            self.track_menu(menu, POINT { x, y }, TPM_RIGHTALIGN)
        };
        drop(pictures);
        if let Some(&c) = picked.checked_sub(1).and_then(|i| cmds.get(i)) {
            self.command(c);
        }
    }

    fn fill_vpn(&self, menu: HMENU, item: &mut dyn FnMut(HMENU, &str, Cmd, bool)) {
        let note = |text: &str| unsafe { let _ = AppendMenuW(menu, MF_GRAYED, 0, &HSTRING::from(text)); };
        let (Some(n), Some(status)) = (&self.state.nord, self.vpn_status()) else {
            if self.linking {
                return note("Linking…");
            }
            item(menu, "Link your account…", Cmd::LinkNord, false);
            return item(menu, "Get an access token (opens Nord Account)", Cmd::GetToken, false);
        };
        note(&match status {
            Status::On(server) => format!("Connected to {server}"),
            Status::Off => "Off: Drakonyx uses your normal connection".into(),
            Status::Connecting => "Connecting…".into(),
            Status::Failing => "Can't connect. Pages stay blocked until it does, or you turn it off".into(),
        });
        item(menu, "Use NordVPN in Drakonyx", Cmd::Vpn(!n.on), n.on);
        if let Ok(places) = unsafe { CreatePopupMenu() } {
            item(places, "Fastest", Cmd::Country(None), n.country.is_none());
            for (id, name) in &n.countries {
                item(places, name, Cmd::Country(Some(*id)), n.country == Some(*id));
            }
            unsafe { let _ = AppendMenuW(menu, MF_POPUP, places.0 as usize, w!("Country")); }
        }
        item(menu, "Unlink your account…", Cmd::UnlinkNord, false);
    }

    fn vpn_menu(&mut self) {
        let (x, y) = VIEW.with_borrow(|v| v.as_ref().map(View::vpn_anchor).unwrap_or_default());
        self.pop_up(POINT { x, y }, TPM_RIGHTALIGN, |app, menu, item| app.fill_vpn(menu, item));
    }

    /// Shows a menu at a point in the window, then destroys it. Returns the id picked, or 0.
    unsafe fn track_menu(&self, menu: HMENU, mut at: POINT, align: TRACK_POPUP_MENU_FLAGS) -> usize {
        let _ = ClientToScreen(self.hwnd, &mut at);
        let _ = SetForegroundWindow(self.hwnd); // or Windows may dismiss the menu at once
        // Not faded in: see `draw_menus`.
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NOANIMATION | align, at.x, at.y, None, self.hwnd, None);
        MENUS_DRAWN.take();
        let _ = KillTimer(Some(self.hwnd), MENU_TIMER);
        let _ = DestroyMenu(menu);
        for b in MENU_PICTURES.take() {
            let _ = DeleteObject(b.into());
        }
        picked.0 as usize
    }

    /// Shows a menu made by `fill`, and runs what was picked.
    fn pop_up(&mut self, at: POINT, align: TRACK_POPUP_MENU_FLAGS, fill: impl FnOnce(&Self, HMENU, &mut dyn FnMut(HMENU, &str, Cmd, bool))) {
        let mut cmds: Vec<Cmd> = vec![];
        let picked = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let mut pictures = Pictures::new(&self.state.bookmarks, &self.icons);
            fill(self, menu, &mut |menu, text, cmd, checked| {
                cmds.push(cmd);
                let label: String = text.replace('&', "&&").chars().take(80).collect();
                let _ = AppendMenuW(menu, if checked { MF_CHECKED } else { MF_STRING }, cmds.len(), &HSTRING::from(label));
                pictures.add(menu, cmds.len(), cmd);
            });
            self.track_menu(menu, at, align)
        };
        if let Some(&c) = picked.checked_sub(1).and_then(|i| cmds.get(i)) {
            self.command(c);
        }
    }

    /// Updates the bookmarks bar if the bookmarks or the display scale changed.
    fn build_marks(&mut self) {
        let dpi = VIEW.with_borrow(|v| v.as_ref().map_or(96, |v| v.dpi));
        if self.marks_shown.replace((self.list_version, dpi)) == Some((self.list_version, dpi)) {
            return;
        }
        self.marks = if self.state.bookmarks_bar { top_level(&self.state.bookmarks) } else { vec![] };
        let shown = self.marks.iter().map(|m| match m {
            Mark::Page(i) => {
                let b = &self.state.bookmarks[*i];
                (if b.title.is_empty() { history::bare(&b.url).into() } else { b.title.clone() }, false, self.icons.get(&b.url))
            }
            Mark::Folder(name) => (name.clone(), true, None),
        }).collect();
        let resized = VIEW.with_borrow_mut(|v| {
            let v = v.as_mut().unwrap();
            let before = v.chrome_height();
            v.set_marks(shown);
            before != v.chrome_height()
        });
        if resized {
            self.layout();
        }
    }

    /// Opens an entry on the bookmarks bar: a page, or the menu of a folder.
    fn open_mark(&mut self, i: usize, new_tab: bool) {
        match self.marks.get(i).cloned() {
            Some(Mark::Page(index)) => {
                let private = self.tabs[self.active].private;
                self.command(if new_tab { Cmd::OpenBookmarkTab { index, private } } else { Cmd::OpenBookmark(index) });
            }
            Some(Mark::Folder(name)) => {
                let Some(r) = VIEW.with_borrow(|v| v.as_ref().and_then(|v| v.mark_rects().get(i).copied())) else { return };
                self.pop_up(POINT { x: r.left, y: r.bottom }, TPM_LEFTALIGN, |app, menu, item| {
                    let inside = app.state.bookmarks.iter().enumerate().filter(|(_, b)| b.folder.first() == Some(&name));
                    unsafe { fill_with_bookmarks(menu, 1, inside, item) }
                });
            }
            None => {}
        }
    }

    /// The menu of entries that don't fit on the bar.
    fn open_hidden_marks(&mut self) {
        let Some((r, fit)) = VIEW.with_borrow(|v| v.as_ref().map(|v| (v.more_rect(), v.mark_rects().len()))) else { return };
        self.pop_up(POINT { x: r.right, y: r.bottom }, TPM_RIGHTALIGN, |app, menu, item| {
            let hidden = app.marks.get(fit..).unwrap_or_default();
            let inside = app.state.bookmarks.iter().enumerate().filter(|(i, b)| hidden.iter().any(|m| match m {
                Mark::Page(p) => p == i,
                Mark::Folder(name) => b.folder.first() == Some(name),
            }));
            unsafe { fill_with_bookmarks(menu, 0, inside, item) }
        });
    }

    /// The right-click menu of the bookmarks bar.
    fn mark_options(&mut self, h: Hit, at: POINT) {
        let mark = if let Hit::Mark(i) = h { self.marks.get(i).cloned() } else { None };
        self.pop_up(at, TPM_LEFTALIGN, |app, menu, item| {
            match mark {
                Some(Mark::Page(index)) => app.fill_bookmark(menu, index, item),
                Some(Mark::Folder(name)) => if let Some(i) = app.state.bookmarks.iter().position(|b| b.folder.first() == Some(&name)) {
                    fill_folder(menu, i, 1, item);
                },
                None => {}
            }
            item(menu, "Show all bookmarks\tCtrl+Shift+O", Cmd::Bookmarks, false);
            item(menu, "Show bookmarks bar\tCtrl+Shift+B", Cmd::BookmarksBar, app.state.bookmarks_bar);
        });
    }

    /// The right-click menu of a row on an own page.
    fn row_options(&mut self, i: usize, at: POINT) {
        match self.list_items.get(i) {
            Some(&Item::Bookmark(index)) => self.pop_up(at, TPM_LEFTALIGN, |app, menu, item| {
                app.fill_bookmark(menu, index, item);
                if let Some(depth) = app.state.bookmarks.get(index).map(|b| b.folder.len()).filter(|d| *d > 0) {
                    fill_folder(menu, index, depth, item);
                }
            }),
            Some(&Item::Permission(p)) => {
                let allow = self.state.permissions.get(p).is_some_and(|p| p.allow);
                self.pop_up(at, TPM_LEFTALIGN, |_, menu, item| {
                    item(menu, "Allow", Cmd::SetPermission(p, 1), allow);
                    item(menu, "Refuse", Cmd::SetPermission(p, 2), !allow);
                    item(menu, "Ask again next time", Cmd::SetPermission(p, 0), false);
                });
            }
            Some(&Item::Login(n)) => self.login_options(n, at),
            Some(&Item::Do(Cmd::SwitchAddon(_))) => self.addon_options(Hit::RowMenu(i), at),
            _ => {}
        }
    }

    fn fill_bookmark(&self, menu: HMENU, index: usize, item: &mut dyn FnMut(HMENU, &str, Cmd, bool)) {
        item(menu, "Open in new tab", Cmd::OpenBookmarkTab { index, private: false }, false);
        item(menu, "Open in new private tab", Cmd::OpenBookmarkTab { index, private: true }, false);
        item(menu, "Rename…", Cmd::RenameBookmark(index), false);
        let Some(b) = self.state.bookmarks.get(index) else { return };
        unsafe {
            if let Ok(to) = CreatePopupMenu() {
                item(to, "The bookmarks bar", Cmd::MoveBookmark { index, to: None }, b.folder.is_empty());
                for (i, depth) in bookmarks::folders(&self.state.bookmarks) {
                    let path = &self.state.bookmarks[i].folder[..depth];
                    item(to, &path.join(" › "), Cmd::MoveBookmark { index, to: Some((i, depth)) }, path == b.folder);
                }
                let _ = AppendMenuW(to, MF_SEPARATOR, 0, PCWSTR::null());
                item(to, "New folder…", Cmd::MoveToNewFolder(index), false);
                let _ = AppendMenuW(menu, MF_POPUP, to.0 as usize, w!("Move to"));
            }
            item(menu, "Remove bookmark", Cmd::RemoveBookmark(index), false);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        }
    }

    fn save(&mut self) {
        unsafe {
            let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            if self.restore_to.is_none() && GetWindowPlacement(self.hwnd, &mut p).is_ok() {
                let r = p.rcNormalPosition;
                self.state.window = Some([r.left, r.top, r.right - r.left, r.bottom - r.top]);
                self.state.maximized = p.showCmd == SW_SHOWMAXIMIZED.0 as u32;
            }
        }
        self.state.active = self.tabs[..self.active].iter().filter(|t| t.lasts()).count();
        self.state.tabs = self.tabs.iter().filter(|t| t.lasts()).map(|t| {
            // A new tab comes back as one, whatever page those have by then.
            let (title, url) = if t.is_new() { Default::default() } else { (t.title.clone(), t.lasting_url().into()) };
            Page { title, url, group: t.group, workspace: t.workspace, pinned: t.pinned }
        }).collect();
        self.changed |= !store::save(&self.dir, &self.state); // tried again if it failed
        self.changed |= !self.vault.save(&self.dir);
        self.icons.save(&self.dir, &self.kept_icons());
    }

    /// Opens one of Drakonyx's own pages: in this tab if it is blank, or the tab that already shows it.
    fn open_own_page(&mut self, page: &str) {
        if let Some(i) = self.tabs.iter().position(|t| t.url == page && t.workspace == self.state.workspace) {
            return self.activate(i);
        }
        if self.tabs[self.active].is_new() && !self.tabs[self.active].private {
            self.go(page.into());
        } else {
            let at = self.add_tab(page.into(), String::new(), false);
            self.activate(at);
        }
        self.build_list();
        self.focus_page();
    }

    /// Opens the page with what was just imported. On the welcome page there is more to choose first.
    fn show_imported(&mut self, page: &str) {
        if self.tabs[self.active].url != address::WELCOME {
            self.open_own_page(page);
        }
    }

    /// Fills in the history or bookmarks page if it is showing and out of date.
    fn build_list(&mut self) {
        let t = &self.tabs[self.active];
        let own = address::is_own_page(&t.url) && self.restore_to.is_none();
        unsafe {
            if !own {
                if self.find_for != 0 {
                    self.find_for = 0;
                    self.list_shown = None;
                    self.list_items.clear();
                    let _ = ShowWindow(self.find, SW_HIDE);
                    VIEW.with_borrow_mut(|v| if let Some(v) = v { v.panel = None; });
                }
                return;
            }
            if self.find_for != t.id || self.find_page != t.url {
                self.find_for = t.id;
                self.find_page.clone_from(&t.url);
                VIEW.with_borrow_mut(|v| if let Some(p) = v.as_mut().and_then(|v| v.panel.as_mut()) { p.scroll = 0; });
                VIEW.with_borrow_mut(|v| if let Some(v) = v { v.chosen = None; });
                self.list_shown = None;
                let _ = SetWindowTextW(self.find, w!(""));
            }
            let r = VIEW.with_borrow(|v| v.as_ref().map(View::find_rect).unwrap_or_default());
            let _ = SetWindowPos(self.find, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE | if t.url == address::WELCOME { SWP_HIDEWINDOW } else { SWP_SHOWWINDOW });
        }
        // Open tabs change all the time, so that list is always made afresh.
        if self.list_shown.replace((t.id, self.list_version)) == Some((t.id, self.list_version)) && ![address::TABS, address::SETTINGS, address::WELCOME].contains(&t.url.as_str()) {
            return;
        }
        let query = text_of(self.find).to_lowercase();
        let mut rows: Vec<Row> = vec![];
        self.list_items.clear();
        let mut heading = String::new();
        let mut add = |group: String, row: Row, stands_for: Item, items: &mut Vec<Item>| {
            if group != heading {
                heading.clone_from(&group);
                if !group.is_empty() {
                    rows.push(Row { title: group, heading: true, ..Default::default() });
                    items.push(Item::None);
                }
            }
            rows.push(row);
            items.push(stands_for);
        };
        let name = |title: &str, url: &str| if title.is_empty() { history::bare(url).to_string() } else { title.to_string() };
        let (history, permissions) = (t.url == address::HISTORY, t.url == address::PERMISSIONS);
        let page = t.url.clone();
        if page == address::SETTINGS {
            for (heading, row, item) in self.settings_rows(&query) {
                add(heading, row, item, &mut self.list_items);
            }
        } else if page == address::WELCOME {
            for (row, item) in self.welcome_rows() {
                add(String::new(), row, item, &mut self.list_items);
            }
        } else if page == address::TABS || page == address::PASSWORDS {
            for (heading, row, item) in self.own_rows(&page, &query) {
                add(heading, row, item, &mut self.list_items);
            }
        } else if history {
            let (now, zone) = (history::now(), time_zone());
            for p in self.history.pages.iter().rev().filter(|p| history::matches(&query, &p.url, &p.title)) {
                let (day, time) = history::day_and_time(p.last, now, zone);
                let row = Row { glyph: ui::GLOBE, title: name(&p.title, &p.url), detail: history::bare(&p.url).into(), note: time, ..Default::default() };
                add(day, row, Item::Url(p.url.clone()), &mut self.list_items);
            }
        } else if permissions {
            for (i, p) in self.state.permissions.iter().enumerate() {
                let (_, name, glyph) = PERMISSIONS.iter().find(|k| k.0 == p.kind).copied().unwrap_or((0, "Something else", ui::GLOBE));
                if history::matches(&query, &p.site, name) {
                    let row = Row { glyph, title: name.into(), detail: if p.allow { "Allowed" } else { "Refused" }.into(), ..Default::default() };
                    add(site_name(&p.site).into(), row, Item::Permission(i), &mut self.list_items);
                }
            }
        } else {
            let mut marks: Vec<(usize, &Bookmark)> = self.state.bookmarks.iter().enumerate().filter(|(_, b)| history::matches(&query, &b.url, &b.title)).collect();
            marks.sort_by(|a, b| a.1.folder.cmp(&b.1.folder)); // stable, so the order within a folder is kept
            for (i, b) in marks {
                let row = Row { glyph: ui::STAR, icon: self.icons.get(&b.url), title: name(&b.title, &b.url), detail: history::bare(&b.url).into(), ..Default::default() };
                add(b.folder.join(" › "), row, Item::Bookmark(i), &mut self.list_items);
            }
        }
        VIEW.with_borrow_mut(|v| if let Some(v) = v {
            let scroll = v.panel.as_ref().map_or(0, |p| p.scroll);
            v.panel = Some(Panel {
                title: if page == address::SETTINGS { "Settings" } else if page == address::WELCOME { ui::WELCOME } else if page == address::TABS { "Tabs" } else if page == address::PASSWORDS { "Passwords" } else if history { "History" } else if permissions { "Site permissions" } else { "Bookmarks" },
                empty: if !query.is_empty() { "Nothing matches your search" } else if page == address::TABS { "No other tabs are open" }
                    else if page == address::PASSWORDS { "No passwords yet. Drakonyx offers to save them when you sign in, or import them in the menu" } else if history { "Pages you visit will be listed here. You can also import from another browser in the menu" }
                    else if permissions { "No site has been allowed or refused anything yet" }
                    else { "Press Ctrl+D on a page to bookmark it, or import from another browser in the menu" },
                rows,
                scroll,
                tall: page == address::SETTINGS || page == address::WELCOME,
                sections: if page == address::SETTINGS { settings::SECTIONS.to_vec() } else { vec![] },
            });
            v.scroll_panel(0); // keeps the position valid if the list got shorter
        });
    }

    fn item_url(&self, item: &Item) -> Option<String> {
        match item {
            Item::Url(u) => Some(u.clone()),
            Item::Bookmark(i) => self.state.bookmarks.get(*i).map(|b| b.url.clone()),
            Item::Tab(id) => self.index(*id).map(|i| self.tabs[i].url.clone()),
            Item::Closed(i) => self.closed.get(*i).map(|p| p.url.clone()),
            _ => None,
        }
    }

    fn open_row(&mut self, i: usize, background: bool) {
        if let Some(&Item::Permission(p)) = self.list_items.get(i) {
            // A click changes the answer.
            let allow = self.state.permissions.get(p).is_some_and(|p| p.allow);
            return self.set_permission(p, if allow { 2 } else { 1 });
        }
        match self.list_items.get(i) {
            Some(&Item::Tab(id)) => return self.leave_list_for(|app| app.command(Cmd::Activate(id))),
            Some(&Item::Do(Cmd::NewTab)) => return self.leave_list_for(|app| app.command(Cmd::NewTab)),
            Some(&Item::Do(c)) => return self.command(c),
            Some(&Item::Choose(c)) => return self.choose(c, None),
            Some(&Item::Closed(n)) => return self.leave_list_for(|app| app.reopen(n)),
            Some(&Item::Login(n)) => {
                let mut at = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut at);
                    let _ = ScreenToClient(self.hwnd, &mut at);
                }
                return self.login_options(n, at);
            }
            _ => {}
        }
        let Some(url) = self.list_items.get(i).and_then(|u| self.item_url(u)) else { return };
        if background {
            let at = self.add_tab(url, String::new(), false);
            self.load(at);
        } else {
            self.go(url);
        }
    }

    fn remove_row(&mut self, i: usize) {
        match self.list_items.get(i) {
            Some(Item::Url(url)) => {
                self.history.remove(url);
                self.list_version += 1;
            }
            Some(&Item::Bookmark(b)) => self.command(Cmd::RemoveBookmark(b)),
            Some(&Item::Permission(p)) => self.set_permission(p, 0),
            Some(&Item::Tab(id)) => self.command(Cmd::Close(id)),
            Some(&Item::Closed(n)) => if n < self.closed.len() { self.closed.remove(n); },
            Some(&Item::Login(n)) => self.command(Cmd::RemovePassword(n)),
            _ => {}
        }
    }

    fn show_suggestions(&mut self) {
        let text = self.typed.trim();
        if text.is_empty() {
            self.hide_suggestions();
            return;
        }
        let url = self.extension_address(text).unwrap_or_else(|| address::to_url(text, &self.state.search));
        let search = url.starts_with(&self.state.search);
        let engine = address::ENGINES.iter().find(|e| e.1 == self.state.search).map_or("the web", |e| e.0);
        let mut rows = vec![Row {
            glyph: if search { ui::SEARCH } else { ui::GLOBE },
            title: text.into(),
            detail: if search { format!("Search with {engine}") } else { "Open this address".into() },
            ..Default::default()
        }];
        self.suggested = vec![url];
        for s in history::suggest(text, &self.history, &self.state.bookmarks, history::now(), 7) {
            let address = history::bare(&s.url).trim_end_matches('/').to_string();
            let titled = !s.title.is_empty();
            rows.push(Row {
                glyph: if s.bookmark { ui::STAR } else { ui::CLOCK },
                icon: self.icons.get(&s.url).filter(|_| s.bookmark),
                title: if titled { s.title } else { address.clone() },
                detail: if titled { address } else { String::new() },
                ..Default::default()
            });
            self.suggested.push(s.url);
        }
        let r = VIEW.with_borrow(|v| v.as_ref().map(|v| v.drop_down_rect(rows.len())).unwrap_or_default());
        DROP.set(DropDown { rows, selected: Some(0) });
        unsafe {
            let mut p = POINT { x: r.left, y: r.top };
            let _ = ClientToScreen(self.hwnd, &mut p);
            let _ = SetWindowPos(self.drop_down, Some(HWND_TOP), p.x, p.y, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = InvalidateRect(Some(self.drop_down), None, false);
        }
    }

    /// Returns whether the list was open.
    fn hide_suggestions(&mut self) -> bool {
        self.suggested.clear();
        unsafe { ShowWindow(self.drop_down, SW_HIDE).as_bool() }
    }

    fn pick(&mut self, by: i32) {
        let n = self.suggested.len() as i32;
        if n == 0 {
            return;
        }
        let i = DROP.with_borrow(|d| (d.selected.unwrap_or(0) as i32 + by).rem_euclid(n)) as usize;
        DROP.with_borrow_mut(|d| d.selected = Some(i));
        let text = if i == 0 { &self.typed } else { &self.suggested[i] };
        unsafe {
            let _ = SetWindowTextW(self.edit, &HSTRING::from(text.as_str()));
            SendMessageW(self.edit, EM_SETMODIFY, Some(WPARAM(1)), None); // the user's choice, not the page's address
            SendMessageW(self.edit, EM_SETSEL, Some(WPARAM(i32::MAX as usize)), Some(LPARAM(-1)));
            let _ = InvalidateRect(Some(self.drop_down), None, false);
        }
    }

    fn import_bookmarks(&mut self, i: usize) {
        let Some(source) = other_browsers().into_iter().nth(i) else { return };
        match bookmarks::import(&source, &mut self.state.bookmarks) {
            Ok(o) => {
                // Without them the bookmarks still work, and icons arrive as pages are visited.
                let _ = self.icons.import(&source.icons(), &self.dir, &self.state.bookmarks);
                self.changed = true;
                self.list_version += 1;
                self.show_imported(address::BOOKMARKS);
                self.refresh();
                let mut text = format!("Imported {} from {}.", count(o.added, "bookmark"), source.name);
                if o.repeated > 0 {
                    text += &format!("\n{} already here.", if o.repeated == 1 { "1 was".into() } else { format!("{} were", o.repeated) });
                }
                if o.unsupported > 0 {
                    text += &format!("\n{} skipped: the other browser's own pages and scripts don't work in Drakonyx.", o.unsupported);
                }
                alert(&text);
            }
            Err(e) => alert(&format!("The bookmarks could not be imported.\n\n{e}")),
        }
    }

    fn import_history(&mut self, i: usize) {
        let Some(source) = other_browsers().into_iter().nth(i) else { return };
        let now = history::now();
        match chromium::history(&source.history(), &self.dir, now - history::MAX_AGE, history::MAX_PAGES) {
            Ok(visits) => {
                let (added, known) = self.history.import(visits, now);
                self.history.save(&self.dir);
                self.list_version += 1;
                self.show_imported(address::HISTORY);
                self.refresh();
                let mut text = format!("Imported {} from {}.", count(added, "page"), source.name);
                if known > 0 {
                    text += &format!("\n{} already here.", if known == 1 { "1 was".into() } else { format!("{known} were") });
                }
                alert(&(text + "\n\nDrakonyx keeps the last 90 days, up to 5,000 pages."));
            }
            Err(e) => alert(&format!("The history could not be imported.\n\n{e}")),
        }
    }

    /// Copies what the toolbar shows into the view and repaints it.
    fn refresh(&mut self) {
        self.tell_front();
        self.build_marks();
        self.build_list();
        self.shape();
        let placed = self.placed;
        let t = &self.tabs[self.active];
        let light = self.vpn_status().map(|s| match s {
            Status::On(_) => VpnLight::On,
            Status::Off => VpnLight::Off,
            Status::Connecting => VpnLight::Connecting,
            Status::Failing => VpnLight::Failing,
        });
        let resized = VIEW.with_borrow_mut(|v| {
            let Some(v) = v else { return false };
            v.vpn = light;
            v.insecure = security::insecure(&t.url) && matches!(t.content, Content::Live(_));
            (v.back, v.forward) = t.can_go();
            v.starred = !t.url.is_empty() && self.state.bookmarks.iter().any(|b| b.url == t.url);
            v.shield_on = self.shields.enabled_for(&t.url);
            v.shield_ready = self.shields.ready();
            v.blocked = t.shared.blocked.get();
            v.pop_ups = t.shared.popups.borrow().len() as u32;
            v.engine = address::ENGINES.iter().find(|e| e.1 == self.state.search).map_or("the web", |e| e.0).into();
            v.blank = match t.content {
                Content::Live(_) => None,
                _ if t.crashed => Some((page::STOPPED.into(), "Press the button or F5 to load it again".into())),
                Content::Creating => Some((String::new(), String::new())),
                Content::Empty if t.private => Some(("Private tab".into(), "Cookies and site data are forgotten when you close your private tabs".into())),
                Content::Empty => Some(("Drakonyx".into(), "Type a search or an address above".into())),
            };
            v.again = t.crashed && !matches!(t.content, Content::Live(_));
            v.logo = (matches!(t.content, Content::Empty) && (t.url.is_empty() || t.url == address::WELCOME) && !t.crashed).then_some((t.id, t.private));
            placed != Some(places(v))
        });
        let logo = VIEW.with_borrow(|v| v.as_ref().and_then(|v| Some((v.logo_rect()?, v.logo?.1, v.logo?.0))));
        dust::show(self.hwnd, logo, t.url == address::WELCOME);
        unsafe {
            let name = format!("{} - Drakonyx", extras::title(t));
            if self.window_title != name {
                let _ = SetWindowTextW(self.hwnd, &HSTRING::from(name.as_str()));
                self.window_title = name;
            }
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        if resized {
            self.layout();
        }
    }
}

/// Pages that are only for the moment: not kept for next time, nor to be reopened after closing.
fn passing(url: &str) -> bool {
    url == address::TABS || url == address::WELCOME
}

/// Everything that `App::layout` puts somewhere.
fn places(v: &View) -> [RECT; 4] {
    [v.edit_rect(), v.page_rect(), v.partner_rect(), v.side_page_rect()]
}

/// The site icons in a menu, which have to outlive it.
struct Pictures<'a> { bookmarks: &'a [Bookmark], icons: &'a Icons, size: i32, made: Vec<HBITMAP> }

impl<'a> Pictures<'a> {
    /// Windows limits how many a program can have.
    const MOST: usize = 1000;

    fn new(bookmarks: &'a [Bookmark], icons: &'a Icons) -> Self {
        let dpi = VIEW.with_borrow(|v| v.as_ref().map_or(96, |v| v.dpi));
        Pictures { bookmarks, icons, size: 16 * dpi as i32 / 96, made: vec![] }
    }
    fn add(&mut self, menu: HMENU, id: usize, cmd: Cmd) {
        let Cmd::OpenBookmark(i) = cmd else { return };
        let icon = self.bookmarks.get(i).filter(|_| self.made.len() < Self::MOST).and_then(|b| self.icons.get(&b.url));
        if let Some(bitmap) = icon.and_then(|i| i.menu_bitmap(self.size)) {
            let info = MENUITEMINFOW { cbSize: size_of::<MENUITEMINFOW>() as u32, fMask: MIIM_BITMAP, hbmpItem: bitmap, ..Default::default() };
            unsafe { let _ = SetMenuItemInfoW(menu, id as u32, false, &info); }
            self.made.push(bitmap);
        }
    }
}
impl Drop for Pictures<'_> {
    fn drop(&mut self) {
        for b in &self.made {
            unsafe { let _ = DeleteObject((*b).into()); }
        }
    }
}

fn fill_folder(menu: HMENU, i: usize, depth: usize, item: &mut dyn FnMut(HMENU, &str, Cmd, bool)) {
    item(menu, "Rename folder…", Cmd::RenameFolder(i, depth), false);
    item(menu, "Remove folder…", Cmd::RemoveFolder(i, depth), false);
    unsafe { let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()); }
}

/// "https://example.com:443" as people know it.
fn site_name(origin: &str) -> &str {
    let name = origin.trim_end_matches('/');
    name.strip_prefix("https://").map_or(name, |n| n.strip_suffix(":443").unwrap_or(n))
}

/// The bookmarks of each entry on the bar, after entry `from` is moved in front of entry `to`.
fn reordered(marks: &[Mark], bookmarks: &[Bookmark], from: usize, to: usize) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = marks.iter().map(|m| match m {
        Mark::Page(i) => vec![*i],
        Mark::Folder(name) => (0..bookmarks.len()).filter(|&i| bookmarks[i].folder.first() == Some(name)).collect(),
    }).collect();
    if from < groups.len() {
        let moved = groups.remove(from);
        groups.insert(if to > from { to - 1 } else { to }.min(groups.len()), moved);
    }
    groups
}

/// An entry on the bookmarks bar: the number of a bookmark, or a top-level folder.
#[derive(Clone, PartialEq, Debug)]
enum Mark { Page(usize), Folder(String) }

/// The bookmarks outside folders, and the outermost folders, in the order they first appear.
fn top_level(bookmarks: &[Bookmark]) -> Vec<Mark> {
    let mut seen = HashSet::new();
    bookmarks.iter().enumerate().filter_map(|(i, b)| match b.folder.first() {
        None => Some(Mark::Page(i)),
        Some(name) => seen.insert(name).then(|| Mark::Folder(name.clone())),
    }).collect()
}

/// Adds bookmarks to a menu, with a submenu for each folder. Skips the outermost `depth` folders.
unsafe fn fill_with_bookmarks<'a>(menu: HMENU, depth: usize, marks: impl Iterator<Item = (usize, &'a Bookmark)>,
    item: &mut dyn FnMut(HMENU, &str, Cmd, bool)) {
    let mut folders: HashMap<&[String], HMENU> = HashMap::new();
    for (i, b) in marks {
        let mut parent = menu;
        for end in depth + 1..=b.folder.len() {
            let path = &b.folder[depth..end];
            if !folders.contains_key(path) {
                let Ok(m) = CreatePopupMenu() else { continue };
                let name = b.folder[end - 1].replace('&', "&&").replace('\t', " ");
                let _ = AppendMenuW(parent, MF_POPUP, m.0 as usize, &HSTRING::from(name));
                folders.insert(path, m);
            }
            parent = folders[path];
        }
        item(parent, &b.title.replace('\t', " "), Cmd::OpenBookmark(i), false);
    }
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn other_browsers() -> Vec<bookmarks::Source> {
    let folder = |name| std::env::var_os(name).unwrap_or_default();
    bookmarks::profiles(folder("LOCALAPPDATA").as_ref(), folder("APPDATA").as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shows a menu, so it is only run where nobody sees it: `cargo test -- --ignored menus_are_drawn`, on a desktop of its own.
    #[test]
    #[ignore]
    fn menus_and_submenus_are_drawn_when_they_open() {
        use std::cell::Cell;
        // Each menu's window, how often it was drawn, and how often of those it was still being faded in.
        thread_local!(static DRAWN: RefCell<Vec<(isize, u32, u32)>> = const { RefCell::new(vec![]) }; static STEP: Cell<u32> = const { Cell::new(0) });
        // Sees what is sent, not what is fetched from the queue: only a drawing that doesn't wait for its turn.
        unsafe extern "system" fn sent(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            let m = &*(lp.0 as *const CWPSTRUCT);
            let mut name = [0u16; 16];
            let n = GetClassNameW(m.hwnd, &mut name) as usize;
            if code >= 0 && String::from_utf16_lossy(&name[..n]) == "#32768" && matches!(m.message, WM_CREATE | WM_PAINT) {
                let faded = GetWindowLongPtrW(m.hwnd, GWL_EXSTYLE) & WS_EX_LAYERED.0 as isize != 0;
                DRAWN.with_borrow_mut(|d| match (m.message, d.iter().rposition(|d| d.0 == m.hwnd.0 as isize)) {
                    (WM_PAINT, Some(i)) => { d[i].1 += 1; d[i].2 += faded as u32; }
                    (WM_PAINT, None) => d.push((m.hwnd.0 as isize, 1, faded as u32)),
                    _ => d.push((m.hwnd.0 as isize, 0, 0)),
                });
            }
            CallNextHookEx(None, code, wp, lp)
        }
        unsafe extern "system" fn step(h: HWND, _: u32, id: usize, _: u32) {
            STEP.set(STEP.get() + 1);
            // Points at the third item and opens its submenu, as the mouse does.
            if matches!(STEP.get(), 4 | 22) {
                let menu = HWND(DRAWN.with_borrow(|d| d[0].0) as _);
                SendMessageW(menu, 0x1e5, Some(WPARAM(2)), None);
                SendMessageW(menu, 0x1e3, None, None);
            }
            // Points at another item and closes it again.
            if STEP.get() == 20 {
                let menu = HWND(DRAWN.with_borrow(|d| d[0].0) as _);
                SendMessageW(menu, 0x1e4, None, None);
                SendMessageW(menu, 0x1e5, Some(WPARAM(0)), None);
            }
            if STEP.get() == 40 { let _ = KillTimer(Some(h), id); let _ = EndMenu(); }
        }
        unsafe {
            let class = WNDCLASSW { lpfnWndProc: Some(window_proc), lpszClassName: w!("MenuTest"), ..Default::default() };
            RegisterClassW(&class);
            let h = CreateWindowExW(Default::default(), w!("MenuTest"), PCWSTR::null(), WS_POPUP | WS_VISIBLE, 0, 0, 300, 300, None, None, None, None).unwrap();
            let hook = SetWindowsHookExW(WH_CALLWNDPROC, Some(sent), None, Threading::GetCurrentThreadId()).unwrap();
            for round in 1..=2 {
                DRAWN.take();
                STEP.set(0);
                let (menu, sub) = (CreatePopupMenu().unwrap(), CreatePopupMenu().unwrap());
                for i in 1..=4 { let _ = AppendMenuW(sub, MF_STRING, 100 + i, w!("Sub item")); }
                for i in 1..=6 {
                    let _ = if i == 3 { AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("More")) } else { AppendMenuW(menu, MF_STRING, i, w!("Item")) };
                }
                SetTimer(Some(h), 77, 40, Some(step));
                let _ = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NOANIMATION, 10, 10, None, h, None);
                MENUS_DRAWN.take();
                let _ = (KillTimer(Some(h), MENU_TIMER), DestroyMenu(menu));
                let drawn = DRAWN.take();
                println!("round {round}: {drawn:?}");
                assert_eq!(drawn.len(), 3, "the menu, and its submenu twice");
                assert!(drawn.iter().all(|d| d.1 as usize >= MENU_DRAWINGS.len() && d.1 <= 12 && d.2 == 0), "{drawn:?}");
            }
            let _ = (UnhookWindowsHookEx(hook), DestroyWindow(h));
        }
    }

    #[test]
    fn bar_shows_top_level_in_order() {
        let mark = |folder: &[&str]| Bookmark { title: "t".into(), url: "u".into(), folder: folder.iter().map(|f| f.to_string()).collect() };
        let marks = [mark(&["Work"]), mark(&[]), mark(&["Work", "Deep"]), mark(&["Play"]), mark(&[])];
        assert_eq!(top_level(&marks), [Mark::Folder("Work".into()), Mark::Page(1), Mark::Folder("Play".into()), Mark::Page(4)]);
    }

    #[test]
    fn dragging_reorders() {
        let mark = |url: &str, folder: &[&str]| Bookmark { title: "t".into(), url: url.into(), folder: folder.iter().map(|f| f.to_string()).collect() };
        let start = vec![mark("a", &[]), mark("w", &["Work"]), mark("b", &[]), mark("x", &["Work", "Deep"]), mark("c", &[])];
        let after = |from, to| {
            let mut all = start.clone();
            let groups = reordered(&top_level(&all), &all, from, to);
            bookmarks::regroup(&mut all, &groups);
            all.iter().map(|b| b.url.clone()).collect::<String>()
        };
        assert_eq!(after(0, 0), "awxbc"); // stays, with the folder kept together
        assert_eq!(after(0, 4), "wxbca");
        assert_eq!(after(3, 0), "cawxb");
        assert_eq!(after(1, 3), "abwxc");
        assert_eq!(after(2, 1), "abwxc");
        assert_eq!(site_name("https://a.com:443"), "a.com");
        assert_eq!(site_name("http://a.com:80"), "http://a.com:80");
    }

    #[test]
    fn timers_have_their_own_numbers() {
        let mut all = [1, dust::TIMER, PARTING, GATHER, forgetting::TIMER, plugins::TIMER, downloads::TIMER, CARRY_TIMER, SETTLE, MENU_TIMER];
        all.sort();
        assert!(all.windows(2).all(|t| t[0] != t[1]), "{all:?}");
    }

    #[test]
    fn shortcuts() {
        let key = |k: char, c, s, a| Cmd::from_chord(k as u32, c, s, a);
        assert_eq!(key('T', true, false, false), Some(Cmd::NewTab));
        assert_eq!(key('T', true, true, false), Some(Cmd::Reopen));
        assert_eq!(key('3', true, false, false), Some(Cmd::Go(2)));
        assert_eq!(key('B', true, true, false), Some(Cmd::BookmarksBar));
        assert_eq!(key('X', true, true, false), Some(Cmd::Addons));
        assert_eq!(key('T', false, false, false), None);
        assert_eq!((key('R', true, false, false), key('R', true, true, false)), (Some(Cmd::Reload), Some(Cmd::ReloadFresh)));
        let f5 = |ctrl| Cmd::from_chord(VK_F5.0 as u32, ctrl, false, false);
        assert_eq!((f5(false), f5(true)), (Some(Cmd::Reload), Some(Cmd::ReloadFresh)));
        let page = |key: VIRTUAL_KEY, shift, alt| Cmd::from_chord(key.0 as u32, true, shift, alt);
        assert_eq!((page(VK_PRIOR, true, false), page(VK_NEXT, true, false)), (Some(Cmd::MoveTab(false)), Some(Cmd::MoveTab(true))));
        assert_eq!((page(VK_NEXT, false, false), page(VK_NEXT, true, true)), (None, None));
        // AltGr arrives as Ctrl+Alt and types characters on many keyboards.
        assert_eq!(key('L', true, false, true), None);
    }
}
