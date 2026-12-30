//! The natively drawn tab strip and toolbar. No web engine is involved, so it costs almost no memory.

use std::{ffi::c_void, ptr, rc::Rc, sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed}};
use windows::core::{w, PCWSTR};
use windows::Win32::{
    Foundation::*,
    Graphics::{Gdi::*, GdiPlus::*},
    UI::Shell::SHCreateMemStream,
};

pub const STRIP: i32 = 40;
pub const BAR: i32 = 46;
const MARKS: i32 = 34;

/// Sizes of the parts at the left: the sidebar with apps, the column of tabs, and the panel of an app.
const SIDE: i32 = 48;
const COLUMN: i32 = 220;
const PANEL: i32 = 420;
const HEADER: i32 = 36;
const GAP: i32 = 4;
/// A new tab's tiles.
const TILE: (i32, i32) = (112, 92);
const TILE_GAP: i32 = 8;
/// A new tab's search box: its height, and its smallest and greatest width.
const SEARCH_BOX: (i32, i32, i32) = (46, 200, 600);
/// A pinned tab in the strip, with the gap after it.
const PINNED: i32 = 42;
const POP_UPS: i32 = 44;
/// A button of an extension with the gap after it, and what the address field keeps when there are many of them.
const ADDON: i32 = 36;
const FIELD: i32 = 240;
/// The button that adds an extension, with the gap after it: with its text, and in a short address field without.
const OFFER: (i32, i32) = (124, 34);

pub struct Theme { pub name: &'static str, bg: u32, surface: u32, field: u32, hover: u32, text: u32, dim: u32, faint: u32, accent: u32 }

pub const THEMES: &[Theme] = &[
    Theme { name: "Drakonyx", bg: 0x17181c, surface: 0x26282e, field: 0x17181c, hover: 0x363941, text: 0xe8e9ec, dim: 0x9a9ea8, faint: 0x5d616b, accent: 0x2fe39b },
    Theme { name: "Crimson", bg: 0x170f12, surface: 0x291b20, field: 0x130b0e, hover: 0x3e2930, text: 0xf2e7ea, dim: 0xb09aa0, faint: 0x74595f, accent: 0xff3b5c },
    Theme { name: "Ultraviolet", bg: 0x13101f, surface: 0x221d35, field: 0x0f0c19, hover: 0x342d4f, text: 0xebe8f6, dim: 0xa29bbc, faint: 0x675f85, accent: 0xa872ff },
    Theme { name: "Ice", bg: 0x10161c, surface: 0x1c2731, field: 0x0c1116, hover: 0x2b3a47, text: 0xe6eff5, dim: 0x94a7b5, faint: 0x586c7c, accent: 0x6ad4ff },
    Theme { name: "Acid", bg: 0x0f130e, surface: 0x1d251a, field: 0x0b0f0a, hover: 0x2d3928, text: 0xe9f1e5, dim: 0x9aa993, faint: 0x5d6c57, accent: 0x9dff3c },
    Theme { name: "Rose", bg: 0x1a1317, surface: 0x2c2028, field: 0x150f13, hover: 0x41303b, text: 0xf4e9ef, dim: 0xb49faa, faint: 0x765f6b, accent: 0xff7eb6 },
    Theme { name: "Ocean", bg: 0x0c1520, surface: 0x172536, field: 0x08101a, hover: 0x243852, text: 0xe4edf7, dim: 0x91a5bd, faint: 0x546a84, accent: 0x2fd6c3 },
    Theme { name: "Gold", bg: 0x15130e, surface: 0x262219, field: 0x100e0a, hover: 0x3a3426, text: 0xf3eee1, dim: 0xada590, faint: 0x6e6652, accent: 0xffc23d },
    Theme { name: "Carbon", bg: 0x0d0d0e, surface: 0x1c1c1e, field: 0x080809, hover: 0x2f2f33, text: 0xeeeeef, dim: 0x9d9da2, faint: 0x606066, accent: 0xe2e4ea },
];
const NO_ACCENT: u32 = u32::MAX;
static THEME: AtomicUsize = AtomicUsize::new(0);
static OWN_ACCENT: AtomicU32 = AtomicU32::new(NO_ACCENT);

/// Changes the colours of everything drawn from now on. An own accent colour replaces the theme's.
pub fn set_theme(index: usize, accent: Option<u32>) {
    THEME.store(if index < THEMES.len() { index } else { 0 }, Relaxed);
    OWN_ACCENT.store(accent.map_or(NO_ACCENT, |c| c & 0xff_ffff), Relaxed);
}

fn theme() -> &'static Theme { &THEMES[THEME.load(Relaxed)] }
pub fn bg() -> u32 { theme().bg }
pub fn surface() -> u32 { theme().surface }
pub fn field() -> u32 { theme().field }
pub fn text() -> u32 { theme().text }
pub fn accent() -> u32 {
    match OWN_ACCENT.load(Relaxed) { NO_ACCENT => theme().accent, own => own }
}
fn hover() -> u32 { theme().hover }
fn dim() -> u32 { theme().dim }
fn faint() -> u32 { theme().faint }
/// Between the background and a surface: a tab under the mouse.
fn tint() -> u32 { mix(bg(), surface(), 75) }

/// `b` over `a`, in percent.
fn mix(a: u32, b: u32, percent: u32) -> u32 {
    [16, 8, 0].iter().map(|s| ((a >> s & 0xff) * (100 - percent) + (b >> s & 0xff) * percent) / 100 << s).sum()
}

/// Black or white, whichever is easier to read on this colour.
fn ink(on: u32) -> u32 {
    let light = (on >> 16 & 0xff) * 299 + (on >> 8 & 0xff) * 587 + (on & 0xff) * 114;
    if light > 140_000 { 0x141518 } else { 0xffffff }
}

/// Reads "#ff7a3d", "ff7a3d" or "#f73".
pub fn parse_color(s: &str) -> Option<u32> {
    let s = s.trim();
    let s = s.strip_prefix('#').unwrap_or(s);
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(s, 16).ok()?;
    match s.len() {
        6 => Some(n),
        3 => Some((n >> 8 & 15) * 0x11_0000 | (n >> 4 & 15) * 0x1100 | (n & 15) * 0x11),
        _ => None,
    }
}

pub const GROUP_COLORS: &[(&str, u32)] = &[("Orange", 0xff9152), ("Red", 0xf4606c), ("Yellow", 0xf2c94c), ("Green", 0x5fcf80),
    ("Cyan", 0x4fd0d9), ("Blue", 0x5b9dff), ("Purple", 0xa98bff), ("Pink", 0xf582c0)];

const PRIVATE: u32 = 0xa98bff;
const GOOD: u32 = 0x4cc38a;
const BAD: u32 = 0xff5c5c;
const WARN: u32 = 0xf5b03e;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit { SearchBox, Engine, PopUps, Section(usize), None, Tab(usize), Close(usize), Plus, Back, Forward, Reload, Field, Star, Vpn, Shield, Menu, Row(usize), Remove(usize),
    /// On the bookmarks bar: an entry, the button for those that don't fit, and the rest of the bar.
    Mark(usize), More, Marks,
    /// In the sidebar: an app, and the button to add one. Then the buttons above an app's page.
    Side(usize), SideAdd, PanelReload, PanelOut, PanelClose,
    /// The coloured name before a group of tabs, and the button with the workspace's name.
    Group(usize), Workspace,
    /// On a new tab: a tile, and the one to add another.
    Dial(usize), DialAdd,
    /// The other half of a split view, when it has no page.
    Partner,
    /// The button on a page that stopped working, to load it again.
    Again,
    /// In the address field, for the passwords of this site.
    Key,
    /// An extension with a button of its own, the button for all of them, and the one that adds the extension on a store's page.
    Addon(usize), Addons, Offer,
    /// The button for more at the end of a row in the settings.
    RowMenu(usize) }

/// Where a dragged entry of the bookmarks bar would go.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Place { Before(usize), Into(usize) }

/// What is dragged where the tabs are: a tab or a whole group, by its id, as the strip can change meanwhile.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Held { Tab(u32), Group(u32) }

/// Where it would go when let go, also by ids.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Landing {
    /// Before this tab, or after all others; in this group, or in none; and among the pinned tabs or not.
    /// A held group ignores `group` and is never pinned: `before` is then never inside another group.
    Slot { before: Option<u32>, group: Option<u32>, pinned: bool },
    /// Together with this tab: into its group, or into a new one of the two.
    Onto(u32),
}

/// A drag in progress.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Lift {
    pub held: Held,
    /// Where in the tab or name it was taken, from its left and top edge.
    pub grip: (i32, i32),
    pub at: (i32, i32),
    /// `None` when letting go here changes nothing.
    pub to: Option<Landing>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum VpnLight { On, Off, Connecting, Failing }

pub struct Icon(*mut GpBitmap);
impl Icon {
    /// A copy for use in a menu, which the caller has to delete.
    pub fn menu_bitmap(&self, size: i32) -> Option<HBITMAP> {
        const PREMULTIPLIED: i32 = 0xe200b;
        unsafe {
            let mut bmp = ptr::null_mut();
            GdipCreateBitmapFromScan0(size, size, 0, PREMULTIPLIED, None, &mut bmp);
            if bmp.is_null() {
                return None;
            }
            let bmp = Icon(bmp);
            let mut g = ptr::null_mut();
            GdipGetImageGraphicsContext(bmp.0 as _, &mut g);
            if g.is_null() {
                return None;
            }
            GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
            GdipDrawImageRectI(g, self.0 as _, 0, 0, size, size);
            GdipDeleteGraphics(g);
            let mut out = HBITMAP::default();
            (GdipCreateHBITMAPFromBitmap(bmp.0, &mut out, 0) == Ok && !out.is_invalid()).then_some(out)
        }
    }

    pub fn from_png(data: &[u8]) -> Option<Rc<Icon>> {
        unsafe {
            let stream = SHCreateMemStream(Some(data))?;
            let mut bmp = ptr::null_mut();
            (GdipCreateBitmapFromStream(&stream, &mut bmp) == Ok && !bmp.is_null()).then(|| Rc::new(Icon(bmp)))
        }
    }
}
impl Drop for Icon {
    fn drop(&mut self) {
        unsafe { GdipDisposeImage(self.0 as *mut GpImage) };
    }
}

const SMALL: u32 = 32;

/// The image as a PNG of at most 32 by 32 pixels, or nothing if it isn't a usable image.
pub fn small_png(data: &[u8]) -> Option<Vec<u8>> {
    let icon = Icon::from_png(data)?;
    unsafe {
        let (mut w, mut h) = (0, 0);
        GdipGetImageWidth(icon.0 as _, &mut w);
        GdipGetImageHeight(icon.0 as _, &mut h);
        if w == 0 || h == 0 {
            return None;
        }
        if w <= SMALL && h <= SMALL && data.len() <= 8192 {
            return Some(data.to_vec());
        }
        let most = w.max(h);
        let (sw, sh) = ((w * SMALL / most).max(1) as i32, (h * SMALL / most).max(1) as i32);
        draw_png(SMALL, |g| {
            GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
            GdipDrawImageRectI(g, icon.0 as _, (SMALL as i32 - sw) / 2, (SMALL as i32 - sh) / 2, sw, sh);
        })
    }
}

/// Draws on an empty square image and returns it as a PNG.
unsafe fn draw_png(size: u32, draw: impl FnOnce(*mut GpGraphics)) -> Option<Vec<u8>> {
    const PNG: windows::core::GUID = windows::core::GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
    const ARGB: i32 = 0x26200a;
    let mut bmp = ptr::null_mut();
    GdipCreateBitmapFromScan0(size as i32, size as i32, 0, ARGB, None, &mut bmp);
    if bmp.is_null() {
        return None;
    }
    let bmp = Icon(bmp);
    let mut g = ptr::null_mut();
    GdipGetImageGraphicsContext(bmp.0 as _, &mut g);
    if g.is_null() {
        return None;
    }
    draw(g);
    GdipDeleteGraphics(g);
    let stream = SHCreateMemStream(None)?;
    if GdipSaveImageToStream(bmp.0 as _, &stream, &PNG, ptr::null()) != Ok {
        return None;
    }
    stream.Seek(0, windows::Win32::System::Com::STREAM_SEEK_SET, None).ok()?;
    Some(crate::web::read(&stream)).filter(|p| !p.is_empty())
}

#[cfg(test)]
pub fn test_png(size: u32, argb: u32) -> Vec<u8> {
    start_gdiplus();
    unsafe { draw_png(size, |g| { GdipGraphicsClear(g, argb); }).unwrap() }
}

#[cfg(test)]
pub fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    let n = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
    Some((n(16)?, n(20)?))
}

#[derive(Default)]
pub struct TabView {
    pub id: u32,
    pub title: String,
    pub icon: Option<Rc<Icon>>,
    pub private: bool,
    pub loading: bool,
    pub asleep: bool,
    pub muted: bool,
    pub playing: bool,
    /// Small, without a title or a button to close it. Pinned tabs come first.
    pub pinned: bool,
    /// Index into the groups. Tabs of one group are next to each other.
    pub group: Option<usize>,
}

pub struct GroupView {
    pub id: u32,
    pub name: String,
    pub color: u32,
    /// Only its name shows, and the active tab if that is one of them.
    pub collapsed: bool,
}

/// An app in the sidebar.
pub struct SideView {
    pub name: String,
    /// Drawn instead of the first letters of the name, if not empty.
    pub glyph: &'static str,
    pub color: u32,
    pub icon: Option<Rc<Icon>>,
    pub open: bool,
    pub live: bool,
    pub playing: bool,
}

/// A tile on a new tab.
pub struct DialView {
    pub title: String,
    pub icon: Option<Rc<Icon>>,
}

/// What the toolbar shows of extensions.
#[derive(Default)]
pub struct AddonsView {
    /// Some are installed, and one of them waits for an answer.
    pub any: bool,
    pub news: bool,
    /// They aren't used in this tab.
    pub private: bool,
    pub pinned: Vec<(String, Option<Rc<Icon>>)>,
    /// What the pinned ones write on their buttons, and its colour.
    pub badges: Vec<(String, u32)>,
    pub offer: Option<Offering>,
}

/// How far the extension on a store's page is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Offering { Add, Adding, Added }

/// An entry on the bookmarks bar.
pub struct Mark {
    pub title: String,
    pub folder: bool,
    icon: Option<Rc<Icon>>,
    /// Width of the title in pixels.
    width: i32,
}

pub struct View {
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
    pub tabs: Vec<TabView>,
    pub active: usize,
    pub back: bool,
    pub forward: bool,
    pub starred: bool,
    pub shield_on: bool,
    pub shield_ready: bool,
    pub blocked: u32,
    /// The page came over a connection that others can read.
    pub insecure: bool,
    /// `None` when no VPN account is linked.
    pub vpn: Option<VpnLight>,
    /// Shown when the active tab has no page: (heading, hint).
    pub blank: Option<(String, String)>,
    /// With a button under it that loads the page again.
    pub again: bool,
    /// A new tab shows the animated logo: which tab, and whether it is private.
    pub logo: Option<(u32, bool)>,
    /// The history or bookmarks page, when that is what the active tab shows.
    pub panel: Option<Panel>,
    /// Empty when the bookmarks bar is hidden.
    pub marks: Vec<Mark>,
    /// Set while an entry of the bar is being dragged.
    pub drop: Option<Place>,
    /// Set while a tab or a group is being dragged.
    pub lift: Option<Lift>,
    pub groups: Vec<GroupView>,
    /// The tabs are a column at the left instead of a strip at the top.
    pub vertical: bool,
    /// Rows of that column scrolled past.
    pub tab_scroll: i32,
    /// The tab in the other half of a split view.
    pub partner: Option<usize>,
    /// Shown in the other half when that has no page: (heading, hint).
    pub partner_blank: Option<(String, String)>,
    /// The name on the workspace button, which is hidden without one.
    pub workspace: Option<String>,
    /// Shows the sidebar even without apps, for the button that adds them.
    pub side_on: bool,
    /// The apps in the sidebar, which is otherwise hidden when there are none.
    pub side: Vec<SideView>,
    /// The name of the app whose panel is open.
    pub side_open: Option<String>,
    /// Shown in the panel while the app has no page yet.
    pub side_blank: Option<String>,
    /// Two tabs side by side; true when the active one is on the left.
    pub split: Option<bool>,
    /// The key button in the address field.
    pub key: bool,
    /// How many windows the page was not allowed to open. Its button in the address field is hidden at 0.
    pub pop_ups: u32,
    /// The name of the search engine, for the search box on a new tab.
    pub engine: String,
    /// On a new tab: the text box is in the address field at the top, not in the search box on the page.
    pub typing_on_top: bool,
    pub dials: Vec<DialView>,
    pub dial_add: bool,
    pub addons: AddonsView,
    pub fullscreen: bool,
    pub hover: Hit,
    /// The row of the welcome page that the keyboard is at.
    pub chosen: Option<usize>,
    pub fonts: Fonts,
}

#[derive(Default)]
pub struct Row {
    pub glyph: &'static str,
    /// Drawn in place of the glyph.
    pub icon: Option<Rc<Icon>>,
    pub title: String,
    pub detail: String,
    /// Short text on the right, such as a time.
    pub note: String,
    /// A heading between rows, not something to open.
    pub heading: bool,
    pub control: Control,
}

/// What a row has at its right end.
#[derive(Default, Clone, PartialEq)]
pub enum Control {
    /// The button that removes it.
    #[default]
    Remove,
    Switch(bool),
    /// A switch, and a button for what else can be done.
    More(bool),
    /// The present choice, and an arrow because a click offers others.
    Choice(String),
    /// The text of a button.
    Button(String),
}

pub struct Panel {
    pub title: &'static str,
    pub empty: &'static str,
    pub rows: Vec<Row>,
    /// Pixels scrolled past.
    pub scroll: i32,
    /// For settings: every row is higher, with its detail in a line under the title.
    pub tall: bool,
    /// For settings: a list at the left (glyph, title). Each stands for the heading row of the same title.
    pub sections: Vec<(&'static str, &'static str)>,
}

/// The suggestions under the address bar, which have a window of their own to sit above the page.
pub struct DropDown {
    pub rows: Vec<Row>,
    pub selected: Option<usize>,
}

/// What a page asks.
#[derive(Default)]
pub struct Asking {
    pub title: String,
    pub text: String,
    pub buttons: Vec<(Reply, &'static str)>,
    /// With a box to type in.
    pub field: bool,
    pub chosen: usize,
    pub hover: Option<usize>,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reply { Yes, No, Never }
pub struct AskLayout { pub size: (i32, i32), text: RECT, pub field: RECT, pub buttons: Vec<RECT> }

/// The window with the downloads, above the page.
#[derive(Default, PartialEq)]
pub struct Fly {
    pub rows: Vec<FlyRow>,
    /// The user opened it, so it says so if there is nothing, and leads to the folder.
    pub list: bool,
    pub hover: Option<(usize, FlyDo)>,
    /// What the keyboard is at: which download, or 0 for the line under the rows, and what Enter does.
    pub chosen: Option<(u64, FlyDo)>,
}
#[derive(PartialEq)]
pub struct FlyRow {
    /// Which download it is.
    pub n: u64,
    pub name: String,
    pub status: String,
    pub tone: Tone,
    /// How much of it is there, in percent.
    pub part: Option<i32>,
    /// Its buttons have words, as they are the answer to a question.
    pub asks: bool,
    pub buttons: Vec<FlyDo>,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone { Plain, Warn, Bad, Link }
/// `All` opens the folder, and `Shut` closes the window: both are in the line under the rows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FlyDo { Open, Keep, Remove, Folder, Again, Pause, Resume, All, Shut }
impl FlyDo {
    /// As a screen reader says it.
    pub fn word(self) -> &'static str {
        match self {
            FlyDo::Open => "Open file",
            FlyDo::Keep => "Keep",
            FlyDo::Remove => "Remove",
            FlyDo::Folder => "Show in folder",
            FlyDo::Again => "Try again",
            FlyDo::Pause => "Pause",
            FlyDo::Resume => "Continue",
            FlyDo::All => "Open downloads folder",
            FlyDo::Shut => "Close",
        }
    }
}
impl Fly {
    /// All that can be pressed, line by line.
    fn lines(&self) -> Vec<(u64, Vec<FlyDo>)> {
        let mut lines: Vec<_> = self.rows.iter().map(|r| (r.n, (r.tone == Tone::Link).then_some(FlyDo::Open).into_iter().chain(r.buttons.iter().copied()).collect())).collect();
        if self.list {
            lines.push((0, vec![FlyDo::All, FlyDo::Shut]));
        }
        lines.retain(|l: &(u64, Vec<FlyDo>)| !l.1.is_empty());
        lines
    }
    /// Where the keyboard goes: to the next thing, or with `line` to the next line.
    pub fn step(&mut self, back: bool, line: bool) {
        let lines = self.lines();
        let next = |i: Option<usize>, all: usize| match i {
            Some(i) => (i + if back { all - 1 } else { 1 }) % all,
            None => if back { all - 1 } else { 0 },
        };
        if lines.is_empty() {
            self.chosen = None;
        } else if line {
            let (n, does) = &lines[next(self.chosen.and_then(|c| lines.iter().position(|l| l.0 == c.0)), lines.len())];
            self.chosen = Some((*n, self.chosen.map(|c| c.1).filter(|d| does.contains(d)).unwrap_or(does[0])));
        } else {
            let all: Vec<_> = lines.iter().flat_map(|(n, does)| does.iter().map(|d| (*n, *d))).collect();
            self.chosen = Some(all[next(self.chosen.and_then(|c| all.iter().position(|a| *a == c)), all.len())]);
        }
    }
    /// After the rows changed. What isn't there any more is not replaced by something else, so Enter can't do what wasn't meant.
    pub fn keep_chosen(&mut self) {
        let Some((n, was)) = self.chosen else { return };
        let there = |d| self.lines().iter().any(|l| l.0 == n && l.1.contains(&d));
        let other = match was { FlyDo::Pause => FlyDo::Resume, FlyDo::Resume => FlyDo::Pause, d => d };
        self.chosen = [was, other].into_iter().find(|d| there(*d)).map(|d| (n, d));
    }
}

const FLY: i32 = 348;
const FLY_ROW: i32 = 52;
const FLY_FOOT: i32 = 38;
const ROW: i32 = 36;
const SIDE_ROW: i32 = 44;
/// The settings: a row, and the list of sections with the gap after it.
const TALL_ROW: i32 = 54;
const NAV: i32 = 220;
const NAV_GAP: i32 = 24;
const NAV_ROW: i32 = 40;
/// The heading of the welcome page, which looks different from the other own pages, and the line under it.
pub const WELCOME: &str = "Welcome to Drakonyx";
const WELCOME_HINT: &str = "Pick what you like. You can change it later in Settings.";

pub struct Fonts { pub text: HFONT, pub field: HFONT, pub icon: HFONT, pub small: HFONT, pub big: HFONT, pub title: HFONT, pub bold: HFONT, pub tiny: HFONT }
impl Fonts {
    pub fn new(dpi: u32) -> Self {
        let f = |px: i32, weight: i32, face: PCWSTR| unsafe {
            CreateFontW(-(px * dpi as i32 / 96), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, face)
        };
        let ui = w!("Segoe UI");
        // Same glyph codes in both; Windows 10 only has the older font.
        let glyphs = if font_exists(w!("Segoe Fluent Icons")) { w!("Segoe Fluent Icons") } else { w!("Segoe MDL2 Assets") };
        Fonts { text: f(12, 400, ui), field: f(14, 400, ui), icon: f(14, 400, glyphs), small: f(10, 400, glyphs), big: f(34, 600, ui), title: f(22, 600, ui), bold: f(12, 600, ui), tiny: f(10, 600, ui) }
    }
}
impl Drop for Fonts {
    fn drop(&mut self) {
        for f in [self.text, self.field, self.icon, self.small, self.big, self.title, self.bold, self.tiny] {
            unsafe { let _ = DeleteObject(f.into()); }
        }
    }
}

pub fn font_exists(face: PCWSTR) -> bool {
    unsafe extern "system" fn found(_: *const LOGFONTW, _: *const TEXTMETRICW, _: u32, out: LPARAM) -> i32 {
        *(out.0 as *mut bool) = true;
        0
    }
    let mut yes = false;
    unsafe {
        let dc = GetDC(None);
        EnumFontFamiliesW(dc, face, Some(found), LPARAM(&mut yes as *mut _ as isize));
        ReleaseDC(None, dc);
    }
    yes
}

pub fn colorref(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xff) << 16 | rgb & 0xff00 | rgb >> 16)
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

/// A square of this size in the middle.
fn middle(r: RECT, size: i32) -> RECT {
    rect((r.left + r.right - size) / 2, (r.top + r.bottom - size) / 2, size, size)
}

/// Where the tabs and what belongs to them go. What doesn't show has an empty rectangle.
struct Tabs { tabs: Vec<RECT>, groups: Vec<RECT>, plus: RECT, workspace: RECT }

/// A line in the column of tabs.
#[derive(Clone, Copy, PartialEq)]
enum Line { Group(usize), Tab(usize) }

/// What a new tab shows, from top to bottom.
struct NewTab { logo: Option<RECT>, heading: Option<i32>, hint: Option<i32>, search: Option<RECT>, tiles: Vec<RECT> }

impl View {
    fn s(&self, v: i32) -> i32 { v * self.dpi as i32 / 96 }

    /// The height of the tabs at the top.
    fn strip(&self) -> i32 { if self.vertical { 0 } else { STRIP } }

    pub fn chrome_height(&self) -> i32 {
        if self.fullscreen { 0 } else { self.s(self.strip() + BAR + if self.marks.is_empty() { 0 } else { MARKS }) }
    }

    fn side_width(&self) -> i32 {
        if self.fullscreen || !self.side_on && self.side.is_empty() { 0 } else { self.s(SIDE) }
    }

    fn column_width(&self) -> i32 {
        if self.fullscreen || !self.vertical { 0 } else { self.s(COLUMN).min((self.width - self.side_width()) / 2).max(0) }
    }

    /// The panel of an app, with its header.
    fn side_panel(&self) -> Option<RECT> {
        if self.fullscreen || self.side_open.is_none() {
            return None;
        }
        let left = self.side_width() + self.column_width();
        let w = self.s(PANEL).min((self.width - left) / 2).max(0);
        let top = self.chrome_height();
        Some(RECT { left, top, right: left + w, bottom: self.height.max(top) })
    }

    /// The left edge of what is left for pages, after the sidebar, the column of tabs and an open panel.
    pub fn content_left(&self) -> i32 {
        self.side_panel().map_or(self.side_width() + self.column_width(), |p| p.right)
    }

    /// Everything that is left for pages: one, or two side by side.
    fn pages(&self) -> RECT {
        let (left, top) = (self.content_left(), self.chrome_height());
        RECT { left, top, right: self.width.max(left), bottom: self.height.max(top) }
    }

    fn halves(&self) -> Option<[RECT; 2]> {
        self.split.filter(|_| !self.fullscreen)?;
        let p = self.pages();
        // Above both is a line that marks the active one.
        let top = (p.top + self.s(2)).min(p.bottom);
        let mid = p.left + (p.right - p.left - self.s(GAP)).max(0) / 2;
        Some([RECT { top, right: mid, ..p }, RECT { top, left: (mid + self.s(GAP)).min(p.right), ..p }])
    }

    /// Where the active tab's page goes.
    pub fn page_rect(&self) -> RECT {
        self.halves().map_or(self.pages(), |h| h[if self.split == Some(true) { 0 } else { 1 }])
    }

    /// Where the page in the other half of a split view goes. Empty without one.
    pub fn partner_rect(&self) -> RECT {
        self.halves().map_or(RECT::default(), |h| h[if self.split == Some(true) { 1 } else { 0 }])
    }

    /// Where the page of the open app goes. Empty without one.
    pub fn side_page_rect(&self) -> RECT {
        self.side_panel().map_or(RECT::default(), |p| RECT { top: (p.top + self.s(HEADER)).min(p.bottom), right: (p.right - self.s(1)).max(p.left), ..p })
    }

    /// Replaces the entries on the bookmarks bar: (title, whether it is a folder, icon).
    pub fn set_marks(&mut self, marks: Vec<(String, bool, Option<Rc<Icon>>)>) {
        let font = self.fonts.text;
        self.marks = measure(|c| marks.into_iter().map(|(title, folder, icon)| Mark { width: c.width(&title, font), title, folder, icon }).collect());
    }

    /// Where the entries that fit on the bookmarks bar go.
    pub fn mark_rects(&self) -> Vec<RECT> {
        let (y, h, gap) = (self.s(self.strip() + BAR + 2), self.s(MARKS - 7), self.s(2));
        let mut x = self.side_width() + self.s(8);
        let mut rects = Vec::new();
        for m in &self.marks {
            let w = m.width.min(self.s(150)) + self.s(36);
            if x + w > self.width - self.s(8) {
                break;
            }
            rects.push(rect(x, y, w, h));
            x += w + gap;
        }
        if rects.len() < self.marks.len() {
            let more = self.more_rect().left;
            while rects.last().is_some_and(|r| r.right > more) {
                rects.pop();
            }
        }
        rects
    }

    /// Whether a dragged entry is still over the bookmarks bar, or close to it.
    pub fn near_marks(&self, y: i32) -> bool {
        y >= self.s(self.strip() + BAR - 16) && y < self.s(self.strip() + BAR + MARKS + 16)
    }

    /// Where entry `from` would go if it were dropped at `x`.
    pub fn drop_place(&self, x: i32, from: usize) -> Place {
        let rects = self.mark_rects();
        let folder = |i: usize| self.marks.get(i).is_some_and(|m| m.folder);
        for (i, r) in rects.iter().enumerate() {
            let edge = (r.right - r.left) / 4;
            if folder(i) && i != from && !folder(from) && x >= r.left + edge && x < r.right - edge {
                return Place::Into(i);
            }
            if x < (r.left + r.right) / 2 {
                return Place::Before(i);
            }
        }
        Place::Before(rects.len())
    }

    pub fn more_rect(&self) -> RECT {
        rect(self.width - self.s(42), self.s(self.strip() + BAR + 2), self.s(34), self.s(MARKS - 7))
    }

    fn hit_marks(&self, inside: impl Fn(RECT) -> bool) -> Hit {
        let rects = self.mark_rects();
        match rects.iter().position(|r| inside(*r)) {
            Some(i) => Hit::Mark(i),
            None if rects.len() < self.marks.len() && inside(self.more_rect()) => Hit::More,
            None => Hit::Marks,
        }
    }

    fn paint_marks(&self, c: &Canvas) {
        c.fill(rect(self.side_width(), self.s(self.strip() + BAR), self.width - self.side_width(), self.s(MARKS)), surface());
        let rects = self.mark_rects();
        for (i, (m, r)) in self.marks.iter().zip(&rects).enumerate() {
            if self.hover == Hit::Mark(i) && self.drop.is_none() || self.drop == Some(Place::Into(i)) {
                c.round(*r, self.s(6), hover());
            }
            let icon = RECT { left: r.left + self.s(6), right: r.left + self.s(24), ..*r };
            self.icon(c, m.icon.as_ref(), if m.folder { FOLDER } else { GLOBE }, icon, dim());
            c.text(&m.title, RECT { left: r.left + self.s(29), right: r.right - self.s(5), ..*r }, self.fonts.text, text(), DT_END_ELLIPSIS);
        }
        if let Some(Place::Before(i)) = self.drop {
            let x = rects.get(i).map(|r| r.left).or(rects.last().map(|r| r.right + self.s(2))).unwrap_or(self.side_width() + self.s(8));
            c.fill(rect(x - self.s(2), self.s(self.strip() + BAR + 4), self.s(2), self.s(MARKS - 11)), accent());
        }
        if rects.len() < self.marks.len() {
            let r = self.more_rect();
            if self.hover == Hit::More {
                c.round(r, self.s(6), hover());
            }
            c.text("»", r, self.fonts.field, text(), DT_CENTER);
        }
    }

    /// A site's own icon, or a glyph if there is none, centred in `at`.
    fn icon(&self, c: &Canvas, icon: Option<&Rc<Icon>>, glyph: &str, at: RECT, color: u32) {
        match icon {
            Some(i) => c.image(i, middle(at, self.s(16))),
            None => c.text(glyph, at, self.fonts.icon, color, DT_CENTER),
        }
    }

    /// The groups' names and the tabs that show, in order.
    fn lines(&self) -> Vec<Line> {
        let mut lines = Vec::new();
        for (i, t) in self.tabs.iter().enumerate() {
            let group = t.group.and_then(|g| Some((g, self.groups.get(g)?)));
            if let Some((g, _)) = group.filter(|(g, _)| !lines.contains(&Line::Group(*g))) {
                lines.push(Line::Group(g));
            }
            if i == self.active || !group.is_some_and(|(_, g)| g.collapsed) {
                lines.push(Line::Tab(i));
            }
        }
        lines
    }

    /// How many tabs a collapsed group has.
    fn count(&self, group: usize) -> String {
        if !self.groups[group].collapsed {
            return String::new();
        }
        self.tabs.iter().filter(|t| t.group == Some(group)).count().to_string()
    }

    /// The width of a group's name with what is around it.
    fn chip_width(&self, c: &Canvas, group: usize) -> i32 {
        let part = |s: &str, most| if s.is_empty() { 0 } else { c.width(s, self.fonts.bold).min(self.s(most)) };
        match (part(&self.groups[group].name, 110), part(&self.count(group), 40)) {
            (0, 0) => self.s(14),
            (0, w) | (w, 0) => w + self.s(16),
            (name, count) => name + count + self.s(22),
        }
    }

    fn column(&self) -> RECT {
        let (left, top) = (self.side_width(), self.chrome_height());
        RECT { left, top, right: left + self.column_width(), bottom: self.height.max(top) }
    }

    /// In the column of tabs: where the lines begin, and how many fit. The button for a new tab comes after them.
    fn column_lines(&self, all: usize) -> (i32, usize) {
        let c = self.column();
        let top = c.top + self.s(if self.workspace.is_some() { 48 } else { 8 });
        let room = ((c.bottom - top - self.s(4)) / self.s(ROW)).max(0) as usize;
        (top, if all < room { all } else { room.saturating_sub(1).max(1) })
    }

    /// The first line that shows in the column of tabs.
    fn first_line(&self, all: usize) -> usize {
        (self.tab_scroll.max(0) as usize).min(all.saturating_sub(self.column_lines(all).1))
    }

    pub fn scroll_tabs(&mut self, by: i32) {
        if self.vertical {
            self.tab_scroll = self.first_line(self.lines().len()) as i32;
            self.tab_scroll += by;
            self.tab_scroll = self.first_line(self.lines().len()) as i32;
        }
    }

    /// Whether the mouse is where the tabs are.
    pub fn over_tabs(&self, x: i32, y: i32) -> bool {
        let c = self.tabs_area();
        !self.fullscreen && x >= c.left && x < c.right && y >= c.top && y < c.bottom
    }

    /// What a press at `h` can drag, and where it is.
    pub fn hold(&self, h: Hit) -> Option<(Held, RECT)> {
        let held = match h {
            Hit::Tab(i) => Held::Tab(self.tabs.get(i)?.id),
            Hit::Group(i) => Held::Group(self.groups.get(i)?.id),
            _ => return None,
        };
        Some((held, self.hit_rect(h)))
    }

    /// Where a tab or the name of a group is now.
    pub fn held_rect(&self, held: Held) -> RECT {
        self.hit_rect(match held {
            Held::Tab(id) => self.tabs.iter().position(|t| t.id == id).map_or(Hit::None, Hit::Tab),
            Held::Group(id) => self.groups.iter().position(|g| g.id == id).map_or(Hit::None, Hit::Group),
        })
    }

    /// Whether this line is what is dragged, or part of it.
    fn holds(&self, held: Held, line: Line) -> bool {
        match (held, line) {
            (Held::Tab(id), Line::Tab(i)) => self.tabs[i].id == id,
            (Held::Group(id), Line::Tab(i)) => self.group_of(i).is_some_and(|g| g.id == id),
            (Held::Group(id), Line::Group(g)) => self.groups[g].id == id,
            _ => false,
        }
    }

    /// Where every line begins and ends along the strip or the column, also those scrolled out of it.
    fn spans(&self) -> Vec<(Line, i32, i32)> {
        let lines = self.lines();
        if self.vertical {
            let (top, first, row) = (self.column_lines(lines.len()).0, self.first_line(lines.len()), self.s(ROW));
            return lines.into_iter().enumerate().map(|(i, l)| (l, top + (i as i32 - first as i32) * row, top + (i as i32 + 1 - first as i32) * row)).collect();
        }
        let t = self.tab_rects();
        lines.into_iter().map(|l| (l, match l { Line::Group(g) => t.groups[g], Line::Tab(i) => t.tabs[i] })).map(|(l, r)| (l, r.left, r.right)).collect()
    }

    /// Where the lines that show in the column begin and end.
    fn column_span(&self, all: usize) -> (i32, i32) {
        let (top, fit) = self.column_lines(all);
        (top, top + fit.min(all) as i32 * self.s(ROW))
    }

    fn tabs_area(&self) -> RECT {
        if self.vertical { self.column() } else { RECT { left: self.side_width(), top: 0, right: self.width, bottom: self.s(STRIP) } }
    }

    /// Where `held` would go if let go at (x, y). `still` is set once the mouse has rested there for a moment.
    pub fn landing(&self, held: Held, _grip: (i32, i32), x: i32, y: i32, still: bool) -> Option<Landing> {
        let (a, far) = (self.tabs_area(), self.s(24));
        if self.fullscreen || x < a.left - far || x >= a.right + far || y < a.top - far || y >= a.bottom + far {
            return None;
        }
        // The held tab, or the first one of the held group.
        let own = (0..self.tabs.len()).find(|i| self.holds(held, Line::Tab(*i)))?;
        let whole = matches!(held, Held::Group(_));
        let spans = self.spans();
        let at = if self.vertical { let (top, end) = self.column_span(spans.len()); y.clamp(top, end) } else { x };
        let group = |i: usize| self.tabs[i].group.filter(|g| *g < self.groups.len());
        let next = |from: usize| (from..self.tabs.len()).find(|i| !self.holds(held, Line::Tab(*i))).map(|i| self.tabs[i].id);

        if still && !whole && !self.tabs[own].pinned && self.over_tabs(x, y) {
            let onto = spans.iter().find_map(|&(l, from, to)| match l {
                Line::Tab(i) if at >= from + (to - from) / 4 && at < to - (to - from) / 4 => Some(i),
                _ => None,
            });
            if let Some(i) = onto.filter(|&i| i != own && !self.tabs[i].pinned && (group(i).is_none() || group(i) != group(own))) {
                return Some(Landing::Onto(self.tabs[i].id));
            }
        }
        // The active tab of a collapsed group stays in it while the mouse is still over its place.
        if let Some(g) = self.group_of(own).filter(|g| g.collapsed && !whole) {
            if spans.iter().any(|&(l, from, to)| self.holds(held, l) && at >= from && at < to) {
                return Some(Landing::Slot { before: next(own), group: Some(g.id), pinned: false });
            }
        }
        // All else, with every group that nothing can go into as one line.
        let mut rest: Vec<(Line, i32, i32)> = Vec::new();
        for &(l, from, to) in spans.iter().filter(|s| !self.holds(held, s.0)) {
            let name = match l { Line::Tab(i) => group(i).filter(|g| whole || self.groups[*g].collapsed).map(Line::Group), _ => None };
            match rest.last_mut() {
                Some(last) if Some(last.0) == name => last.2 = to,
                _ => rest.push((l, from, to)),
            }
        }
        let pinned = |l: Line| matches!(l, Line::Tab(i) if self.tabs[i].pinned);
        let pins = rest.iter().filter(|l| pinned(l.0)).count();
        let mut n = rest.iter().filter(|(_, from, to)| at >= (from + to) / 2).count();
        if whole {
            n = n.max(pins);
        }
        let before = rest.get(n).and_then(|l| next(match l.0 { Line::Tab(i) => i, Line::Group(g) => self.tabs.iter().position(|t| t.group == Some(g))? }));
        if whole {
            return Some(Landing::Slot { before, group: None, pinned: false });
        }
        // Whether the mouse has not passed the last of these lines, the held one included.
        let within = |these: &dyn Fn(Line) -> bool| spans.iter().rev().find(|s| these(s.0)).is_some_and(|s| at < s.2);
        if n < pins || n == pins && within(&pinned) {
            return Some(Landing::Slot { before, group: None, pinned: true });
        }
        let last = n.checked_sub(1).and_then(|i| match rest[i].0 { Line::Group(g) => Some(g), Line::Tab(i) => group(i) }).filter(|g| !self.groups[*g].collapsed);
        let in_group = |g: usize, l: Line| matches!(l, Line::Tab(i) if group(i) == Some(g));
        let joined = last.filter(|&g| rest.get(n).is_some_and(|l| in_group(g, l.0)) || within(&|l| in_group(g, l)));
        Some(Landing::Slot { before, group: joined.map(|g| self.groups[g].id), pinned: false })
    }

    /// While dragging near the top or bottom of a column that has more tabs: how far to scroll it now.
    pub fn drag_scroll(&self, y: i32) -> i32 {
        // Not while the mouse is away from the column.
        if !self.vertical || self.fullscreen || self.lift.is_some_and(|l| l.to.is_none()) {
            return 0;
        }
        let all = self.lines().len();
        let ((top, end), first, near) = (self.column_span(all), self.first_line(all), self.s(ROW / 2));
        if first > 0 && y < top + near {
            -1
        } else if first + self.column_lines(all).1 < all && y >= end - near {
            1
        } else {
            0
        }
    }

    /// Scrolls the column of tabs so that the active one shows.
    pub fn reveal_tab(&mut self) {
        let lines = self.lines();
        let (first, fit) = (self.first_line(lines.len()), self.column_lines(lines.len()).1);
        if let Some(at) = lines.iter().position(|l| *l == Line::Tab(self.active)).filter(|_| self.vertical) {
            self.tab_scroll = first.clamp((at + 1).saturating_sub(fit), at) as i32;
        }
    }

    fn tab_rects(&self) -> Tabs {
        let lines = self.lines();
        let mut t = Tabs { tabs: vec![RECT::default(); self.tabs.len()], groups: vec![RECT::default(); self.groups.len()], plus: RECT::default(), workspace: RECT::default() };
        if self.fullscreen {
            return t;
        }
        if self.vertical {
            let (c, (top, fit), first) = (self.column(), self.column_lines(lines.len()), self.first_line(lines.len()));
            let (left, right) = (c.left + self.s(8), c.right - self.s(9));
            let at = |i: usize| RECT { left, right, top: top + i as i32 * self.s(ROW) + self.s(2), bottom: top + (i as i32 + 1) * self.s(ROW) - self.s(2) };
            if self.workspace.is_some() {
                t.workspace = RECT { left, right, top: c.top + self.s(8), bottom: c.top + self.s(40) };
            }
            let shown = &lines[first..(first + fit).min(lines.len())];
            for (i, l) in shown.iter().enumerate() {
                match *l {
                    Line::Group(g) => t.groups[g] = at(i),
                    // Tabs of a group stand a little to the right, after the line in its colour.
                    Line::Tab(n) => t.tabs[n] = RECT { left: left + if self.group_of(n).is_some() { self.s(10) } else { 0 }, ..at(i) },
                }
            }
            t.plus = at(shown.len());
            return t;
        }
        let mut x = self.side_width() + self.s(8);
        if let Some(name) = &self.workspace {
            let w = measure(|c| c.width(name, self.fonts.bold)) + self.s(34);
            t.workspace = rect(x, self.s(9), w.min(self.s(120)).min((self.width - x) / 4), self.s(26));
            x = t.workspace.right + self.s(8);
        }
        // The names of groups never take more than half of the room, or the tabs would be too small to hit.
        let groups: Vec<usize> = lines.iter().filter_map(|l| if let Line::Group(g) = l { Some(*g) } else { None }).collect();
        let pinned = lines.iter().filter(|l| matches!(l, Line::Tab(i) if self.tabs[*i].pinned)).count() as i32;
        let mut chips = vec![0; self.groups.len()];
        if !groups.is_empty() {
            measure(|c| groups.iter().for_each(|&g| chips[g] = self.chip_width(c, g) + self.s(6)));
            let (all, most) = (chips.iter().sum::<i32>(), (self.width - x - self.s(48 + pinned * PINNED)).max(0) / 2);
            if all > most {
                chips.iter_mut().filter(|w| **w > 0).for_each(|w| *w = (*w * most / all).max(self.s(20)));
            }
        }
        // Pinned tabs only get smaller once the others can't.
        let n = (lines.len() - groups.len()) as i32 - pinned;
        let room = self.width - x - self.s(48) - chips.iter().sum::<i32>();
        let small = ((room - n * self.s(14)) / pinned.max(1)).clamp(self.s(14), self.s(PINNED));
        let w = ((room - pinned * small) / n.max(1)).clamp(self.s(14), self.s(230));
        for l in &lines {
            match *l {
                Line::Group(g) => {
                    t.groups[g] = rect(x, self.s(12), chips[g] - self.s(6), self.s(20));
                    x += chips[g];
                }
                Line::Tab(i) => {
                    let w = if self.tabs[i].pinned { small } else { w };
                    t.tabs[i] = rect(x, self.s(5), w - self.s(3), self.s(STRIP - 5));
                    x += w;
                }
            }
        }
        t.plus = rect((x + self.s(2)).min(self.width - self.s(36)), self.s(8), self.s(28), self.s(28));
        t
    }

    fn group_of(&self, tab: usize) -> Option<&GroupView> {
        self.groups.get(self.tabs.get(tab)?.group?)
    }

    fn close_rect(&self, i: usize, t: RECT) -> Option<RECT> {
        let room = t.right - t.left > self.s(70);
        (!self.tabs.get(i).is_some_and(|t| t.pinned) && (room || i == self.active && t.right - t.left > self.s(30)))
            .then(|| rect(t.right - self.s(26), t.top + self.s(if self.vertical { 6 } else { 7 }), self.s(20), self.s(20)))
    }

    fn button(&self, h: Hit) -> RECT {
        let (x, y) = (self.side_width(), self.s(self.strip() + 6));
        let (w, bh) = (self.s(34), self.s(34));
        let f = self.field_rect();
        match h {
            Hit::Back => rect(x + self.s(8), y, w, bh),
            Hit::Forward => rect(x + self.s(44), y, w, bh),
            Hit::Reload => rect(x + self.s(80), y, w, bh),
            Hit::Addon(i) => rect(self.addons_left() + self.s(ADDON) * i as i32, y, if i < self.pinned_shown() { w } else { 0 }, bh),
            Hit::Addons => rect(self.addons_left() + self.s(ADDON) * self.pinned_shown() as i32, y, if self.addons_show() { w } else { 0 }, bh),
            Hit::Offer => {
                let (w, key, pop_ups) = (self.offer_width(), if self.key_shows() { 30 } else { 0 }, if self.pop_ups_show() { POP_UPS } else { 0 });
                rect(f.right - self.s(34 + key + pop_ups) - w, f.top + self.s(5), (w - self.s(4)).max(0), self.s(24))
            }
            Hit::Key => rect(f.right - self.s(64), f.top + self.s(2), if self.key_shows() { self.s(30) } else { 0 }, self.s(30)),
            Hit::PopUps => {
                let w = if self.pop_ups_show() { self.s(POP_UPS) } else { 0 };
                rect(f.right - self.s(if self.key_shows() { 64 } else { 34 }) - w, f.top + self.s(2), w, self.s(30))
            }
            Hit::Star => rect(f.right - self.s(34), f.top + self.s(2), self.s(30), self.s(30)),
            Hit::Vpn => rect(self.width - self.s(166), y, if self.vpn.is_some() { self.s(54) } else { 0 }, bh),
            Hit::Shield => rect(self.width - self.s(110), y, self.s(62), bh),
            Hit::Menu => rect(self.width - self.s(42), y, w, bh),
            _ => f,
        }
    }

    /// There is a button for passwords, and room for it.
    fn key_shows(&self) -> bool {
        let f = self.field_rect();
        self.key && f.right - f.left >= self.s(130) + self.offer_width()
    }

    /// There is a button for blocked windows, and room for it beside the one for passwords.
    fn pop_ups_show(&self) -> bool {
        let f = self.field_rect();
        self.pop_ups > 0 && f.right - f.left >= self.s(if self.key_shows() { 174 } else { 144 }) + self.offer_width()
    }

    /// The part of the address field for the button that adds an extension.
    fn offer_width(&self) -> i32 {
        let f = self.field_rect();
        match f.right - f.left {
            _ if self.addons.offer.is_none() => 0,
            w if w >= self.s(340) => self.s(OFFER.0),
            w if w >= self.s(120) => self.s(OFFER.1),
            _ => 0,
        }
    }

    /// The left and right edge of the address field, if there were no buttons of extensions.
    fn field_room(&self) -> (i32, i32) {
        (self.side_width() + self.s(122), self.width - self.s(if self.vpn.is_some() { 174 } else { 118 }))
    }

    /// The button for all extensions. In a very narrow window they are only in the main menu.
    fn addons_show(&self) -> bool {
        let (left, right) = self.field_room();
        self.addons.any && right - left >= self.s(ADDON + if self.addons.offer.is_some() { 120 } else { 80 })
    }

    /// How many extensions with a button of their own fit. The others are in the menu of all.
    fn pinned_shown(&self) -> usize {
        let ((left, right), offer) = (self.field_room(), if self.addons.offer.is_some() { OFFER.0 } else { 0 });
        let fit = (right - left - self.s(ADDON + FIELD + offer)) / self.s(ADDON);
        if self.addons_show() { self.addons.pinned.len().min(fit.max(0) as usize) } else { 0 }
    }

    /// Where their buttons begin, after the address field.
    fn addons_left(&self) -> i32 {
        let shown = self.pinned_shown() as i32 + self.addons_show() as i32;
        self.field_room().1 + self.s(8) - shown * self.s(ADDON)
    }

    /// What to say about a button that has no text, and where it is.
    pub fn tip(&self, h: Hit) -> Option<(String, RECT)> {
        let text = match (h, self.addons.offer) {
            (Hit::Addon(i), _) => self.addons.pinned.get(i)?.0.clone(),
            (Hit::Addons, _) if self.addons.private => "Extensions aren't used in private tabs".into(),
            (Hit::Addons, _) if self.addons.news => "Extensions: an update waits for your answer".into(),
            (Hit::Addons, _) => "Extensions (Ctrl+Shift+X)".into(),
            (Hit::Offer, Some(Offering::Add)) => "Add this extension to Drakonyx".into(),
            (Hit::Offer, Some(Offering::Adding)) => "Fetching it. Click to stop".into(),
            (Hit::Offer, Some(Offering::Added)) => "Remove this extension from Drakonyx".into(),
            _ => return None,
        };
        Some((text, self.hit_rect(h)))
    }

    /// The bottom left corner of anything that can be hit, for a menu.
    /// The lower right corner, for the pop-ups of extensions.
    pub fn corner(&self, h: Hit) -> (i32, i32) {
        let r = self.hit_rect(h);
        (r.right, r.bottom)
    }

    pub fn anchor(&self, h: Hit) -> (i32, i32) {
        let r = self.hit_rect(h);
        (r.left, r.bottom)
    }

    pub fn hit_rect(&self, h: Hit) -> RECT {
        let at = |rects: Vec<RECT>, i: usize| rects.get(i).copied().unwrap_or_default();
        match h {
            Hit::None => RECT::default(),
            Hit::Tab(i) => at(self.tab_rects().tabs, i),
            Hit::Close(i) => self.close_rect(i, at(self.tab_rects().tabs, i)).unwrap_or_default(),
            Hit::Group(i) => at(self.tab_rects().groups, i),
            Hit::Plus => self.tab_rects().plus,
            Hit::Workspace => self.tab_rects().workspace,
            Hit::Remove(i) if !self.removable(i) => RECT::default(),
            Hit::RowMenu(i) if !self.has_more(i) => RECT::default(),
            Hit::Row(i) | Hit::Remove(i) | Hit::RowMenu(i) => {
                let (l, row, scroll) = (self.list_rect(), self.row(), self.panel.as_ref().map_or(0, |p| p.scroll));
                let left = match h { Hit::Row(_) => l.left, Hit::Remove(_) => l.right - self.s(36), _ => l.right - self.s(52) };
                RECT { left, right: l.right, ..rect(0, l.top + i as i32 * row - scroll, 0, row) }
            }
            Hit::Section(i) => at(self.section_rects(), i),
            Hit::Engine => self.new_tab().search.map_or(RECT::default(), |b| self.engine_rect(b)),
            Hit::SearchBox => self.new_tab().search.map_or(RECT::default(), |b| RECT { left: self.engine_rect(b).right, ..b }),
            Hit::Mark(i) => at(self.mark_rects(), i),
            Hit::More => self.more_rect(),
            Hit::Marks => rect(self.side_width(), self.s(self.strip() + BAR), self.width - self.side_width(), self.s(MARKS)),
            Hit::Side(i) => if i < self.side_shown() { self.side_rect(i) } else { RECT::default() },
            Hit::SideAdd => if self.side_width() > 0 { self.side_rect(self.side_shown()) } else { RECT::default() },
            Hit::PanelReload => self.header_button(2),
            Hit::PanelOut => self.header_button(1),
            Hit::PanelClose => self.header_button(0),
            Hit::Dial(_) | Hit::DialAdd => {
                let tiles = self.new_tab().tiles;
                tiles.iter().enumerate().find(|(i, _)| self.dial_hit(*i, tiles.len()) == h).map_or(RECT::default(), |t| *t.1)
            }
            Hit::Again => self.again_rect(),
            Hit::Partner => if self.partner_blank.is_some() { self.partner_rect() } else { RECT::default() },
            _ => self.button(h),
        }
    }

    /// Under the message of a page that stopped working, if there is room.
    fn again_rect(&self) -> RECT {
        let p = self.page_rect();
        let r = rect((p.left + p.right - self.s(120)) / 2, self.message_middle(p) + self.s(48), self.s(120), self.s(36));
        let room = r.left >= p.left && r.bottom <= p.bottom;
        if self.again && self.blank.is_some() && self.panel.is_none() && self.logo.is_none() && room { r } else { RECT::default() }
    }

    /// Between the heading and the hint of a message.
    fn message_middle(&self, at: RECT) -> i32 {
        at.top + (at.bottom - at.top) * 2 / 5
    }

    /// How many apps fit in the sidebar. The others can only be reached through the button at its end.
    pub fn side_shown(&self) -> usize {
        self.side.len().min(((self.height - self.s(12)) / self.s(SIDE_ROW) - 1).max(0) as usize)
    }

    fn side_rect(&self, i: usize) -> RECT {
        rect(0, self.s(6) + i as i32 * self.s(SIDE_ROW), self.s(SIDE), self.s(SIDE_ROW))
    }

    /// The buttons above an app's page, counted from the right.
    fn header_button(&self, i: i32) -> RECT {
        let Some(p) = self.side_panel() else { return RECT::default() };
        let w = self.s(30).min((p.right - p.left - self.s(8)) / 3).max(0);
        rect(p.right - self.s(5) - (i + 1) * w, p.top + self.s(4), w, self.s(28))
    }

    pub fn vpn_anchor(&self) -> (i32, i32) {
        let r = self.button(Hit::Vpn);
        (r.right, r.bottom)
    }

    pub fn menu_anchor(&self) -> (i32, i32) {
        let r = self.button(Hit::Menu);
        (r.right, r.bottom)
    }

    fn field_rect(&self) -> RECT {
        let x = self.field_room().0;
        rect(x, self.s(self.strip() + 6), (self.addons_left() - self.s(8) - x).max(self.s(60)), self.s(34))
    }

    /// Where the text box goes: inside the search box of a new tab, or the rounded address field.
    pub fn edit_rect(&self) -> RECT {
        self.search_here().map_or(self.field_text(), |b| self.search_text(b))
    }

    /// The search box, while that is where the text box is.
    fn search_here(&self) -> Option<RECT> {
        self.new_tab().search.filter(|_| !self.typing_on_top)
    }

    fn field_text(&self) -> RECT {
        let f = self.field_rect();
        let warning = if self.insecure { self.s(22) } else { 0 };
        let buttons = if self.key_shows() { self.s(30) } else { 0 } + if self.pop_ups_show() { self.s(POP_UPS) } else { 0 } + self.offer_width();
        rect(f.left + self.s(14) + warning, f.top + self.s(8), (f.right - f.left - self.s(52) - warning - buttons).max(10), self.s(20))
    }

    fn search_text(&self, b: RECT) -> RECT {
        let left = self.engine_rect(b).right + self.s(10);
        rect(left, (b.top + b.bottom - self.s(20)) / 2, (b.right - self.s(18) - left).max(10), self.s(20))
    }

    /// The button at the left in the search box. A small box only has room for its glyphs.
    fn engine_rect(&self, b: RECT) -> RECT {
        let name = if self.engine.is_empty() || b.right - b.left < self.s(320) { 0 } else { measure(|c| c.width(&self.engine, self.fonts.text)).min(self.s(110)) + self.s(6) };
        rect(b.left + self.s(6), b.top + self.s(6), self.s(52) + name, b.bottom - b.top - self.s(12))
    }

    /// The strip of rows on an own page.
    fn list_rect(&self) -> RECT {
        if let Some((_, list)) = self.welcome() {
            return list;
        }
        let p = self.page_rect();
        let nav = self.nav_width();
        let w = (p.right - p.left - self.s(48) - nav).min(self.s(if nav > 0 { 760 } else { 900 })).max(0);
        let x = (p.left + p.right - w + nav) / 2;
        RECT { left: x, top: p.top + self.s(76), right: x + w, bottom: p.bottom }
    }

    pub fn welcoming(&self) -> bool {
        self.panel.as_ref().is_some_and(|p| p.title == WELCOME)
    }

    /// The logo and the rows of the welcome page. The logo only shows if all rows fit under it.
    fn welcome(&self) -> Option<(Option<RECT>, RECT)> {
        let (p, all) = (self.page_rect(), self.panel.as_ref().filter(|_| self.welcoming())?.rows.len() as i32);
        let (width, height) = (p.right - p.left, p.bottom - p.top);
        let below = self.s(76) + all * self.row() + self.row() / 2;
        let logo = crate::dust::fit(width, (height - below).min(self.s(330)) * 5 / 4, self.dpi);
        let high = logo.map_or(0, |l| l.1);
        let top = p.top + (height - below - high).max(0) * 2 / 5;
        let w = (width - self.s(48)).min(self.s(680)).max(0);
        let list = RECT { bottom: p.bottom, ..rect(p.left + (width - w) / 2, top + high + self.s(76), w, 0) };
        Some((logo.map(|(w, h)| rect(p.left + (width - w) / 2, top, w, h)), list))
    }

    /// The button that ends the welcome page, which has a row to itself.
    fn start_button(&self, row: RECT) -> RECT {
        let w = self.s(200).min(row.right - row.left);
        rect((row.left + row.right - w) / 2, row.top + self.s(14), w, self.s(36))
    }

    /// Moves the keyboard to another row of the welcome page, round from the last to the first.
    pub fn step(&mut self, by: i32) {
        let (row, l) = (self.row(), self.list_rect());
        let Some(p) = self.panel.as_mut().filter(|p| !p.rows.is_empty()) else { return };
        let all = p.rows.len() as i32;
        let i = self.chosen.map_or(if by > 0 { 0 } else { all - 1 }, |i| (i as i32 + by).rem_euclid(all));
        self.chosen = Some(i as usize);
        p.scroll = p.scroll.max((i + 1) * row - (l.bottom - l.top)).min(i * row);
        self.scroll_panel(0);
    }

    /// The row the keyboard is at, and where a menu for it opens.
    pub fn chosen_row(&self) -> Option<(usize, i32, i32)> {
        let i = self.chosen.filter(|_| self.welcoming())?;
        let (l, y) = (self.list_rect(), i as i32 * self.row() - self.panel.as_ref()?.scroll);
        Some((i, l.right - self.s(140), l.top + y + self.row() / 2 + self.s(14)))
    }

    /// The height of a row on an own page.
    fn row(&self) -> i32 {
        self.s(if self.panel.as_ref().is_some_and(|p| p.tall) { TALL_ROW } else { ROW })
    }

    fn removable(&self, i: usize) -> bool {
        self.panel.as_ref().and_then(|p| p.rows.get(i)).is_some_and(|r| r.control == Control::Remove && !r.heading)
    }

    fn has_more(&self, i: usize) -> bool {
        self.panel.as_ref().and_then(|p| p.rows.get(i)).is_some_and(|r| matches!(r.control, Control::More(_)))
    }

    /// The list of sections with the gap after it, if there is one and room for it.
    fn nav_width(&self) -> i32 {
        let p = self.page_rect();
        let there = self.panel.as_ref().is_some_and(|p| !p.sections.is_empty()) && p.right - p.left >= self.s(760);
        if there { self.s(NAV + NAV_GAP) } else { 0 }
    }

    /// Where the sections go. In a low window only some show, the present one always.
    fn section_rects(&self) -> Vec<RECT> {
        let (l, Some(p)) = (self.list_rect(), self.panel.as_ref().filter(|_| self.nav_width() > 0)) else { return vec![] };
        let fit = ((l.bottom - l.top) / self.s(NAV_ROW)).max(0) as usize;
        let first = (self.section() + 1).saturating_sub(fit);
        (0..p.sections.len()).map(|i| if i < first || i >= first + fit { RECT::default() } else {
            rect(l.left - self.nav_width(), l.top + (i - first) as i32 * self.s(NAV_ROW), self.s(NAV), self.s(NAV_ROW - 4))
        }).collect()
    }

    /// How far down in the list the heading of a section is.
    fn section_top(&self, i: usize) -> Option<i32> {
        let p = self.panel.as_ref()?;
        let title = p.sections.get(i)?.1;
        p.rows.iter().position(|r| r.heading && r.title == title).map(|at| at as i32 * self.row())
    }

    /// The section whose heading was the last to be scrolled past.
    fn section(&self) -> usize {
        let Some(p) = &self.panel else { return 0 };
        let tops = (0..p.sections.len()).filter_map(|i| Some((self.section_top(i)?, i)));
        let tops: Vec<_> = tops.collect();
        tops.iter().filter(|t| t.0 <= p.scroll).max().or(tops.iter().min()).map_or(0, |t| t.1)
    }

    /// Scrolls the settings to a section.
    pub fn show_section(&mut self, i: usize) {
        let most = self.most_scroll();
        if let (Some(y), Some(p)) = (self.section_top(i), &mut self.panel) {
            p.scroll = y.min(most);
        }
    }

    fn find_field(&self) -> RECT {
        let l = self.list_rect();
        let w = self.s(300).min((l.right - l.left) / 2);
        rect(l.right - w, self.page_rect().top + self.s(24), w, self.s(34))
    }

    /// Where the search box of an own page goes.
    pub fn find_rect(&self) -> RECT {
        let f = self.find_field();
        rect(f.left + self.s(14), f.top + self.s(8), (f.right - f.left - self.s(28)).max(10), self.s(20))
    }

    /// How far an own page can be scrolled. The heading of the last section can always get to the top.
    fn most_scroll(&self) -> i32 {
        let (l, row, Some(p)) = (self.list_rect(), self.row(), &self.panel) else { return 0 };
        let last = if self.nav_width() > 0 { (0..p.sections.len()).filter_map(|i| self.section_top(i)).max() } else { None };
        (p.rows.len() as i32 * row + row / 2 - (l.bottom - l.top)).max(last.unwrap_or(0))
    }

    pub fn scroll_panel(&mut self, by: i32) {
        let (row, most) = (self.row(), self.most_scroll());
        if let Some(p) = &mut self.panel {
            p.scroll = (p.scroll + by * row).clamp(0, most);
        }
    }

    /// Rows that fit on an own page.
    pub fn page_rows(&self) -> i32 {
        let l = self.list_rect();
        ((l.bottom - l.top) / self.row() - 1).max(1)
    }

    pub fn drop_down_rect(&self, rows: usize) -> RECT {
        let f = self.search_here().unwrap_or(self.field_rect());
        rect(f.left, f.bottom + self.s(4), f.right - f.left, rows as i32 * self.s(ROW) + self.s(12))
    }

    pub fn drop_down_row(&self, y: i32, rows: usize) -> Option<usize> {
        let i = (y - self.s(6)).div_euclid(self.s(ROW));
        (i >= 0 && (i as usize) < rows).then_some(i as usize)
    }

    fn hit_panel(&self, x: i32, y: i32) -> Hit {
        let (l, Some(p)) = (self.list_rect(), &self.panel) else { return Hit::None };
        if let Some(i) = self.section_rects().iter().position(|r| x >= r.left && x < r.right && y >= r.top && y < r.bottom) {
            return Hit::Section(i);
        }
        if x < l.left || x >= l.right || y < l.top || y >= l.bottom {
            return Hit::None;
        }
        let i = ((y - l.top + p.scroll) / self.row()) as usize;
        match p.rows.get(i) {
            Some(r) if r.title.is_empty() && self.welcoming() => {
                let b = self.start_button(rect(l.left, l.top + i as i32 * self.row() - p.scroll, l.right - l.left, self.row()));
                if x >= b.left && x < b.right && y >= b.top && y < b.bottom { Hit::Row(i) } else { Hit::None }
            }
            Some(r) if !r.heading => if r.control == Control::Remove && x >= l.right - self.s(36) { Hit::Remove(i) }
                else if matches!(r.control, Control::More(_)) && x >= l.right - self.s(52) { Hit::RowMenu(i) } else { Hit::Row(i) },
            _ => Hit::None,
        }
    }

    pub fn hit(&self, x: i32, y: i32) -> Hit {
        let inside = |r: RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
        let first = |hits: &[Hit]| hits.iter().copied().find(|h| inside(self.hit_rect(*h))).unwrap_or(Hit::None);
        if x < self.side_width() {
            return (0..self.side_shown()).find(|i| inside(self.side_rect(*i))).map_or(first(&[Hit::SideAdd]), Hit::Side);
        }
        if y >= self.chrome_height() {
            if inside(self.column()) {
                return self.hit_tabs(inside);
            }
            if self.side_panel().is_some_and(inside) {
                return first(&[Hit::PanelClose, Hit::PanelOut, Hit::PanelReload]);
            }
            if inside(self.hit_rect(Hit::Partner)) {
                return Hit::Partner;
            }
            return if self.panel.is_some() { self.hit_panel(x, y) } else {
                match first(&[Hit::Again, Hit::Engine, Hit::SearchBox]) { Hit::None => self.hit_dials(inside), h => h }
            };
        }
        if y >= self.s(self.strip() + BAR) {
            return self.hit_marks(inside);
        }
        if let Some(i) = (0..self.pinned_shown()).find(|i| inside(self.button(Hit::Addon(*i)))) {
            return Hit::Addon(i);
        }
        match first(&[Hit::Back, Hit::Forward, Hit::Reload, Hit::Star, Hit::Key, Hit::PopUps, Hit::Offer, Hit::Addons, Hit::Vpn, Hit::Shield, Hit::Menu, Hit::Field]) {
            Hit::None if !self.vertical => self.hit_tabs(inside),
            h => h,
        }
    }

    fn hit_tabs(&self, inside: impl Fn(RECT) -> bool) -> Hit {
        let t = self.tab_rects();
        let find = |rects: &[RECT]| rects.iter().position(|r| inside(*r));
        if inside(t.plus) {
            Hit::Plus
        } else if inside(t.workspace) {
            Hit::Workspace
        } else if let Some(i) = find(&t.groups) {
            Hit::Group(i)
        } else {
            find(&t.tabs).map_or(Hit::None, |i| if self.close_rect(i, t.tabs[i]).is_some_and(inside) { Hit::Close(i) } else { Hit::Tab(i) })
        }
    }

    fn hit_dials(&self, inside: impl Fn(RECT) -> bool) -> Hit {
        let tiles = self.new_tab().tiles;
        tiles.iter().position(|r| inside(*r)).map_or(Hit::None, |i| self.dial_hit(i, tiles.len()))
    }

    /// The last tile is the one to add another.
    fn dial_hit(&self, i: usize, tiles: usize) -> Hit {
        if self.dial_add && i + 1 == tiles { Hit::DialAdd } else { Hit::Dial(i) }
    }

    /// Where the animated logo goes. None if there is no new tab, or no room.
    pub fn logo_rect(&self) -> Option<RECT> {
        self.welcome().map_or_else(|| self.new_tab().logo, |w| w.0)
    }

    /// How many entries of the speed dial fit. The others are in the menu of its last tile.
    pub fn dials_shown(&self) -> usize {
        self.new_tab().tiles.len().saturating_sub(self.dial_add as usize)
    }

    fn new_tab(&self) -> NewTab {
        let mut n = NewTab { logo: None, heading: None, hint: None, search: None, tiles: vec![] };
        let Some((_, private)) = self.logo.filter(|_| self.panel.is_none()) else { return n };
        let (p, all) = (self.page_rect(), self.dials.len() + self.dial_add as usize);
        let (width, height) = (p.right - p.left, p.bottom - p.top);
        let (tw, th, gap) = (self.s(TILE.0), self.s(TILE.1), self.s(TILE_GAP));
        let fit = (((width - self.s(32) + gap) / (tw + gap)).clamp(0, 8)) as usize;
        let most = if fit == 0 { 0 } else { all.div_ceil(fit).min(2) as i32 };
        let tall = |rows: i32| if rows == 0 { 0 } else { rows * th + (rows - 1) * gap };
        // Without the search box there is a line about the address field instead.
        let across = (width - self.s(32)).min(self.s(SEARCH_BOX.2));
        let boxed = across >= self.s(SEARCH_BOX.1) && height >= self.s(SEARCH_BOX.0 + 16);
        let lines = if private || !boxed { self.s(68) } else { 0 };
        let below = if boxed { self.s(SEARCH_BOX.0) } else { 0 };
        // The space from the bottom of the text to the end of the tiles.
        let rest = |rows| below + tall(rows) + if boxed && rows > 0 { self.s(24) } else { 0 };
        // The most rows that leave room for the logo. Then without the logo, and at last without the text.
        let least = most.min(1);
        let logo = |rows| {
            let free = height - lines - rest(rows) - self.s(24);
            Some((rows, crate::dust::fit(width, if all == 0 { free } else { free * 5 / 4 }, self.dpi)?))
        };
        let least_bare = if boxed { 0 } else { 1 };
        let bare = |lines: i32| (least_bare..=most).rev().map(move |rows| (rows, lines)).find(|r| rest(r.0) + r.1 + self.s(16) <= height);
        let (rows, lines, logo) = match (least..=most).rev().find_map(logo) {
            Some((rows, size)) => (rows, lines, Some(size)),
            None => match bare(lines).or_else(|| bare(0)) {
                Some((rows, lines)) => (rows, lines, None),
                None => return n,
            },
        };
        let mut y = p.top + (height - logo.map_or(0, |l| l.1) - lines - rest(rows)) * 2 / 5;
        if let Some((w, h)) = logo {
            // The moving picture must not cover anything else.
            n.logo = Some(rect(p.left + (width - w) / 2, y, w, h));
            y += h;
        }
        if lines > 0 {
            (n.heading, n.hint) = (Some(y), Some(y + self.s(28)));
            y += lines;
        }
        if boxed {
            n.search = Some(rect(p.left + (width - across) / 2, y, across, below));
            y += below + self.s(24);
        }
        if rows == 0 {
            return n;
        }
        // Two rows are about as long as each other, rather than one full and one nearly empty.
        let count = all.min(fit * rows as usize);
        let across = count.div_ceil(rows as usize);
        let left = p.left + (width - (across as i32 * (tw + gap) - gap)) / 2;
        n.tiles = (0..count).map(|i| rect(left + (i % across) as i32 * (tw + gap), y + (i / across) as i32 * (th + gap), tw, th)).collect();
        n
    }

    /// Draws everything but the pages. Each part is a picture of its own, so that nothing is drawn over a page.
    pub fn paint(&self, target: HDC) {
        let (side, top) = (self.side_width(), self.chrome_height());
        buffered(target, rect(side, 0, self.width - side, top), |c, r| {
            c.fill(r, bg());
            if !self.vertical {
                self.paint_tabs(c);
            }
            self.paint_bar(c);
            if !self.marks.is_empty() {
                self.paint_marks(c);
            }
        });
        buffered(target, rect(0, 0, side, self.height), |c, r| self.paint_side(c, r));
        buffered(target, self.column(), |c, r| {
            c.fill(r, bg());
            c.fill(RECT { left: r.right - self.s(1), ..r }, surface());
            self.paint_tabs(c);
        });
        if let Some(p) = self.side_panel() {
            let page = self.side_page_rect();
            buffered(target, RECT { bottom: page.top, ..p }, |c, r| self.paint_header(c, r));
            buffered(target, RECT { left: page.right, top: page.top, ..p }, |c, r| c.fill(r, surface()));
            if let Some(hint) = &self.side_blank {
                buffered(target, page, |c, r| self.paint_message(c, r, "", self.fonts.title, hint));
            }
        }
        if let Some([a, b]) = self.halves() {
            let (all, active) = (self.pages(), self.page_rect());
            buffered(target, RECT { bottom: a.top, ..all }, |c, r| {
                c.fill(r, surface());
                c.fill(RECT { left: active.left, right: active.right, ..r }, accent());
            });
            buffered(target, RECT { left: a.right, right: b.left, ..a }, |c, r| c.fill(r, surface()));
            if let Some((title, hint)) = &self.partner_blank {
                buffered(target, self.partner_rect(), |c, r| self.paint_message(c, r, title, self.fonts.title, hint));
            }
        }
        if self.blank.is_some() {
            buffered(target, self.page_rect(), |c, r| self.paint_page(c, r));
        }
    }

    fn paint_message(&self, c: &Canvas, at: RECT, title: &str, font: HFONT, hint: &str) {
        c.fill(at, bg());
        let mid = self.message_middle(at);
        let line = |y, height| RECT { top: y, bottom: y + self.s(height), ..at };
        c.text(title, line(mid - self.s(50), 50), font, text(), DT_CENTER | DT_END_ELLIPSIS);
        c.text(hint, line(mid + self.s(8), 24), self.fonts.field, dim(), DT_CENTER | DT_END_ELLIPSIS);
    }

    /// The active tab when it has no page: an own page, a new tab, or a message.
    fn paint_page(&self, c: &Canvas, page: RECT) {
        c.fill(page, bg());
        if let Some(p) = &self.panel {
            return self.paint_panel(c, p);
        }
        let Some((title, hint)) = &self.blank else { return };
        let line = |y, height| RECT { top: y, bottom: y + self.s(height), ..page };
        let centred = DT_CENTER | DT_END_ELLIPSIS;
        let n = self.new_tab();
        if n.logo.is_none() && n.search.is_none() && n.tiles.is_empty() {
            let narrow = self.again && page.right - page.left < self.s(480);
            self.paint_message(c, page, title, if narrow { self.fonts.title } else { self.fonts.big }, hint);
            let b = self.again_rect();
            if b.right > b.left {
                c.round(b, self.s(10), if self.hover == Hit::Again { hover() } else { surface() });
                c.text("Reload", b, self.fonts.bold, accent(), DT_CENTER);
            }
            return;
        }
        if n.logo.is_some() {
            c.logo();
        }
        let private = self.logo.is_some_and(|l| l.1);
        if let Some(y) = n.heading {
            c.text(title, line(y, 26), if n.logo.is_some() { self.fonts.field } else { self.fonts.title }, if private { PRIVATE } else { text() }, centred);
        }
        if let Some(y) = n.hint {
            c.text(hint, RECT { left: page.left + self.s(12), right: page.right - self.s(12), ..line(y, 24) }, self.fonts.field, dim(), centred);
        }
        if let Some(b) = n.search {
            self.paint_search(c, b);
        }
        for (i, r) in n.tiles.iter().enumerate() {
            let hit = self.dial_hit(i, n.tiles.len());
            let lit = self.hover == hit;
            if lit {
                c.round(*r, self.s(12), surface());
            }
            let square = rect((r.left + r.right - self.s(52)) / 2, r.top + self.s(9), self.s(52), self.s(52));
            c.round(square, self.s(14), if lit { hover() } else { surface() });
            let (title, color) = match self.dials.get(i).filter(|_| hit != Hit::DialAdd) {
                Some(d) => {
                    match &d.icon {
                        Some(icon) => c.image(icon, middle(square, self.s(32))),
                        None => c.text(&initials(&d.title), square, self.fonts.title, accent(), DT_CENTER),
                    }
                    (d.title.as_str(), if lit { text() } else { dim() })
                }
                None => {
                    c.text("\u{E710}", square, self.fonts.icon, if lit { accent() } else { dim() }, DT_CENTER);
                    ("Add", if lit { text() } else { dim() })
                }
            };
            let below = RECT { left: r.left + self.s(6), right: r.right - self.s(6), top: square.bottom + self.s(4), bottom: r.bottom - self.s(5) };
            c.text(title, below, self.fonts.text, color, centred);
        }
    }

    fn paint_search(&self, c: &Canvas, b: RECT) {
        let line = self.s(1).max(1);
        c.round(b, self.s(16), mix(faint(), dim(), 40));
        c.round(RECT { left: b.left + line, top: b.top + line, right: b.right - line, bottom: b.bottom - line }, self.s(16) - line, field());
        let (e, lit) = (self.engine_rect(b), self.hover == Hit::Engine);
        c.round(e, self.s(11), if lit { hover() } else { surface() });
        c.text(SEARCH, rect(e.left + self.s(8), e.top, self.s(18), e.bottom - e.top), self.fonts.icon, accent(), DT_CENTER);
        let arrow = e.right - self.s(20);
        c.text(&self.engine, RECT { left: e.left + self.s(32), right: arrow, ..e }, self.fonts.text, text(), DT_END_ELLIPSIS);
        c.text("\u{E70D}", RECT { left: arrow, right: e.right - self.s(6), ..e }, self.fonts.small, dim(), DT_CENTER);
        // In full screen there is no text box anywhere.
        if self.typing_on_top || self.fullscreen {
            c.text(PLACEHOLDER, self.search_text(b), self.fonts.field, dim(), DT_END_ELLIPSIS);
        }
    }

    fn paint_side(&self, c: &Canvas, all: RECT) {
        c.fill(all, bg());
        c.fill(RECT { left: all.right - self.s(1), ..all }, surface());
        let shown = self.side_shown();
        for (i, a) in self.side.iter().take(shown).enumerate() {
            let r = self.side_rect(i);
            let tile = middle(r, self.s(36));
            let lit = self.hover == Hit::Side(i);
            if a.open || lit {
                c.round(tile, self.s(10), if lit { hover() } else { surface() });
            }
            if a.open {
                // Half of it is beyond the edge, so it is round on one side only.
                c.round(rect(-self.s(3), r.top + self.s(10), self.s(7), self.s(SIDE_ROW - 20)), self.s(3), accent());
            }
            match &a.icon {
                Some(icon) => c.image(icon, middle(r, self.s(22))),
                None => {
                    let square = middle(r, self.s(26));
                    c.round(square, self.s(8), a.color);
                    if a.glyph.is_empty() {
                        c.text(&initials(&a.name), square, self.fonts.bold, ink(a.color), DT_CENTER);
                    } else {
                        c.text(a.glyph, square, self.fonts.icon, ink(a.color), DT_CENTER);
                    }
                }
            }
            // In a ring of the background, to stand out from the icon.
            let back = if lit { hover() } else if a.open { surface() } else { bg() };
            let corner = (tile.right - self.s(6), tile.bottom - self.s(6));
            let dot = |size: i32, color| c.round(rect(corner.0 - size / 2, corner.1 - size / 2, size + 1, size + 1), size / 2, color);
            if a.playing {
                // Three bars of sound. A loudspeaker would be too small to recognise.
                dot(self.s(18), back);
                for (n, high) in [5, 10, 7].into_iter().enumerate() {
                    c.fill(rect(corner.0 - self.s(5) + n as i32 * self.s(4), corner.1 + self.s(5) - self.s(high), self.s(2), self.s(high)), accent());
                }
            } else if a.live {
                dot(self.s(12), back);
                dot(self.s(8), GOOD);
            }
        }
        let r = self.side_rect(shown);
        if self.hover == Hit::SideAdd {
            c.round(middle(r, self.s(36)), self.s(10), hover());
        }
        c.text("\u{E710}", r, self.fonts.icon, if self.hover == Hit::SideAdd { text() } else { dim() }, DT_CENTER);
    }

    /// The name and the buttons above an app's page.
    fn paint_header(&self, c: &Canvas, r: RECT) {
        c.fill(r, bg());
        c.fill(RECT { left: r.right - self.s(1), ..r }, surface());
        let name = self.side_open.as_deref().unwrap_or("");
        let right = self.header_button(2).left - self.s(4);
        c.text(name, RECT { left: r.left + self.s(14), right, ..r }, self.fonts.bold, text(), DT_END_ELLIPSIS);
        for (h, glyph) in [(Hit::PanelReload, "\u{E72C}"), (Hit::PanelOut, "\u{E8A7}"), (Hit::PanelClose, "\u{E8BB}")] {
            let (b, lit) = (self.hit_rect(h), self.hover == h);
            if lit {
                c.round(b, self.s(7), hover());
            }
            c.text(glyph, b, self.fonts.small, if lit { text() } else { dim() }, DT_CENTER);
        }
    }

    pub fn paint_drop_down(&self, target: HDC, d: &DropDown) {
        let r = self.drop_down_rect(d.rows.len());
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        buffered(target, rect(0, 0, w, h), |c, r| {
            c.fill(r, surface());
            for (i, row) in d.rows.iter().enumerate() {
                let at = rect(self.s(6), self.s(6) + i as i32 * self.s(ROW), w - self.s(12), self.s(ROW));
                self.paint_row(c, row, at, d.selected == Some(i), false);
            }
        });
    }

    /// Where the downloads are shown: at the top right of the page.
    pub fn fly_rect(&self, f: &Fly) -> RECT {
        let page = self.page_rect();
        let w = self.s(FLY).min(page.right - page.left - self.s(16)).max(self.s(200));
        let h = f.rows.len().max(f.list as usize) as i32 * self.s(FLY_ROW) + self.s(12) + if f.list { self.s(FLY_FOOT) } else { 0 };
        rect((page.right - self.s(20) - w).max(page.left), page.top + self.s(8), w, h)
    }

    fn fly_row(&self, f: &Fly, i: usize) -> RECT {
        let r = self.fly_rect(f);
        rect(self.s(6), self.s(6) + i as i32 * self.s(FLY_ROW), r.right - r.left - self.s(12), self.s(FLY_ROW))
    }

    fn fly_buttons(&self, f: &Fly, i: usize) -> Vec<(FlyDo, RECT)> {
        let (r, asks) = (self.fly_row(f, i), f.rows[i].asks);
        let mut right = r.right - self.s(6);
        let mut found: Vec<_> = f.rows[i].buttons.iter().rev().map(|&b| {
            let w = self.s(if asks { if b == FlyDo::Keep { 54 } else { 70 } } else { 30 });
            right -= w + self.s(if asks { 6 } else { 2 });
            (b, rect(right + self.s(if asks { 6 } else { 2 }), r.top + (r.bottom - r.top - self.s(30)) / 2, w, self.s(30)))
        }).collect();
        found.reverse();
        found
    }

    fn fly_foot(&self, f: &Fly) -> [(FlyDo, RECT); 2] {
        let r = self.fly_rect(f);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let y = h - self.s(FLY_FOOT) - self.s(2);
        [(FlyDo::Shut, rect(w - self.s(42), y + self.s(4), self.s(30), self.s(30))), (FlyDo::All, rect(self.s(6), y + self.s(4), w - self.s(54), self.s(30)))]
    }

    pub fn fly_hit(&self, f: &Fly, x: i32, y: i32) -> Option<(usize, FlyDo)> {
        let inside = |r: &RECT| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
        if let Some((d, _)) = self.fly_foot(f).iter().find(|(_, r)| f.list && inside(r)) {
            return Some((0, *d));
        }
        let i = (0..f.rows.len()).find(|&i| inside(&self.fly_row(f, i)))?;
        let button = self.fly_buttons(f, i).into_iter().find(|(_, r)| inside(r)).map(|b| b.0);
        button.or((f.rows[i].tone == Tone::Link).then_some(FlyDo::Open)).map(|d| (i, d))
    }

    /// Around what the keyboard is at. What it surrounds is drawn over it.
    fn fly_ring(&self, c: &Canvas, r: RECT) {
        c.round(RECT { left: r.left - self.s(2), top: r.top - self.s(2), right: r.right + self.s(2), bottom: r.bottom + self.s(2) }, self.s(10), accent());
        c.round(r, self.s(8), surface());
    }

    /// `room`: how wide it can be at most.
    pub fn ask_layout(&self, a: &Asking, room: i32) -> AskLayout {
        let (pad, width) = (self.s(16), self.s(420).min(room).max(self.s(336)));
        let mut r = rect(0, 0, width - 2 * pad, 0);
        if !a.text.is_empty() {
            let mut wide: Vec<u16> = a.text.encode_utf16().collect();
            unsafe {
                let dc = CreateCompatibleDC(None);
                let old = SelectObject(dc, self.fonts.field.into());
                DrawTextW(dc, &mut wide, &mut r, DT_CALCRECT | DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX);
                SelectObject(dc, old);
                let _ = DeleteDC(dc);
            }
        }
        let text = rect(pad, self.s(46), width - 2 * pad, r.bottom.min(self.s(320)));
        let mut y = text.bottom + self.s(14);
        let field = if a.field { rect(pad + self.s(10), y + self.s(7), width - 2 * pad - self.s(20), self.s(20)) } else { RECT::default() };
        if a.field {
            y += self.s(34 + 14);
        }
        // From the right: no, yes. What stops them all is on the left.
        let (w, h) = (self.s(88), self.s(32));
        let sure = a.buttons.iter().filter(|b| b.0 != Reply::Never).count() as i32;
        let buttons = a.buttons.iter().enumerate().map(|(i, b)| if b.0 == Reply::Never { rect(pad, y, self.s(104), h) } else {
            rect(width - pad - (sure - i as i32) * w - (sure - 1 - i as i32) * self.s(8), y, w, h)
        }).collect();
        AskLayout { size: (width, y + h + pad), text, field, buttons }
    }

    pub fn paint_ask(&self, target: HDC, a: &Asking, all: RECT) {
        let l = self.ask_layout(a, all.right);
        buffered(target, all, |c, all| {
            c.fill(all, surface());
            c.text(&a.title, rect(l.text.left, self.s(14), l.text.right - l.text.left, self.s(24)), self.fonts.bold, text(), DT_PATH_ELLIPSIS);
            c.lines(&a.text, l.text, self.fonts.field, text());
            if a.field {
                let f = l.field;
                c.round(RECT { left: f.left - self.s(10), top: f.top - self.s(7), right: f.right + self.s(10), bottom: f.bottom + self.s(7) }, self.s(8), field());
            }
            for (i, ((_, name), r)) in a.buttons.iter().zip(l.buttons).enumerate() {
                if a.chosen == i {
                    self.fly_ring(c, r);
                }
                c.round(r, self.s(8), if a.hover == Some(i) { mix(hover(), text(), 20) } else { hover() });
                c.text(name, r, self.fonts.text, text(), DT_CENTER);
            }
        });
    }

    pub fn paint_fly(&self, target: HDC, f: &Fly) {
        let r = self.fly_rect(f);
        buffered(target, rect(0, 0, r.right - r.left, r.bottom - r.top), |c, all| {
            c.fill(all, surface());
            for (i, row) in f.rows.iter().enumerate() {
                let at = self.fly_row(f, i);
                if f.hover == Some((i, FlyDo::Open)) {
                    c.round(at, self.s(8), hover());
                }
                if f.chosen == Some((row.n, FlyDo::Open)) {
                    self.fly_ring(c, at);
                }
                let color = match row.tone { Tone::Plain => dim(), Tone::Warn => WARN, Tone::Bad => BAD, Tone::Link => accent() };
                let glyph = match row.tone { Tone::Plain => "\u{E896}", Tone::Warn => "\u{E7BA}", Tone::Bad => "\u{E783}", Tone::Link => "\u{E8A5}" };
                c.text(glyph, rect(at.left + self.s(8), at.top, self.s(24), at.bottom - at.top), self.fonts.icon, color, DT_CENTER);
                let buttons = self.fly_buttons(f, i);
                let (left, right) = (at.left + self.s(40), buttons.first().map_or(at.right, |b| b.1.left) - self.s(8));
                c.text(&row.name, RECT { left, right, top: at.top + self.s(7), bottom: at.top + self.s(27) }, self.fonts.field, text(), DT_PATH_ELLIPSIS);
                c.text(&row.status, RECT { left, right, top: at.top + self.s(26), bottom: at.top + self.s(44) }, self.fonts.text, color, DT_END_ELLIPSIS);
                if let Some(part) = row.part {
                    let bar = rect(left, at.bottom - self.s(6), right - left, self.s(3));
                    c.fill(bar, hover());
                    c.fill(RECT { right: bar.left + (bar.right - bar.left) * part / 100, ..bar }, accent());
                }
                for (b, r) in buttons {
                    let lit = f.hover == Some((i, b));
                    if f.chosen == Some((row.n, b)) {
                        self.fly_ring(c, r);
                    }
                    if row.asks {
                        c.round(r, self.s(8), if lit { mix(hover(), text(), 20) } else { hover() });
                        c.text(if b == FlyDo::Keep { "Keep" } else { "Remove" }, r, self.fonts.text, text(), DT_CENTER);
                        continue;
                    }
                    if lit {
                        c.round(r, self.s(8), hover());
                    }
                    c.text(match b { FlyDo::Folder => "\u{E838}", FlyDo::Again => "\u{E72C}", FlyDo::Pause => "\u{E769}", FlyDo::Resume => "\u{E768}", _ => "\u{E711}" }, r, self.fonts.small, if lit { text() } else { dim() }, DT_CENTER);
                }
            }
            if f.list {
                if f.rows.is_empty() {
                    c.text("No downloads since Drakonyx started", rect(0, self.s(6), all.right, self.s(FLY_ROW)), self.fonts.text, dim(), DT_CENTER);
                }
                for (b, r) in self.fly_foot(f) {
                    let lit = f.hover == Some((0, b));
                    if f.chosen == Some((0, b)) {
                        self.fly_ring(c, r);
                    }
                    if lit {
                        c.round(r, self.s(8), hover());
                    }
                    let color = if lit { text() } else { dim() };
                    if b == FlyDo::All {
                        c.text("Open downloads folder", RECT { left: r.left + self.s(10), ..r }, self.fonts.text, color, DT_END_ELLIPSIS);
                    } else {
                        c.text("\u{E711}", r, self.fonts.small, color, DT_CENTER);
                    }
                }
            }
        });
    }

    fn paint_panel(&self, c: &Canvas, p: &Panel) {
        let (l, row) = (self.list_rect(), self.row());
        let y = |i: usize| l.top + i as i32 * row - p.scroll;
        if p.tall {
            // The rows between two headings lie on a card.
            let mut from = 0;
            for rows in p.rows.split(|r| r.heading || r.title.is_empty()) {
                let r = RECT { top: y(from).max(l.top - row), bottom: y(from + rows.len()).min(l.bottom + row), ..l };
                if r.bottom > r.top {
                    c.round(r, self.s(12), surface());
                }
                from += rows.len() + 1;
            }
        }
        for (i, r) in p.rows.iter().enumerate() {
            let y = y(i);
            if y + row <= l.top || y >= l.bottom {
                continue;
            }
            let at = rect(l.left, y, l.right - l.left, row);
            let hovered = matches!(self.hover, Hit::Row(n) | Hit::Remove(n) | Hit::RowMenu(n) if n == i);
            if !p.tall {
                self.paint_row(c, r, at, hovered, true);
                continue;
            }
            let chosen = self.chosen == Some(i) && self.welcoming();
            if r.title.is_empty() {
                self.paint_start(c, r, at, hovered, chosen);
                continue;
            }
            if chosen {
                let ring = |edge| RECT { left: at.left + edge, top: at.top + edge, right: at.right - edge, bottom: at.bottom - edge };
                c.round(ring(self.s(4)), self.s(9), accent());
                c.round(ring(self.s(4) + self.s(2)), self.s(7), surface());
            }
            self.paint_tall_row(c, r, at, hovered && !chosen);
            if !r.heading && p.rows.get(i + 1).is_some_and(|n| !n.heading && !n.title.is_empty()) {
                c.fill(rect(l.left + self.s(16), at.bottom - self.s(1), l.right - l.left - self.s(32), self.s(1)), mix(surface(), hover(), 60));
            }
        }
        // Drawn after the rows, to cover the one that is partly scrolled out.
        let page = self.page_rect();
        c.fill(RECT { bottom: l.top, ..page }, bg());
        if let Some((logo, _)) = self.welcome() {
            if logo.is_some() {
                c.logo();
            }
            let line = |up, height| RECT { left: l.left, right: l.right, ..rect(0, l.top - self.s(up), 0, self.s(height)) };
            c.text(p.title, line(68, 30), self.fonts.title, text(), DT_CENTER | DT_END_ELLIPSIS);
            c.text(WELCOME_HINT, line(36, 22), self.fonts.field, dim(), DT_CENTER | DT_END_ELLIPSIS);
        } else {
            let f = self.find_field();
            c.text(p.title, RECT { left: l.left - self.nav_width(), right: f.left - self.s(8), ..f }, self.fonts.title, text(), DT_LEFT);
            c.round(f, self.s(10), surface());
        }
        let now = self.section();
        for (i, (r, (glyph, title))) in self.section_rects().into_iter().zip(&p.sections).enumerate().filter(|(_, (r, _))| r.right > r.left) {
            let there = self.section_top(i).is_some();
            let (now, lit) = (there && i == now, there && self.hover == Hit::Section(i));
            if now || lit {
                c.round(r, self.s(10), if now { surface() } else { tint() });
            }
            let color = if now || lit { text() } else if there { dim() } else { faint() };
            c.text(glyph, rect(r.left + self.s(12), r.top, self.s(20), r.bottom - r.top), self.fonts.icon, if now { accent() } else { color }, DT_CENTER);
            c.text(title, RECT { left: r.left + self.s(42), right: r.right - self.s(8), ..r }, self.fonts.field, color, DT_END_ELLIPSIS);
        }
        if p.rows.is_empty() {
            let across = if self.nav_width() > 0 { l } else { page };
            c.text(p.empty, RECT { left: across.left, right: across.right, ..rect(0, l.top + self.s(60), 0, self.s(24)) }, self.fonts.field, dim(), DT_CENTER | DT_END_ELLIPSIS);
        }
        let (view, most) = (l.bottom - l.top, self.most_scroll());
        if most > 0 {
            let size = (view as i64 * view as i64 / (view + most) as i64).max(self.s(30) as i64) as i32;
            let y = l.top + ((view - size) as i64 * p.scroll as i64 / most as i64) as i32;
            c.round(rect(page.right - self.s(10), y, self.s(6), size), self.s(3), hover());
        }
    }

    /// A row of the settings, with its detail under the title.
    fn paint_tall_row(&self, c: &Canvas, r: &Row, at: RECT, lit: bool) {
        if r.heading {
            return c.text(&r.title, RECT { left: at.left + self.s(4), top: at.top + self.s(16), ..at }, self.fonts.field, text(), DT_END_ELLIPSIS);
        }
        if lit {
            let edge = self.s(4);
            c.round(RECT { left: at.left + edge, top: at.top + edge, right: at.right - edge, bottom: at.bottom - edge }, self.s(9), mix(surface(), hover(), 45));
        }
        let mut left = at.left + self.s(16);
        if r.icon.is_some() || !r.glyph.is_empty() {
            self.icon(c, r.icon.as_ref(), r.glyph, rect(left - self.s(2), at.top, self.s(24), at.bottom - at.top), dim());
            left += self.s(36);
        }
        let right = self.paint_control(c, r, at, lit);
        let right = self.paint_note(c, r, at, right);
        let mid = (at.top + at.bottom) / 2;
        let title = if r.detail.is_empty() { at } else { RECT { top: mid - self.s(20), bottom: mid, ..at } };
        c.text(&r.title, RECT { left, right, ..title }, self.fonts.field, text(), DT_END_ELLIPSIS);
        c.text(&r.detail, RECT { left, right, top: mid + self.s(1), bottom: mid + self.s(19) }, self.fonts.text, dim(), DT_END_ELLIPSIS);
    }

    fn paint_start(&self, c: &Canvas, r: &Row, at: RECT, lit: bool, chosen: bool) {
        let b = self.start_button(at);
        if chosen {
            let ring = |by| RECT { left: b.left - by, top: b.top - by, right: b.right + by, bottom: b.bottom + by };
            c.round(ring(self.s(4)), self.s(16), text());
            c.round(ring(self.s(2)), self.s(14), bg());
        }
        c.round(b, self.s(12), if lit { mix(accent(), text(), 15) } else { accent() });
        let Control::Button(label) = &r.control else { return };
        c.text(label, b, self.fonts.field, ink(accent()), DT_CENTER);
    }

    /// Draws what is at the right end of a row, and returns where the room for text ends.
    fn paint_control(&self, c: &Canvas, r: &Row, at: RECT, lit: bool) -> i32 {
        let (edge, mid) = (at.right - self.s(16), (at.top + at.bottom) / 2);
        // A long value leaves more than half of the row to the title.
        let width = |s: &str, around| (c.width(s, self.fonts.text) + self.s(around)).min((at.right - at.left) * 2 / 5);
        let height = self.s(28);
        let left = match &r.control {
            Control::Remove => {
                let x = RECT { left: at.right - self.s(36), right: at.right - self.s(4), ..at };
                if lit {
                    let over = matches!(self.hover, Hit::Remove(_));
                    c.text("\u{E8BB}", x, self.fonts.small, if over { accent() } else { dim() }, DT_CENTER);
                }
                return x.left;
            }
            Control::Switch(on) | Control::More(on) => {
                let mut edge = edge;
                if let Control::More(_) = r.control {
                    let b = rect(edge - self.s(28), mid - height / 2, self.s(28), height);
                    let over = lit && matches!(self.hover, Hit::RowMenu(_));
                    if over {
                        c.round(b, self.s(8), hover());
                    }
                    c.text("\u{E712}", b, self.fonts.icon, if over { text() } else { dim() }, DT_CENTER);
                    edge = b.left - self.s(10);
                }
                let (w, h, gap) = (self.s(38), self.s(20), self.s(3));
                let track = rect(edge - w, mid - h / 2, w, h);
                c.round(track, h / 2 - 1, if *on { accent() } else { faint() });
                let knob = h - 2 * gap;
                let x = if *on { track.right - gap - knob } else { track.left + gap };
                c.round(rect(x, track.top + gap, knob, knob), knob / 2 - 1, if *on { ink(accent()) } else { 0xffffff });
                track.left
            }
            Control::Choice(value) => {
                let b = rect(edge - width(value, 38), mid - height / 2, width(value, 38), height);
                c.round(b, self.s(8), bg());
                let arrow = b.right - self.s(24);
                c.text(value, RECT { left: b.left + self.s(12), right: arrow, ..b }, self.fonts.text, text(), DT_END_ELLIPSIS);
                c.text("\u{E70D}", RECT { left: arrow, right: b.right - self.s(6), ..b }, self.fonts.small, dim(), DT_CENTER);
                b.left
            }
            Control::Button(label) => {
                let b = rect(edge - width(label, 28), mid - height / 2, width(label, 28), height);
                c.round(b, self.s(8), if lit { mix(hover(), text(), 15) } else { hover() });
                c.text(label, RECT { left: b.left + self.s(8), right: b.right - self.s(8), ..b }, self.fonts.text, text(), DT_CENTER | DT_END_ELLIPSIS);
                b.left
            }
        };
        left - self.s(12)
    }

    fn paint_note(&self, c: &Canvas, r: &Row, at: RECT, right: i32) -> i32 {
        if r.note.is_empty() {
            return right;
        }
        let w = c.width(&r.note, self.fonts.text);
        c.text(&r.note, RECT { left: right - w, right, ..at }, self.fonts.text, faint(), DT_LEFT);
        right - w - self.s(12)
    }

    fn paint_row(&self, c: &Canvas, r: &Row, at: RECT, lit: bool, on_page: bool) {
        if r.heading {
            c.text(&r.title, RECT { left: at.left + self.s(8), top: at.top + self.s(8), ..at }, self.fonts.field, dim(), DT_LEFT);
            return;
        }
        if lit {
            c.round(at, self.s(8), if on_page { surface() } else { hover() });
        }
        let icon = rect(at.left + self.s(8), at.top, self.s(24), at.bottom - at.top);
        self.icon(c, r.icon.as_ref(), r.glyph, icon, if r.glyph == STAR { accent() } else { dim() });
        let right = if on_page { self.paint_control(c, r, at, lit) } else { at.right - self.s(12) };
        let right = self.paint_note(c, r, at, right);
        let left = icon.right + self.s(8);
        let room = right - left;
        // Long titles still leave a third of the row to the address.
        let title = c.width(&r.title, self.fonts.field).min(if r.detail.is_empty() { room } else { room * 2 / 3 });
        c.text(&r.title, RECT { left, right: left + title, ..at }, self.fonts.field, text(), DT_END_ELLIPSIS);
        c.text(&r.detail, RECT { left: left + title + self.s(12), right, ..at }, self.fonts.text, dim(), DT_END_ELLIPSIS);
    }

    fn paint_tabs(&self, c: &Canvas) {
        let at = self.tab_rects();
        if let Some(name) = &self.workspace {
            let (r, lit) = (at.workspace, self.lit(Hit::Workspace));
            c.round(r, self.s(8), if lit { hover() } else { surface() });
            let arrow = r.right - self.s(22);
            c.text(name, RECT { left: r.left + self.s(11), right: arrow, ..r }, self.fonts.bold, text(), DT_END_ELLIPSIS);
            c.text("\u{E70D}", RECT { left: arrow, right: r.right - self.s(5), ..r }, self.fonts.small, dim(), DT_CENTER);
        }
        for (i, r) in at.groups.iter().enumerate().filter(|(_, r)| r.right > r.left) {
            self.paint_group(c, i, *r, self.lit(Hit::Group(i)));
        }
        for (i, t) in self.tabs.iter().enumerate().filter(|(i, _)| at.tabs[*i].right > at.tabs[*i].left) {
            self.paint_tab(c, i, t, at.tabs[i], false);
        }
        if !self.vertical {
            self.glyph(c, Hit::Plus, "\u{E710}", text());
            return self.paint_lift(c, &at);
        }
        let (r, lit) = (at.plus, self.lit(Hit::Plus));
        if lit {
            c.round(r, self.s(8), hover());
        }
        c.text("\u{E710}", rect(r.left + self.s(8), r.top, self.s(20), r.bottom - r.top), self.fonts.icon, text(), DT_CENTER);
        c.text("New tab", RECT { left: r.left + self.s(34), ..r }, self.fonts.text, if lit { text() } else { dim() }, DT_END_ELLIPSIS);
        // A thin bar shows that there are more tabs than fit.
        let all = self.lines().len();
        let ((top, fit), first) = (self.column_lines(all), self.first_line(all));
        if all > fit {
            let room = fit as i32 * self.s(ROW);
            let size = (room * fit as i32 / all as i32).max(self.s(16));
            let y = top + (room - size) * first as i32 / (all - fit) as i32;
            c.round(rect(self.column().right - self.s(6), y, self.s(4), size), self.s(2), hover());
        }
        self.paint_lift(c, &at);
    }

    /// Under the mouse, which lights nothing up here while something is dragged.
    fn lit(&self, h: Hit) -> bool {
        self.lift.is_none() && self.hover == h
    }

    /// Where the line goes that marks a slot, along the strip or the column.
    fn mark_at(&self, held: Held, before: Option<u32>, group: Option<u32>, pinned: bool) -> Option<i32> {
        let spans = self.spans();
        let find = |l: Line| spans.iter().position(|s| s.0 == l);
        let of = |i: usize| self.group_of(i).map(|g| g.id);
        let own = spans.iter().position(|s| self.holds(held, s.0));
        let mut n = match before.and_then(|id| self.tabs.iter().position(|t| t.id == id)) {
            None => spans.len(),
            // Before the name of a group, or among its tabs. Only the dragged tab itself can stay among hidden ones.
            Some(i) if of(i).is_some() && of(i) != group => find(Line::Group(self.tabs[i].group?))?,
            Some(i) => find(Line::Tab(i)).or(own)?,
        };
        // What stays where it is has the line at its beginning.
        let stays = match held {
            Held::Tab(id) => self.tabs.iter().position(|t| t.id == id).is_some_and(|i| of(i) == group && self.tabs[i].pinned == pinned),
            Held::Group(_) => true,
        };
        while stays && n > 0 && self.holds(held, spans[n - 1].0) {
            n -= 1;
        }
        let gap = if self.vertical { 0 } else { self.s(3) / 2 + 1 };
        let at = spans.get(n).map(|s| s.1 - gap).or(spans.last().map(|s| s.2 + gap))?;
        // Very many tabs run past the window.
        let (from, to) = if self.vertical { self.column_span(spans.len()) } else { (self.side_width(), self.width - self.s(4)) };
        Some(at.min(to).max(from))
    }

    /// What is being dragged, and where it would go.
    fn paint_lift(&self, c: &Canvas, at: &Tabs) {
        let Some(l) = self.lift else { return };
        let Some(first) = (0..self.tabs.len()).find(|i| self.holds(l.held, Line::Tab(*i))) else { return };
        // Its place fades.
        let names = at.groups.iter().enumerate().map(|(i, r)| (Line::Group(i), *r));
        for (_, r) in names.chain(at.tabs.iter().enumerate().map(|(i, r)| (Line::Tab(i), *r))).filter(|(n, r)| r.right > r.left && self.holds(l.held, *n)) {
            c.blend(RECT { right: r.right + 1, bottom: r.bottom + 1, ..r }, 1, bg(), 150);
        }
        let area = self.tabs_area();
        if let Some(Landing::Slot { before, group, pinned }) = l.to {
            let color = group.and_then(|id| self.groups.iter().find(|g| g.id == id)).map_or(accent(), |g| g.color);
            if let Some(p) = self.mark_at(l.held, before, group, pinned) {
                let (w, dot) = (self.s(3), self.s(8));
                if self.vertical {
                    let left = area.left + self.s(if group.is_some() { 11 } else { 5 });
                    c.round(RECT { left, right: area.right - self.s(8), top: p - w / 2, bottom: p - w / 2 + w + 1 }, w / 2, color);
                    c.round(rect(left - self.s(2), p - dot / 2, dot + 1, dot + 1), dot / 2, color);
                } else {
                    c.round(RECT { left: p - w / 2, right: p - w / 2 + w + 1, top: self.s(3), bottom: area.bottom }, w / 2, color);
                    c.round(rect(p - dot / 2, area.bottom - dot - 1, dot + 1, dot + 1), dot / 2, color);
                }
            }
        }
        // The colour of the tab it goes together with, which may be too small to see under it.
        let onto = self.tabs.iter().position(|t| l.to == Some(Landing::Onto(t.id))).map(|i| self.group_of(i).map_or(accent(), |g| g.color));
        let count = self.tabs.iter().filter(|t| t.group == self.tabs[first].group).count();
        let (group, count) = match l.held {
            Held::Tab(_) => (None, String::new()),
            // A collapsed group has the number in its name.
            Held::Group(_) => (self.tabs[first].group, if self.group_of(first).is_some_and(|g| g.collapsed) { String::new() } else { format!("{count} tab{}", if count == 1 { "" } else { "s" }) }),
        };
        let was = at.tabs[first];
        let w = match group {
            Some(g) => self.chip_width(c, g) + self.s(12) + if count.is_empty() { 0 } else { c.width(&count, self.fonts.text) + self.s(8) },
            // Only its icon, so that the tab under it can be seen.
            None if onto.is_some() => self.s(34),
            None if self.vertical => area.right - area.left - self.s(31),
            None if self.tabs[first].pinned => self.s(PINNED - 3),
            // Wide enough to read when there are many.
            None => (was.right - was.left).max(self.s(120)),
        };
        let grip = if onto.is_some() { (w / 2, self.s(ROW / 2)) } else { l.grip };
        // Along the tabs it follows the mouse, across them it stays, a little aside so that the line can be seen.
        let keep = |v: i32, from: i32, to: i32| v.min(to).max(from);
        let r = if self.vertical {
            let (top, end) = self.column_span(self.lines().len());
            let left = if onto.is_some() { keep(l.at.0 - grip.0, area.left + self.s(8), area.right - w - self.s(9)) } else { area.left + self.s(22) };
            rect(left, keep(l.at.1 - grip.1, top, end - self.s(ROW - 4)), w.min(area.right - self.s(9) - left), self.s(ROW - 4))
        } else {
            let from = if self.workspace.is_some() { at.workspace.right + self.s(8) } else { area.left + self.s(8) };
            let w = w.min(area.right - self.s(4) - from);
            rect(keep(l.at.0 - grip.0, from, area.right - self.s(4) - w), self.s(2), w, self.s(26))
        };
        if r.right <= r.left {
            return;
        }
        let grown = |by: i32| RECT { left: r.left - by, top: r.top - by, right: r.right + by, bottom: r.bottom + by };
        let edge = self.s(1);
        c.blend(RECT { top: r.top + edge, bottom: r.bottom + self.s(3), ..grown(self.s(2)) }, self.s(9), 0, 70);
        c.round(grown(edge), self.s(8) + edge, onto.unwrap_or(mix(surface(), text(), 40)));
        c.round(r, self.s(8), surface());
        let Some(g) = group else { return self.paint_tab(c, first, &self.tabs[first], r, true) };
        let chip = rect(r.left + self.s(6), (r.top + r.bottom - self.s(20)) / 2, self.chip_width(c, g).min(r.right - r.left - self.s(12)), self.s(20));
        self.paint_group(c, g, chip, false);
        c.text(&count, RECT { left: chip.right + self.s(8), right: r.right - self.s(4), ..r }, self.fonts.text, text(), DT_END_ELLIPSIS);
    }

    fn paint_group(&self, c: &Canvas, i: usize, r: RECT, lit: bool) {
        let g = &self.groups[i];
        let count = self.count(i);
        let color = if lit { mix(g.color, 0xffffff, 25) } else { g.color };
        let chip = if self.vertical {
            // As wide as in the strip, but the whole row can be clicked.
            let w = self.chip_width(c, i).min(r.right - r.left);
            rect(r.left, (r.top + r.bottom - self.s(20)) / 2, w, self.s(20))
        } else {
            r
        };
        if g.name.is_empty() && count.is_empty() || chip.right - chip.left < self.s(18) {
            return c.round(middle(chip, self.s(14)), self.s(7), color);
        }
        c.round(chip, self.s(7), color);
        let mut right = chip.right - self.s(7);
        if !count.is_empty() {
            let w = c.width(&count, self.fonts.bold);
            let left = if g.name.is_empty() { chip.left + (chip.right - chip.left - w) / 2 } else { right - w };
            c.text(&count, RECT { left, right: chip.right, ..chip }, self.fonts.bold, mix(color, ink(color), 65), DT_LEFT);
            right = left - self.s(5);
        }
        c.text(&g.name, RECT { left: chip.left + self.s(8), right, ..chip }, self.fonts.bold, ink(color), DT_END_ELLIPSIS);
    }

    /// `afloat` is the tab in the hand, which has its own background.
    fn paint_tab(&self, c: &Canvas, i: usize, t: &TabView, r: RECT, afloat: bool) {
        let active = i == self.active;
        let hovered = self.lit(Hit::Tab(i)) || self.lit(Hit::Close(i));
        let partner = self.split.is_some() && self.partner == Some(i);
        let onto = !afloat && self.lift.is_some_and(|l| l.to == Some(Landing::Onto(t.id)));
        if afloat {
        } else if onto {
            // The dragged tab goes together with this one.
            let color = self.group_of(i).map_or(accent(), |g| g.color);
            let (r, w) = (RECT { bottom: r.bottom - self.s(if self.vertical { 0 } else { 3 }), ..r }, self.s(2));
            c.round(r, self.s(8), color);
            c.round(RECT { left: r.left + w, top: r.top + w, right: r.right - w, bottom: r.bottom - w }, self.s(6), mix(surface(), color, 25));
        } else if self.vertical {
            if active || hovered || partner {
                c.round(r, self.s(8), if active { surface() } else { tint() });
            }
            if active {
                c.round(rect(r.left + self.s(1), r.top + self.s(8), self.s(3), self.s(16)), self.s(1), accent());
            }
        } else if active {
            // Runs past the strip so the tab joins the toolbar.
            c.round(RECT { bottom: r.bottom + self.s(8), ..r }, self.s(9), surface());
        } else if hovered || partner {
            c.round(RECT { bottom: r.bottom - self.s(4), ..r }, self.s(8), tint());
        }
        if let Some(g) = self.group_of(i).filter(|_| !afloat) {
            if self.vertical {
                // Joins the line of the next tab, unless that is the last one.
                let more = self.group_of(i + 1).is_some_and(|n| ptr::eq(n, g)) && !g.collapsed;
                c.fill(RECT { left: r.left - self.s(7), right: r.left - self.s(5), top: r.top - self.s(2), bottom: r.bottom + if more { self.s(2) } else { -self.s(2) } }, g.color);
            } else {
                c.fill(rect(r.left + self.s(2), r.bottom - self.s(2), r.right - r.left - self.s(3), self.s(2)), g.color);
            }
        }
        let color = if active || partner || onto || afloat { text() } else if t.asleep { faint() } else { dim() };
        let width = r.right - r.left;
        let narrow = t.pinned && !self.vertical || afloat && width <= self.s(34);
        let mut x = r.left + if narrow { (width - self.s(16)) / 2 } else { self.s(10) };
        let line = |x| rect(x, r.top + if afloat { (r.bottom - r.top - self.s(16)) / 2 } else { self.s(if self.vertical { 8 } else { 9 }) }, self.s(16), self.s(16));
        let sound = if t.muted { "\u{E74F}" } else if t.playing { "\u{E767}" } else { "" };
        // A small tab has room for one of the two.
        let beside = width > self.s(100);
        // A pinned tab keeps its icon, as nothing else says what it is.
        let corner = narrow && width > self.s(34);
        let close = self.close_rect(i, r).filter(|_| !afloat);
        // Nor is there room for the icon beside the button of a small tab.
        let covered = close.is_some_and(|c| c.left < x + self.s(16));
        if width > self.s(if narrow { 18 } else { 34 }) && !covered {
            let box_ = line(x);
            if !sound.is_empty() && !beside && !corner {
                c.text(sound, box_, self.fonts.icon, if t.muted { dim() } else { accent() }, DT_CENTER);
            } else if t.loading {
                c.text("\u{E895}", box_, self.fonts.small, accent(), DT_CENTER);
            } else if t.private {
                c.text("\u{E727}", box_, self.fonts.icon, PRIVATE, DT_CENTER);
            } else if let Some(icon) = &t.icon {
                c.image(icon, box_);
            } else {
                c.text("\u{E774}", box_, self.fonts.icon, color, DT_CENTER);
            }
            x += self.s(24);
            if corner && !sound.is_empty() {
                let at = rect(box_.right - self.s(5), box_.top - self.s(6), self.s(15), self.s(15));
                c.round(at, self.s(7), if active || afloat { surface() } else if hovered || partner { tint() } else { bg() });
                c.text(sound, at, self.fonts.small, if t.muted { dim() } else { accent() }, DT_CENTER);
            }
        }
        if narrow {
            return;
        }
        let mut right = close.map_or(r.right - self.s(6), |c| c.left - self.s(2));
        if t.pinned {
            right -= self.s(18);
            c.text("\u{E718}", line(right), self.fonts.small, faint(), DT_CENTER);
            right -= self.s(4);
        }
        if !sound.is_empty() && beside {
            right -= self.s(18);
            c.text(sound, line(right), self.fonts.icon, if t.muted { dim() } else { accent() }, DT_CENTER);
            right -= self.s(2);
        }
        c.text(&t.title, RECT { left: x, top: r.top, right, bottom: r.bottom - self.s(1) }, self.fonts.text, color, DT_END_ELLIPSIS);
        if let Some(cr) = close.filter(|_| active || hovered) {
            if self.hover == Hit::Close(i) {
                c.round(cr, self.s(5), hover());
            }
            c.text("\u{E8BB}", cr, self.fonts.small, color, DT_CENTER);
        }
    }

    fn paint_bar(&self, c: &Canvas) {
        c.fill(rect(self.side_width(), self.s(self.strip()), self.width - self.side_width(), self.s(BAR)), surface());
        let on = |b| if b { text() } else { faint() };
        let loading = self.tabs.get(self.active).is_some_and(|t| t.loading);
        self.glyph(c, Hit::Back, "\u{E72B}", on(self.back));
        self.glyph(c, Hit::Forward, "\u{E72A}", on(self.forward));
        self.glyph(c, Hit::Reload, if loading { "\u{E711}" } else { "\u{E72C}" }, text());
        c.round(self.field_rect(), self.s(10), field());
        self.glyph(c, Hit::Star, if self.starred { "\u{E735}" } else { "\u{E734}" }, if self.starred { accent() } else { dim() });
        if self.key_shows() {
            self.glyph(c, Hit::Key, "\u{E8D7}", dim());
        }
        if self.pop_ups_show() {
            let (r, lit) = (self.button(Hit::PopUps), self.hover == Hit::PopUps);
            if lit {
                c.round(r, self.s(8), hover());
            }
            let window = rect(r.left + self.s(5), r.top, self.s(18), r.bottom - r.top);
            c.text("\u{E737}", window, self.fonts.icon, if lit { text() } else { dim() }, DT_CENTER);
            // Crossed out: the sign for something blocked at its corner.
            let sign = rect(window.right - self.s(8), r.top + self.s(14), self.s(11), self.s(11));
            c.round(sign, self.s(5), if lit { hover() } else { field() });
            c.text("\u{E733}", sign, self.fonts.small, accent(), DT_CENTER);
            let count = if self.pop_ups > 9 { "9+".into() } else { self.pop_ups.to_string() };
            c.text(&count, RECT { left: r.left + self.s(27), ..r }, self.fonts.text, text(), DT_LEFT);
        }
        self.paint_addons(c);
        if self.search_here().is_some() {
            c.text(PLACEHOLDER, self.field_text(), self.fonts.field, dim(), DT_END_ELLIPSIS);
        }
        self.glyph(c, Hit::Menu, "\u{E712}", text());

        if self.insecure {
            let f = self.field_rect();
            c.text("\u{E7BA}", rect(f.left + self.s(10), f.top, self.s(20), f.bottom - f.top), self.fonts.icon, accent(), DT_CENTER);
        }
        if let Some(light) = self.vpn {
            let r = self.button(Hit::Vpn);
            if self.hover == Hit::Vpn {
                c.round(r, self.s(8), hover());
            }
            let (glyph, color, text) = match light {
                VpnLight::On => ("\u{E72E}", GOOD, text()),
                VpnLight::Off => ("\u{E785}", faint(), faint()),
                VpnLight::Connecting => ("\u{E895}", dim(), dim()),
                VpnLight::Failing => ("\u{E7BA}", BAD, text()),
            };
            c.text(glyph, rect(r.left + self.s(3), r.top, self.s(20), r.bottom - r.top), self.fonts.icon, color, DT_CENTER);
            c.text("VPN", RECT { left: r.left + self.s(25), ..r }, self.fonts.text, text, DT_LEFT);
        }

        let r = self.button(Hit::Shield);
        if self.hover == Hit::Shield {
            c.round(r, self.s(8), hover());
        }
        let color = if self.shield_on && self.shield_ready { accent() } else { faint() };
        c.text("\u{EA18}", rect(r.left + self.s(4), r.top, self.s(26), r.bottom - r.top), self.fonts.icon, color, DT_CENTER);
        let label = match (self.shield_on, self.shield_ready, self.blocked) {
            (false, ..) => "off".into(),
            (_, false, _) => "…".into(),
            (.., n) if n > 999 => "999+".into(),
            (.., n) => n.to_string(),
        };
        c.text(&label, RECT { left: r.left + self.s(31), ..r }, self.fonts.text, if self.shield_on { text() } else { faint() }, DT_LEFT);
    }

    fn paint_addons(&self, c: &Canvas) {
        for (i, (name, icon)) in self.addons.pinned.iter().take(self.pinned_shown()).enumerate() {
            let r = self.button(Hit::Addon(i));
            if self.hover == Hit::Addon(i) {
                c.round(r, self.s(8), hover());
            }
            match icon {
                Some(icon) => c.image(icon, middle(r, self.s(18))),
                None => {
                    let color = GROUP_COLORS[name.bytes().map(usize::from).sum::<usize>() % GROUP_COLORS.len()].1;
                    c.round(middle(r, self.s(20)), self.s(6), color);
                    c.text(&initials(name).chars().take(1).collect::<String>(), r, self.fonts.bold, ink(color), DT_CENTER);
                }
            }
            if let Some((label, color)) = self.addons.badges.get(i).filter(|b| !b.0.is_empty()) {
                let label: String = label.chars().take(4).collect();
                let w = self.s(8 + 6 * label.chars().count() as i32).min(r.right - r.left);
                let b = rect(r.right - w, r.bottom - self.s(14), w, self.s(14));
                c.round(b, self.s(4), *color);
                c.text(&label, b, self.fonts.tiny, ink(*color), DT_CENTER);
            }
        }
        if self.addons_show() {
            let (r, lit) = (self.button(Hit::Addons), self.hover == Hit::Addons);
            self.glyph(c, Hit::Addons, "\u{EA86}", if self.addons.private { faint() } else { text() });
            if self.addons.news {
                // In a ring of the background, to stand out from the picture.
                let dot = |size: i32, color| c.round(rect(r.right - self.s(11) - size / 2, r.top + self.s(11) - size / 2, size + 1, size + 1), size / 2, color);
                dot(self.s(12), if lit { hover() } else { surface() });
                dot(self.s(8), accent());
            }
        }
        let (b, lit) = (self.button(Hit::Offer), self.hover == Hit::Offer);
        let Some(offer) = self.addons.offer.filter(|_| b.right > b.left) else { return };
        let (glyph, label, back, front) = match offer {
            Offering::Add => ("\u{E710}", "Add to Drakonyx", if lit { mix(accent(), text(), 15) } else { accent() }, ink(accent())),
            Offering::Adding if lit => ("\u{E711}", "Stop", hover(), text()),
            Offering::Adding => ("\u{E896}", "Adding…", surface(), text()),
            Offering::Added if lit => ("\u{E74D}", "Remove", hover(), text()),
            Offering::Added => ("\u{E73E}", "Added", surface(), text()),
        };
        c.round(b, self.s(8), back);
        let front_glyph = if (offer, lit) == (Offering::Added, false) { GOOD } else { front };
        if b.right - b.left < self.s(60) {
            return c.text(glyph, b, self.fonts.small, front_glyph, DT_CENTER);
        }
        let w = c.width(label, self.fonts.bold);
        let left = b.left + (b.right - b.left - w - self.s(18)).max(0) / 2;
        c.text(glyph, rect(left, b.top, self.s(14), b.bottom - b.top), self.fonts.small, front_glyph, DT_CENTER);
        c.text(label, RECT { left: left + self.s(18), ..b }, self.fonts.bold, front, DT_LEFT);
    }

    fn glyph(&self, c: &Canvas, h: Hit, glyph: &str, color: u32) {
        let r = self.hit_rect(h);
        if self.lit(h) {
            c.round(r, self.s(8), hover());
        }
        c.text(glyph, r, self.fonts.icon, color, DT_CENTER);
    }
}

/// The first letters of up to two words.
fn initials(name: &str) -> String {
    name.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_alphanumeric())).take(2).flat_map(char::to_uppercase).collect()
}

/// Measures text with nothing to draw on.
fn measure<T>(with: impl FnOnce(&Canvas) -> T) -> T {
    unsafe {
        let dc = GetDC(None);
        let out = with(&Canvas { dc, g: ptr::null_mut(), x: 0, y: 0 });
        ReleaseDC(None, dc);
        out
    }
}

/// Draws a part of the window off screen and copies the result in one go, so nothing flickers.
fn buffered(target: HDC, at: RECT, draw: impl FnOnce(&Canvas, RECT)) {
    let (width, height) = (at.right - at.left, at.bottom - at.top);
    if height <= 0 || width <= 0 {
        return;
    }
    unsafe {
        let dc = CreateCompatibleDC(Some(target));
        let bmp = CreateCompatibleBitmap(target, width, height);
        let old = SelectObject(dc, bmp.into());
        SetBkMode(dc, TRANSPARENT);
        let mut g = ptr::null_mut();
        GdipCreateFromHDC(dc, &mut g);
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
        draw(&Canvas { dc, g, x: at.left, y: at.top }, at);
        GdipFlush(g, FlushIntentionSync);
        GdipDeleteGraphics(g);
        let _ = BitBlt(target, at.left, at.top, width, height, Some(dc), 0, 0, SRCCOPY);
        SelectObject(dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
    }
}

const PLACEHOLDER: &str = "Search or enter address";
pub const STAR: &str = "\u{E735}";
pub const CLOCK: &str = "\u{E81C}";
pub const FOLDER: &str = "\u{E8B7}";
pub const GLOBE: &str = "\u{E774}";
pub const SEARCH: &str = "\u{E721}";

/// A picture of the part of the window that begins at (x, y). Everything is drawn in the window's own coordinates.
struct Canvas { dc: HDC, g: *mut GpGraphics, x: i32, y: i32 }
impl Canvas {
    fn at(&self, r: RECT) -> RECT {
        RECT { left: r.left - self.x, top: r.top - self.y, right: r.right - self.x, bottom: r.bottom - self.y }
    }

    fn image(&self, icon: &Icon, r: RECT) {
        let r = self.at(r);
        unsafe { GdipDrawImageRectI(self.g, icon.0 as *mut GpImage, r.left, r.top, r.right - r.left, r.bottom - r.top); }
    }

    /// The moving logo, as it last was.
    fn logo(&self) {
        unsafe {
            GdipFlush(self.g, FlushIntentionSync);
            let _ = SetViewportOrgEx(self.dc, -self.x, -self.y, None);
            crate::dust::paint(self.dc);
            let _ = SetViewportOrgEx(self.dc, 0, 0, None);
        }
    }

    fn fill(&self, r: RECT, rgb: u32) {
        let r = self.at(r);
        unsafe {
            let b = CreateSolidBrush(colorref(rgb));
            FillRect(self.dc, &r, b);
            let _ = DeleteObject(b.into());
        }
    }

    fn round(&self, r: RECT, radius: i32, rgb: u32) {
        self.blend(r, radius, rgb, 255);
    }

    /// Lets what is under it show through, unless `alpha` is 255.
    fn blend(&self, r: RECT, radius: i32, rgb: u32, alpha: u32) {
        let r = self.at(r);
        let (x, y, w, h, d) = (r.left, r.top, r.right - r.left - 1, r.bottom - r.top - 1, radius * 2);
        unsafe {
            let (mut path, mut brush) = (ptr::null_mut(), ptr::null_mut());
            GdipCreatePath(FillModeAlternate, &mut path);
            GdipAddPathArcI(path, x, y, d, d, 180.0, 90.0);
            GdipAddPathArcI(path, x + w - d, y, d, d, 270.0, 90.0);
            GdipAddPathArcI(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
            GdipAddPathArcI(path, x, y + h - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(path);
            GdipCreateSolidFill(alpha << 24 | rgb, &mut brush);
            GdipFillPath(self.g, brush as *mut GpBrush, path);
            GdipDeleteBrush(brush as *mut GpBrush);
            GdipDeletePath(path);
            GdipFlush(self.g, FlushIntentionSync);
        }
    }

    fn width(&self, s: &str, font: HFONT) -> i32 {
        let wide: Vec<u16> = s.encode_utf16().take(300).collect();
        let mut size = SIZE::default();
        unsafe {
            let old = SelectObject(self.dc, font.into());
            let _ = GetTextExtentPoint32W(self.dc, &wide, &mut size);
            SelectObject(self.dc, old);
        }
        size.cx + 2
    }

    /// Text of more than one line.
    fn lines(&self, s: &str, r: RECT, font: HFONT, rgb: u32) {
        let mut r = self.at(r);
        let mut wide: Vec<u16> = s.encode_utf16().collect();
        if wide.is_empty() {
            return;
        }
        unsafe {
            GdipFlush(self.g, FlushIntentionSync);
            let old = SelectObject(self.dc, font.into());
            SetTextColor(self.dc, colorref(rgb));
            DrawTextW(self.dc, &mut wide, &mut r, DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX | DT_END_ELLIPSIS);
            SelectObject(self.dc, old);
        }
    }

    fn text(&self, s: &str, r: RECT, font: HFONT, rgb: u32, flags: DRAW_TEXT_FORMAT) {
        let mut r = self.at(r);
        let mut wide: Vec<u16> = s.encode_utf16().take(300).collect();
        if wide.is_empty() || r.right <= r.left {
            return;
        }
        unsafe {
            GdipFlush(self.g, FlushIntentionSync);
            let old = SelectObject(self.dc, font.into());
            SetTextColor(self.dc, colorref(rgb));
            DrawTextW(self.dc, &mut wide, &mut r, flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
            SelectObject(self.dc, old);
        }
    }
}

pub fn start_gdiplus() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        let mut token = 0usize;
        unsafe { GdiplusStartup(&mut token, &input, ptr::null_mut::<c_void>() as *mut _) };
    });
}

/// Held by tests that look at colours, as those are the same for the whole program.
#[cfg(test)]
pub fn theme_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(marks: &[(&str, bool)]) -> View {
        start_gdiplus();
        let mut v = View { lift: None, engine: String::new(), pop_ups: 0, typing_on_top: false,
            width: 1000, height: 600, dpi: 96, tabs: vec![], active: 0, back: false, forward: false, starred: false, shield_on: true,
            shield_ready: true, blocked: 0, insecure: false, vpn: None, blank: Some((String::new(), String::new())), again: false, logo: None, panel: None, marks: vec![], drop: None,
            groups: vec![], vertical: false, tab_scroll: 0, partner: None, partner_blank: None, workspace: None, side_on: false, side: vec![], side_open: None, side_blank: None,
            split: None, key: false, dials: vec![], dial_add: false, addons: AddonsView::default(), fullscreen: false, hover: Hit::None, chosen: None, fonts: Fonts::new(96),
        };
        v.set_marks(marks.iter().map(|(t, f)| (t.to_string(), *f, None)).collect());
        v
    }

    fn tab(title: &str) -> TabView {
        TabView { title: title.into(), ..Default::default() }
    }

    /// Everything the window can have, at once.
    fn full(width: i32, height: i32, dpi: u32, vertical: bool) -> View {
        let icon = |argb| Icon::from_png(&test_png(32, argb));
        let mut v = view(&[]);
        (v.width, v.height, v.dpi, v.fonts, v.vertical) = (width, height, dpi, Fonts::new(dpi), vertical);
        v.set_marks(vec![("Mail".into(), false, icon(0xffe05040)), ("Games".into(), true, None), ("News".into(), false, None)]);
        let t = |title: &str, group, argb: u32| TabView { group, icon: if argb == 0 { None } else { icon(argb) }, ..tab(title) };
        v.tabs = vec![t("Inbox", None, 0xffe05040), t("Patch notes for the new season", Some(0), 0xff4080f0), TabView { playing: true, ..t("Live: finals", Some(0), 0xff9146ff) },
            t("Hidden one", Some(1), 0), t("Hidden two", Some(1), 0), TabView { muted: true, ..t("Radio", None, 0xff30b060) }, t("New tab", None, 0),
            TabView { asleep: true, ..t("Recipes", Some(2), 0) }];
        v.tabs.iter_mut().zip(1..).for_each(|(t, id)| t.id = id);
        v.groups = [("Raids", 0, false), ("Work", 5, true), ("", 3, false), ("No tabs", 1, false)].map(|(name, c, collapsed)| GroupView { id: 100 + c as u32, name: name.into(), color: GROUP_COLORS[c].1, collapsed }).into();
        (v.active, v.partner, v.split) = (6, Some(2), Some(true));
        v.workspace = Some("Gaming".into());
        let app = |name: &str, glyph, color| SideView { name: name.into(), glyph, color, icon: None, open: false, live: false, playing: false };
        v.side = vec![SideView { open: true, live: true, ..app("Discord", "", 0x5865f2) }, SideView { live: true, icon: icon(0xff9146ff), ..app("Twitch", "", 0) },
            SideView { playing: true, ..app("Spotify", "", 0x1ed760) }, app("Google Gemini", "", 0xf2f2f2), app("Notes", "\u{E70B}", 0xffc23d)];
        v.side_open = Some("Discord".into());
        (v.key, v.vpn, v.insecure, v.blocked, v.back, v.starred) = (true, Some(VpnLight::On), true, 27, true, true);
        v.dials = [("YouTube", 0xffff0033), ("Reddit", 0xffff4500), ("Steam", 0), ("GitHub", 0xffeeeeee), ("A site with a long name", 0), ("Mail", 0xff4080f0)]
            .map(|(t, c)| DialView { title: t.into(), icon: if c == 0 { None } else { icon(c) } }).into();
        v.dial_add = true;
        (v.engine, v.pop_ups) = ("DuckDuckGo".into(), 3);
        v.addons = AddonsView { any: true, news: true, private: false, badges: vec![("12".into(), 0xffd93025)], pinned: vec![("Page Tidier".into(), icon(0xff4080f0)), ("Notes".into(), None), ("Colours".into(), icon(0xffffc23d))], offer: Some(Offering::Add) };
        v.logo = Some((1, false));
        v.blank = Some(("Drakonyx".into(), "Type a search or an address above".into()));
        v
    }

    /// The window's pixels after drawing on a window full of `under`.
    fn pixels(v: &View, under: u32) -> Vec<u32> {
        if let Some(l) = v.logo_rect() {
            crate::dust::hold(l, v.logo.unwrap().1, 3.2);
        }
        drawn(v.width, v.height, under, |dc| v.paint(dc))
    }

    fn drawn(width: i32, height: i32, under: u32, draw: impl FnOnce(HDC)) -> Vec<u32> {
        unsafe {
            let info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: width, biHeight: -height, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
            let (dc, mut bits) = (CreateCompatibleDC(None), ptr::null_mut());
            let bmp = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let old = SelectObject(dc, bmp.into());
            let px = std::slice::from_raw_parts_mut(bits as *mut u32, (width * height) as usize);
            px.fill(under);
            draw(dc);
            let _ = GdiFlush();
            let out = px.iter().map(|c| c & 0xff_ffff).collect();
            SelectObject(dc, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(dc);
            out
        }
    }

    fn picture(v: &View, name: &str) {
        keep(v.width, v.height, name, pixels(v, 0x808080));
    }

    fn keep(width: i32, height: i32, name: &str, pixels: Vec<u32>) {
        let dir = std::path::PathBuf::from(std::env::var_os("EMBER_PICTURES").unwrap());
        let mut out = format!("P6 {width} {height} 255\n").into_bytes();
        out.extend(pixels.iter().flat_map(|c| [(c >> 16) as u8, (c >> 8) as u8, *c as u8]));
        std::fs::write(dir.join(format!("{name}.ppm")), out).unwrap();
    }

    /// Pictures of the toolbar with extensions, in several sizes and themes.
    fn downloads(list: bool) -> Fly {
        let count = std::cell::Cell::new(0);
        let row = |name: &str, status: &str, tone, part, buttons: &[FlyDo]| FlyRow { n: { count.set(count.get() + 1); count.get() }, name: name.into(), status: status.into(), tone, part, asks: buttons.contains(&FlyDo::Keep), buttons: buttons.to_vec() };
        let mut rows = vec![row("DrakonyxZipSetup.exe", "Unverified download", Tone::Warn, None, &[FlyDo::Keep, FlyDo::Remove])];
        if list {
            rows.push(row("holiday pictures.zip", "45% of 12.0 MB", Tone::Plain, Some(45), &[FlyDo::Pause, FlyDo::Remove]));
            rows.push(row("a big game.iso", "Paused, 45% of 12.0 GB", Tone::Plain, Some(45), &[FlyDo::Resume, FlyDo::Remove]));
            rows.push(row("DrakonyxPlayerSetup.msi", "Open file", Tone::Link, None, &[FlyDo::Folder, FlyDo::Remove]));
            rows.push(row("a-very-long-name-of…nd.final.pdf", "Couldn't download", Tone::Bad, None, &[FlyDo::Again, FlyDo::Remove]));
            rows.push(row("bad.exe", "Blocked: virus found", Tone::Bad, None, &[FlyDo::Remove]));
        }
        Fly { rows, list, hover: list.then_some((3, FlyDo::Open)), chosen: Some(if list { (2, FlyDo::Pause) } else { (1, FlyDo::Keep) }) }
    }

    #[test]
    fn keys_reach_all_of_the_downloads() {
        let mut f = downloads(true);
        f.chosen = None;
        let all: Vec<_> = f.lines().into_iter().flat_map(|(n, d)| d.into_iter().map(move |d| (n, d))).collect();
        assert_eq!((all[0], *all.last().unwrap()), ((1, FlyDo::Keep), (0, FlyDo::Shut)));
        for want in all.iter().chain(&all[..1]) {
            f.step(false, false);
            assert_eq!(f.chosen, Some(*want));
        }
        f.step(true, false);
        assert_eq!(f.chosen, Some((0, FlyDo::Shut)));
        // Line by line, on the same button where there is one.
        f.chosen = Some((1, FlyDo::Remove));
        f.step(false, true);
        assert_eq!(f.chosen, Some((2, FlyDo::Remove)));
        f.step(true, true);
        f.step(true, true);
        assert_eq!(f.chosen, Some((0, FlyDo::All)));
        // Pause turns into Continue. Anything else that goes leaves nothing chosen.
        f.chosen = Some((2, FlyDo::Pause));
        f.rows[1].buttons = vec![FlyDo::Resume, FlyDo::Remove];
        f.keep_chosen();
        assert_eq!(f.chosen, Some((2, FlyDo::Resume)));
        f.rows[1].buttons = vec![FlyDo::Keep, FlyDo::Remove];
        f.keep_chosen();
        assert_eq!(f.chosen, None);
        let mut none = Fly::default();
        none.step(false, true);
        assert_eq!(none.chosen, None);
    }

    #[test]
    fn download_buttons_are_where_they_are_drawn() {
        let v = view(&[]);
        for list in [false, true] {
            let f = downloads(list);
            for i in 0..f.rows.len() {
                let (row, buttons) = (v.fly_row(&f, i), v.fly_buttons(&f, i));
                assert!(buttons.windows(2).all(|b| b[0].1.right <= b[1].1.left));
                for (b, r) in buttons {
                    assert!(r.left > row.left + 150 && r.right <= row.right);
                    assert_eq!(v.fly_hit(&f, (r.left + r.right) / 2, (r.top + r.bottom) / 2), Some((i, b)));
                }
                assert_eq!(v.fly_hit(&f, row.left + 60, row.top + 20), (f.rows[i].tone == Tone::Link).then_some((i, FlyDo::Open)));
            }
            let (r, page) = (v.fly_rect(&f), v.page_rect());
            assert!(r.right < page.right && r.top >= page.top && r.left >= page.left);
        }
    }

    fn asking(field: bool, never: bool, text: &str) -> Asking {
        let mut buttons = vec![(Reply::Yes, "OK"), (Reply::No, "Cancel")];
        if never { buttons.push((Reply::Never, "Stop asking")) }
        Asking { title: "example.com asks".into(), text: text.into(), buttons, field, chosen: 0, hover: None }
    }

    #[test]
    fn questions_fit_their_window() {
        for dpi in [96, 144, 192] {
            let mut v = view(&[]);
            (v.dpi, v.fonts) = (dpi, Fonts::new(dpi));
            for (field, never, text) in [(false, false, ""), (true, true, "Name?"), (false, true, &*"word ".repeat(300)), (true, false, &*"x".repeat(1500))] {
                for room in [0, 300, 2000] {
                    let l = v.ask_layout(&asking(field, never, text), room);
                    let mut from = l.text.bottom.max(l.field.bottom);
                    for b in &l.buttons {
                        assert!(b.left >= 0 && b.right <= l.size.0 && b.top >= from && b.bottom <= l.size.1, "{dpi} {room} {b:?}");
                    }
                    let mut across: Vec<_> = l.buttons.iter().map(|b| (b.left, b.right)).collect();
                    across.sort();
                    assert!(across.windows(2).all(|w| w[0].1 <= w[1].0), "{dpi} {room} {across:?}");
                    from = l.text.top;
                    assert!(from >= v.s(38));
                }
            }
        }
    }

    #[test]
    #[ignore]
    fn look_at_questions() {
        let _theme = theme_lock();
        for (dpi, theme) in [(96, 0), (144, 3)] {
            set_theme(theme, None);
            let mut v = view(&[]);
            (v.dpi, v.fonts) = (dpi, Fonts::new(dpi));
            let leave = Asking { title: "Close this tab?".into(), text: "Changes you made on example.com may not be saved.".into(), buttons: vec![(Reply::Yes, "Close"), (Reply::No, "Stay")], hover: Some(1), ..Default::default() };
            for (n, a) in [leave, asking(true, true, "What is your name?\nIt is shown to others.")].iter().enumerate() {
                let (w, h) = v.ask_layout(a, 2000).size;
                keep(w, h, &format!("question-{dpi}-{n}"), drawn(w, h, 0, |dc| v.paint_ask(dc, a, rect(0, 0, w, h))));
            }
        }
        set_theme(0, None);
    }

    #[test]
    #[ignore]
    fn look_at_downloads() {
        let _theme = theme_lock();
        for (dpi, theme) in [(96, 0), (144, 3), (192, 8)] {
            set_theme(theme, None);
            let mut v = view(&[]);
            (v.dpi, v.fonts, v.width) = (dpi, Fonts::new(dpi), 1000 * dpi as i32 / 96);
            for list in [false, true] {
                let f = downloads(list);
                let r = v.fly_rect(&f);
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                keep(w, h, &format!("downloads-{dpi}-{list}"), drawn(w, h, 0, |dc| v.paint_fly(dc, &f)));
            }
        }
        set_theme(0, None);
    }

    #[test]
    #[ignore]
    fn look_at_extensions() {
        let _theme = theme_lock();
        for (dpi, theme) in [(96, 0), (120, 3), (144, 8), (192, 5)] {
            set_theme(theme, None);
            for (width, vertical, offer, hover) in [(1300, false, Offering::Add, Hit::Offer), (1300, true, Offering::Adding, Hit::Addon(0)), (900, false, Offering::Added, Hit::Offer), (560, false, Offering::Add, Hit::Addons)] {
                let mut v = full(width * dpi / 96, 240 * dpi / 96, dpi as u32, vertical);
                (v.split, v.side_open, v.addons.offer, v.hover) = (None, None, Some(offer), hover);
                picture(&v, &format!("extensions-{dpi}-{width}-{vertical}"));
            }
        }
        set_theme(0, None);
    }

    /// Pictures to look at: `cargo test look_at_new_tabs -- --ignored`
    #[test]
    #[ignore]
    fn look_at_new_tabs() {
        for (name, width, height, private) in [("wide", 3440, 1390, false), ("small", 900, 620, true)] {
            let mut v = view(&[]);
            (v.width, v.height, v.logo) = (width, height, Some((1, private)));
            v.blank = Some(if private { ("Private tab".into(), "Cookies and site data are forgotten when you close your private tabs".into()) } else { ("Drakonyx".into(), "Type a search or an address above".into()) });
            picture(&v, name);
        }
    }

    /// A page of settings with every kind of row.
    fn settings(v: &mut View) {
        let row = |title: &str, detail: &str, control| Row { title: title.into(), detail: detail.into(), control, ..Default::default() };
        let heading = |t: &str| Row { title: t.into(), heading: true, ..Default::default() };
        let mut rows = vec![];
        for title in ["General", "Look", "Shields", "Privacy", "Updates"] {
            rows.extend([heading(title), row("Block ads and trackers", "Pages load faster and follow you less.", Control::Switch(true)),
                row("Ask before closing many tabs", "", Control::Switch(false)), row("Search engine", "For what you type in the address field", Control::Choice("DuckDuckGo".into())),
                Row { glyph: GLOBE, note: "today".into(), ..row("example.com", "May open windows", Control::Remove) }, row("Version 1.4", "Up to date", Control::Button("Check now".into()))]);
        }
        let sections = vec![("\u{E713}", "General"), ("\u{E790}", "Look"), ("\u{EA18}", "Shields"), ("\u{E72E}", "Privacy"), ("\u{E895}", "Updates")];
        v.panel = Some(Panel { title: "Settings", empty: "Nothing found", scroll: 0, tall: true, sections, rows });
    }

    /// Pictures of new tabs, pinned tabs and settings: `cargo test look_at_the_search_box -- --ignored`
    #[test]
    #[ignore]
    fn look_at_the_search_box() {
        let _theme = theme_lock();
        for (dpi, k) in [(96, 2), (144, 3)] {
            let v = |w: i32, h: i32, vertical| {
                let mut v = full(w * k / 2, h * k / 2, dpi, vertical);
                (v.split, v.side_open, v.insecure, v.active) = (None, None, false, 5);
                (v.tabs[0].pinned, v.tabs[5].pinned) = (true, true);
                let radio = v.tabs.remove(5);
                v.tabs.insert(1, radio);
                v.tabs.insert(2, TabView { pinned: true, loading: true, ..tab("Loading") });
                v
            };
            let name = |what: &str| format!("{what}-{dpi}");
            let private = |v: &mut View| {
                v.logo = Some((1, true));
                v.blank = Some(("Private tab".into(), "Cookies and site data are forgotten when you close your private tabs".into()));
            };
            let mut n = v(1280, 800, false);
            picture(&n, &name("new"));
            (n.active, n.hover, n.typing_on_top) = (1, Hit::Engine, true);
            private(&mut n);
            picture(&n, &name("new-private"));
            (n.dials, n.dial_add, n.vertical) = (vec![], false, true);
            picture(&n, &name("new-private-bare"));
            (n.logo, n.vertical, n.side, n.hover) = (Some((1, false)), false, vec![], Hit::PopUps);
            picture(&n, &name("new-bare"));
            for (w, h) in [(420, 300), (700, 460)] {
                let mut n = v(w, h, false);
                n.typing_on_top = true;
                picture(&n, &name(&format!("new-{w}")));
                private(&mut n);
                n.side.clear();
                picture(&n, &name(&format!("new-private-{w}")));
            }
            for (w, h, vertical) in [(1280, 800, false), (1100, 700, true), (700, 460, false)] {
                let mut own = v(w, h, vertical);
                settings(&mut own);
                own.hover = Hit::Row(3);
                picture(&own, &name(&format!("settings-{w}")));
                own.show_section(4);
                own.hover = Hit::Section(1);
                picture(&own, &name(&format!("settings-end-{w}")));
            }
        }
    }

    /// Pictures of the newer parts: `cargo test look_at_everything -- --ignored`
    #[test]
    #[ignore]
    fn look_at_everything() {
        let _theme = theme_lock();
        for (dpi, k) in [(96, 2), (144, 3)] {
            for vertical in [false, true] {
                let name = |what: &str| format!("{what}-{}-{dpi}", if vertical { "column" } else { "strip" });
                let v = |w: i32, h: i32| full(w * k / 2, h * k / 2, dpi, vertical);
                let mut all = v(1600, 900);
                all.hover = Hit::Side(3);
                all.partner_blank = Some(("Live: finals".into(), "Click to wake this tab".into()));
                all.side_blank = Some("Loading…".into());
                picture(&all, &name("all"));
                (all.split, all.side_open, all.active, all.hover) = (None, None, 1, Hit::Dial(1));
                picture(&all, &name("dials"));
                all.dials.extend((0..9).map(|i| DialView { title: format!("Site {i}"), icon: None }));
                (all.logo, all.active, all.hover) = (Some((1, true)), 3, Hit::DialAdd);
                all.blank = Some(("Private tab".into(), "Cookies and site data are forgotten when you close your private tabs".into()));
                picture(&all, &name("many"));
                let mut own = v(1280, 760);
                (own.split, own.partner, own.hover) = (Some(false), Some(7), Hit::Row(1));
                own.side_open = None;
                own.panel = Some(Panel { title: "History", empty: "", scroll: 20, tall: false, sections: vec![], rows: (0..40).map(|i| Row { heading: i == 0, glyph: GLOBE, title: if i == 0 { "Today".into() } else { format!("Page {i}") }, detail: "example.com".into(), note: "12:30".into(), ..Default::default() }).collect() });
                picture(&own, &name("own"));
                let mut small = v(420, 300);
                small.hover = Hit::PanelClose;
                picture(&small, &name("small"));
                let mut low = v(900, 420);
                (low.split, low.side_open) = (None, None);
                picture(&low, &name("low"));
            }
        }
        for (i, t) in THEMES.iter().enumerate() {
            set_theme(i, None);
            let mut v = full(1280, 720, 96, i % 2 == 1);
            (v.split, v.side_open, v.hover) = (None, None, Hit::Dial(1));
            picture(&v, &format!("theme{i}-{}", t.name));
        }
        set_theme(0, None);
    }

    #[test]
    fn themes_can_be_read() {
        let _theme = theme_lock();
        let light = |c: u32| [(16, 0.2126), (8, 0.7152), (0, 0.0722)].iter().map(|(s, k)| k * ((c >> s & 0xff) as f64 / 255.0).powf(2.2)).sum::<f64>();
        let contrast = |a: u32, b: u32| { let (a, b) = (light(a).max(light(b)), light(a).min(light(b))); (a + 0.05) / (b + 0.05) };
        for (i, t) in THEMES.iter().enumerate() {
            set_theme(i, None);
            for back in [bg(), surface(), field(), hover()] {
                assert!(contrast(text(), back) > 7.0, "{} text", t.name);
                assert!(contrast(dim(), back) > 3.9, "{} dim {}", t.name, contrast(dim(), back));
                assert!(contrast(accent(), back) > 3.0, "{} accent", t.name);
            }
            assert!(contrast(faint(), surface()) > 2.2, "{} faint {}", t.name, contrast(faint(), surface()));
        }
        assert!(GROUP_COLORS.len() == 8 && GROUP_COLORS.iter().all(|c| contrast(c.1, ink(c.1)) > 4.5));
        set_theme(3, Some(0x123456));
        assert_eq!((bg(), accent()), (THEMES[3].bg, 0x123456));
        set_theme(99, None);
        assert_eq!((bg(), accent(), tint()), (0x17181c, 0x2fe39b, 0x222429));
        assert_eq!(["#ff7a3d", "ff7a3d", "#f73", " #F73 "].map(parse_color), [Some(0xff7a3d), Some(0xff7a3d), Some(0xff7733), Some(0xff7733)]);
        assert!(["", "#", "#ff", "+f7a3d", "#ff7a3d0", "red", "é#1"].iter().all(|s| parse_color(s).is_none()));
    }

    /// One number for everything that can be hit and every rectangle, with none of the newer features in use.
    fn plain(width: i32, height: i32, dpi: u32, tabs: usize, vpn: bool) -> (RECT, RECT, Option<RECT>, u64) {
        let mut v = view(&[]);
        (v.width, v.height, v.dpi, v.active) = (width, height, dpi, tabs / 2);
        v.tabs = (0..tabs).map(|_| tab("Tab")).collect();
        (v.vpn, v.insecure, v.logo) = (vpn.then_some(VpnLight::On), vpn, Some((1, false)));
        let logo = v.logo_rect();
        v.logo = None;
        v.panel = Some(Panel { title: "", empty: "", scroll: 7, tall: false, sections: vec![], rows: (0..40).map(|i| Row { heading: i == 3, ..Default::default() }).collect() });
        let mut all = format!("{:?}{:?}{:?}{:?}", v.list_rect(), v.find_rect(), v.drop_down_rect(5), (v.vpn_anchor(), v.menu_anchor(), v.more_rect()));
        for y in (0..height).step_by(3) {
            all.extend((0..width).step_by(3).map(|x| format!("{:?}", v.hit(x, y))));
        }
        (v.page_rect(), v.edit_rect(), logo, all.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3)))
    }

    /// Without the newer features the window is as it was before there were any. These numbers were made with that version.
    #[test]
    fn plain_windows_stay_the_same() {
        for ((w, h, dpi, tabs, vpn), page, edit, logo, all) in [
            ((420, 300, 96, 1, false), [0, 86, 420, 300], [136, 54, 264, 74], None, 0x575bbe7d303747cc),
            ((420, 300, 96, 12, true), [0, 86, 420, 300], [158, 54, 208, 74], None, 0xe3c2b5481dbfb2f0),
            ((900, 620, 96, 5, true), [0, 86, 900, 620], [158, 54, 688, 74], Some([156, 132, 744, 503]), 0xdf768c6b17fb6930),
            ((1280, 820, 96, 1, false), [0, 86, 1280, 820], [136, 54, 1124, 74], Some([219, 148, 1061, 679]), 0xc1c1f43b3baca37f),
            ((1280, 820, 144, 7, true), [0, 129, 1280, 820], [237, 81, 962, 111], Some([268, 190, 1011, 658]), 0xbb5378c564f972fd),
            ((1920, 1040, 144, 40, false), [0, 129, 1920, 1040], [204, 81, 1686, 111], Some([448, 208, 1471, 852]), 0x5afbc17517fba073),
            ((3440, 1390, 96, 3, true), [0, 86, 3440, 1390], [158, 54, 3228, 74], Some([1075, 264, 2365, 1077]), 0x98ae6565dec7759),
        ] {
            let r = |[left, top, right, bottom]: [i32; 4]| RECT { left, top, right, bottom };
            assert_eq!(plain(w, h, dpi, tabs, vpn), (r(page), r(edit), logo.map(r), all), "{w} {h}");
        }
    }

    /// Every combination of the newer features, in several sizes.
    fn many(mut test: impl FnMut(&mut View)) {
        for (w, h, dpi) in [(420, 300, 96), (404, 261, 96), (900, 620, 96), (1920, 1040, 96), (630, 450, 144), (1920, 1040, 144), (1050, 750, 240)] {
            for bits in 0..64 {
                let on = |bit: i32| bits & 1 << bit != 0;
                let mut v = full(w, h, dpi, on(0));
                if !on(1) { v.side.clear(); }
                if !on(2) { v.side_open = None; }
                v.split = match (on(3), on(4)) { (true, side) => Some(side), _ => None };
                if on(4) { v.workspace = None; }
                if on(5) { (v.dials, v.dial_add, v.partner_blank) = (vec![], false, Some(Default::default())); }
                if bits == 30 { v.dials.extend((0..30).map(|_| DialView { title: String::new(), icon: None })); }
                test(&mut v);
            }
        }
    }

    fn overlap(a: RECT, b: RECT) -> bool {
        a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
    }

    #[test]
    fn nothing_overlaps_and_everything_can_be_hit() {
        many(|v| {
            let mut hits = vec![Hit::Plus, Hit::Workspace, Hit::Back, Hit::Forward, Hit::Reload, Hit::Star, Hit::Key, Hit::PopUps, Hit::Vpn, Hit::Shield, Hit::Menu, Hit::Field, Hit::SearchBox, Hit::Engine,
                Hit::SideAdd, Hit::PanelReload, Hit::PanelOut, Hit::PanelClose, Hit::DialAdd, Hit::Partner];
            hits.extend((0..v.tabs.len()).flat_map(|i| [Hit::Tab(i), Hit::Close(i)]));
            hits.extend((0..v.groups.len()).map(Hit::Group));
            hits.extend((0..v.side.len()).map(Hit::Side));
            hits.extend((0..v.dials.len()).map(Hit::Dial));
            hits.extend((0..3).map(Hit::Addon).chain([Hit::Addons, Hit::Offer]));
            hits.extend((0..v.mark_rects().len()).map(Hit::Mark));
            let shown: Vec<_> = hits.into_iter().map(|h| (h, v.hit_rect(h))).filter(|(_, r)| r.right > r.left).collect();
            let what = format!("{}x{} at {}, column {}, split {:?}, side {}, panel {:?}", v.width, v.height, v.dpi, v.vertical, v.split, v.side.len(), v.side_open);
            for (i, &(h, r)) in shown.iter().enumerate() {
                let hit = v.hit((r.left + r.right) / 2, (r.top + r.bottom) / 2);
                // The active tab keeps its close button even when it is small, and the address field its star.
                assert!(hit == h || matches!((h, hit), (Hit::Tab(a), Hit::Close(b)) if a == b && r.right - r.left < v.s(70)) || (h, hit) == (Hit::Field, Hit::Star) && r.right - r.left < v.s(70)
                    || (h, hit) == (Hit::Field, Hit::Offer) && r.right - r.left < v.s(480), "{h:?} gives {hit:?}: {what}");
                assert_eq!(v.anchor(h), (r.left, r.bottom));
                assert!(r.left >= 0 && r.top >= 0 && r.right <= v.width && r.bottom <= v.height, "{h:?} {r:?} is outside: {what}");
                for &(other, o) in &shown[i + 1..] {
                    let inside = matches!((h, other), (Hit::Tab(a), Hit::Close(b)) if a == b) || matches!((h, other), (Hit::Star | Hit::Key | Hit::PopUps, Hit::Field)) || matches!((h, other), (Hit::Field, Hit::Offer));
                    assert!(inside || !overlap(r, o), "{h:?} {r:?} and {other:?} {o:?}: {what}");
                }
            }
            assert!(shown.iter().any(|s| s.0 == Hit::Tab(v.active)) || v.vertical, "{what}");
        });
    }

    #[test]
    fn pages_never_overlap_or_turn_negative() {
        many(|v| {
            let all = [v.page_rect(), v.partner_rect(), v.side_page_rect()];
            for (i, r) in all.iter().enumerate() {
                let there = [true, v.split.is_some(), v.side_open.is_some()][i];
                assert!(if there { r.right > r.left && r.bottom > r.top } else { *r == RECT::default() }, "{all:?}");
                assert!(!there || r.left >= v.side_width() + v.column_width() && r.right <= v.width && r.bottom == v.height);
                assert!(!all[i + 1..].iter().any(|o| overlap(*r, *o)), "{all:?}");
            }
            assert!(v.logo_rect().is_none_or(|l| l.left >= all[0].left && l.right <= all[0].right && l.top >= all[0].top && l.bottom <= all[0].bottom));
        });
        let mut v = full(420, 300, 144, true);
        for (w, h) in [(420, 300), (100, 100), (0, 0)] {
            (v.width, v.height) = (w, h);
            assert!([v.page_rect(), v.partner_rect(), v.side_page_rect(), v.list_rect()].iter().all(|r| r.right >= r.left && r.left >= 0), "{w}");
            v.hit(5, 5);
        }
        v.fullscreen = true;
        (v.width, v.height) = (800, 600);
        assert_eq!((v.page_rect(), v.partner_rect(), v.side_page_rect()), (rect(0, 0, 800, 600), RECT::default(), RECT::default()));
    }

    /// The live pages stay untouched, and nothing else does.
    #[test]
    fn draws_all_but_the_pages() {
        const UNDER: u32 = 0x0123fe;
        many(|v| {
            if v.width > 700 {
                return;
            }
            let blank = |on: bool| on.then(|| ("Drakonyx".to_string(), "Hint".to_string()));
            for live in 0..4 {
                (v.blank, v.partner_blank, v.side_blank) = (blank(live != 0), blank(live == 2), (live == 3).then(|| "Loading…".into()));
                let mut pages = vec![];
                if live != 0 { pages.push(v.page_rect()); } // drawn by Drakonyx
                if live == 2 { pages.push(v.partner_rect()); }
                if live == 3 { pages.push(v.side_page_rect()); }
                let all = [v.page_rect(), v.partner_rect(), v.side_page_rect()];
                for (i, c) in pixels(v, UNDER).iter().enumerate() {
                    let (x, y) = (i as i32 % v.width, i as i32 / v.width);
                    let page = all.iter().find(|r| x >= r.left && x < r.right && y >= r.top && y < r.bottom);
                    assert_eq!(page.is_some_and(|p| !pages.contains(p)), *c == UNDER, "{x} {y}, {live}");
                }
            }
        });
    }

    fn within(a: RECT, b: RECT) -> bool {
        a.left >= b.left && a.right <= b.right && a.top >= b.top && a.bottom <= b.bottom
    }

    #[test]
    fn new_tabs_have_a_search_box() {
        many(|v| for private in [false, true] {
            v.logo = Some((1, private));
            let (n, p) = (v.new_tab(), v.page_rect());
            let what = format!("{}x{} at {}, {p:?}, private {private}", v.width, v.height, v.dpi);
            let line = |y: Option<i32>| y.map(|y| RECT { top: y, bottom: y + v.s(24), ..p });
            let parts: Vec<RECT> = [n.logo, line(n.heading), line(n.hint), n.search].into_iter().flatten().chain(n.tiles.iter().copied()).collect();
            for (i, a) in parts.iter().enumerate() {
                assert!(within(*a, p), "{a:?}: {what}");
                assert!(!parts[i + 1..].iter().any(|b| overlap(*a, *b)), "{a:?}: {what}");
            }
            assert_eq!(n.search.is_some(), p.right - p.left >= v.s(232) && p.bottom - p.top >= v.s(62), "{what}");
            v.typing_on_top = true;
            let (top, list) = (v.edit_rect(), v.drop_down_rect(3));
            assert!(within(top, v.field_rect()) && list.top == v.field_rect().bottom + v.s(4));
            v.typing_on_top = false;
            match n.search {
                Some(b) => {
                    let (e, list) = (v.edit_rect(), v.drop_down_rect(3));
                    assert!(within(e, v.hit_rect(Hit::SearchBox)) && e.right - e.left >= v.s(80), "{e:?}: {what}");
                    assert_eq!((list.left, list.right, list.top), (b.left, b.right, b.bottom + v.s(4)));
                    assert_eq!((v.hit(e.left, e.top), v.hit(b.left + v.s(12), e.top)), (Hit::SearchBox, Hit::Engine));
                }
                None => assert_eq!((v.edit_rect(), v.drop_down_rect(3)), (top, list)),
            }
        });
        let mut v = full(1280, 800, 96, false);
        settings(&mut v);
        assert!(within(v.edit_rect(), v.field_rect()) && v.logo_rect().is_none());
    }

    #[test]
    fn a_page_that_stopped_working_has_a_button() {
        many(|v| {
            (v.logo, v.again) = (None, false);
            assert_eq!(v.hit_rect(Hit::Again), RECT::default());
            v.again = true;
            let (b, p) = (v.hit_rect(Hit::Again), v.page_rect());
            assert!(b == RECT::default() || within(b, p) && v.hit((b.left + b.right) / 2, (b.top + b.bottom) / 2) == Hit::Again, "{b:?} in {p:?}");
            assert!(b != RECT::default() || p.right - p.left < v.s(120) || p.bottom - p.top < v.s(150), "no button in {p:?}");
            v.blank = None; // the page is back
            assert_eq!(v.hit_rect(Hit::Again), RECT::default());
        });
    }

    #[test]
    fn pinned_tabs_are_small_and_stay() {
        let mut v = view(&[]);
        v.tabs = (0..5).map(|i| TabView { pinned: i < 2, ..tab("Tab") }).collect();
        let widths = |v: &View| (0..v.tabs.len()).map(|i| v.hit_rect(Hit::Tab(i))).map(|r| r.right - r.left).collect::<Vec<_>>();
        assert_eq!(widths(&v), [39, 39, 227, 227, 227]);
        let mid = |r: RECT| ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        assert_eq!((v.close_rect(0, v.hit_rect(Hit::Tab(0))), v.hit_rect(Hit::Close(1))), (None, RECT::default()));
        assert!(v.hit_rect(Hit::Close(2)) != RECT::default());
        v.tabs.extend((0..35).map(|_| tab("Tab")));
        assert!(widths(&v)[1] == 39 && widths(&v)[2] < 30);
        v.tabs.extend((0..25).map(|_| tab("Tab")));
        assert!(widths(&v)[1] < 39 && widths(&v)[1] >= widths(&v)[2] && v.hit_rect(Hit::Tab(64)).right <= v.width);
        v.tabs.truncate(2); // only pinned ones
        assert_eq!(widths(&v), [39, 39]);
        v.vertical = true;
        let r = v.hit_rect(Hit::Tab(1));
        assert_eq!((r.right - r.left, v.hit(r.right - 16, mid(r).1), v.hit_rect(Hit::Close(1))), (COLUMN - 17, Hit::Tab(1), RECT::default()));
    }

    #[test]
    fn buttons_in_the_address_field() {
        let mut v = view(&[]);
        for (width, dpi, bits) in [420, 470, 520, 1000].iter().flat_map(|w| [96, 144, 240].iter().flat_map(move |d| (0..32).map(move |b| (*w, *d, b)))) {
            (v.width, v.dpi, v.key, v.pop_ups) = (width * dpi as i32 / 96, dpi, bits & 1 != 0, if bits & 2 != 0 { 12 } else { 0 });
            (v.insecure, v.vpn) = (bits & 4 != 0, (bits & 8 != 0).then_some(VpnLight::On));
            v.addons.offer = (bits & 20 == 16).then_some(Offering::Add);
            let there: Vec<_> = [Hit::Offer, Hit::PopUps, Hit::Key, Hit::Star].into_iter().map(|h| (h, v.hit_rect(h))).filter(|(_, r)| r.right > r.left).collect();
            let (e, f) = (v.edit_rect(), v.field_rect());
            let mut left = e.right;
            for (h, r) in &there {
                assert!(r.left >= left && within(*r, f), "{h:?} {width} {dpi} {bits}");
                assert_eq!(v.hit(r.left + 1, r.top + 1), *h);
                left = r.right;
            }
            assert!(e.right - e.left >= v.s(24) || there.len() == 1, "{e:?} {width} {dpi} {bits}");
            assert!(width < 1000 || there.len() == 1 + (bits & 1) + (bits >> 1 & 1) + (bits & 20 == 16) as usize);
        }
    }

    #[test]
    fn extensions_leave_room_for_the_address() {
        let mut v = view(&[]);
        for (width, dpi, vpn, offer) in (420..1400).step_by(20).flat_map(|w| [96, 120, 144, 192].into_iter().flat_map(move |d| (0..4).map(move |b| (w, d, b & 1 != 0, b & 2 != 0)))) {
            (v.width, v.dpi, v.vpn) = (width * dpi as i32 / 96, dpi, vpn.then_some(VpnLight::On));
            v.addons = AddonsView { offer: offer.then_some(Offering::Added), ..Default::default() };
            let before = v.field_rect();
            v.addons.pinned = (0..30).map(|i| (format!("E{i}"), None)).collect();
            assert_eq!((v.field_rect(), v.pinned_shown()), (before, 0)); // none installed
            v.addons.any = true;
            let (f, shown) = (v.field_rect(), v.pinned_shown());
            assert!((v.addons_show() || width < 460) && f.left == before.left && (shown == 0 || f.right - f.left >= v.s(FIELD) + v.offer_width()), "{width} {dpi} {f:?}");
            assert!(width < 900 || shown >= 3, "{width} {dpi} {shown}");
            if !v.addons_show() {
                continue;
            }
            assert!(!offer || v.offer_width() > 0 || width < 460, "{width} {dpi}");
            let row: Vec<_> = (0..shown).map(Hit::Addon).chain([Hit::Addons, if vpn { Hit::Vpn } else { Hit::Shield }]).map(|h| (h, v.hit_rect(h))).collect();
            assert!(row[0].1.left >= f.right && row.windows(2).all(|w| w[0].1.right <= w[1].1.left));
            assert!(row.iter().all(|(h, r)| v.hit(r.left, r.top) == *h && v.hit(r.right - 1, r.bottom - 1) == *h));
            assert!(v.hit_rect(Hit::Addon(shown)).left >= v.hit_rect(Hit::Addon(shown)).right && v.tip(Hit::Addons).is_some());
        }
    }

    #[test]
    fn settings_have_sections_and_controls() {
        for (w, h, dpi) in [(1280, 800, 96), (1920, 700, 144), (780, 300, 96), (420, 300, 96), (1280, 9000, 96)] {
            let mut v = view(&[]);
            (v.width, v.height, v.dpi) = (w, h, dpi);
            settings(&mut v);
            let l = v.list_rect();
            let wide = w >= v.s(760);
            assert_eq!(v.section_rects().len(), if wide { 5 } else { 0 });
            assert!(l.left >= 0 && l.right <= w && v.find_field().left >= l.left);
            for i in 0..5 {
                v.show_section(i);
                let at = v.hit_rect(Hit::Row(i * 6));
                assert!(at.bottom - at.top == v.s(TALL_ROW) && (at.top == l.top || !wide && i == 4));
                assert!(!wide || v.section() == i);
                for (n, r) in v.section_rects().into_iter().enumerate().filter(|(_, r)| r.right > r.left) {
                    assert!(r.left >= 0 && r.right < l.left && r.bottom <= h && v.hit(r.left + 9, r.top + 9) == Hit::Section(n));
                }
                assert!(!wide || v.section_rects()[i].right > 0, "{w} {h} {i}");
                let scroll = v.panel.as_ref().unwrap().scroll;
                v.scroll_panel(0);
                assert_eq!(v.panel.as_ref().unwrap().scroll, scroll);
            }
            v.show_section(0);
            assert_eq!(v.hit(l.right - 9, l.top + v.s(TALL_ROW) + 9), Hit::Row(1)); // a switch
            v.scroll_panel(4);
            assert_eq!(v.hit(l.right - 9, l.top + 9), if v.panel.as_ref().unwrap().scroll > 0 { Hit::Remove(4) } else { Hit::None });
            assert_eq!((v.hit_rect(Hit::Remove(1)), v.hit_rect(Hit::Remove(4)).right), (RECT::default(), l.right));
            v.show_section(99);
            v.panel.as_mut().unwrap().rows.truncate(3); // a search
            v.scroll_panel(0);
            v.show_section(4);
            assert_eq!(v.section(), 0);
        }
    }

    fn welcome_page(width: i32, height: i32, dpi: u32) -> View {
        let mut v = view(&[]);
        (v.width, v.height, v.dpi, v.fonts, v.logo) = (width, height, dpi, Fonts::new(dpi), Some((1, false)));
        let mut rows: Vec<Row> = (0..6).map(|i| Row { title: format!("Choice {i}"), control: Control::Switch(i % 2 == 0), ..Default::default() }).collect();
        rows.push(Row { control: Control::Button("Start browsing".into()), ..Default::default() });
        v.panel = Some(Panel { title: WELCOME, empty: "", scroll: 0, tall: true, sections: vec![], rows });
        v
    }

    #[test]
    fn the_welcome_page_fits_and_works_with_keys() {
        for (w, h, dpi) in [(1280, 820, 96), (1920, 1230, 144), (3440, 1390, 96), (700, 520, 96), (420, 300, 96), (630, 450, 144), (420, 1200, 96)] {
            let mut v = welcome_page(w, h, dpi);
            let (page, l, logo) = (v.page_rect(), v.list_rect(), v.logo_rect());
            assert!(l.left >= page.left && l.right <= page.right && l.top >= page.top + v.s(76) && l.bottom == page.bottom, "{w} {h}");
            assert!(logo.is_none_or(|r| within(r, page) && r.bottom <= l.top - v.s(68)));
            assert_eq!(logo.is_some(), h >= 820 * dpi as i32 / 96, "{w} {h}");
            assert!(logo.is_none() || v.most_scroll() <= 0);
            assert_eq!(v.chosen_row(), None);
            // Every row can be reached, is then in sight, and is what a click there means.
            for i in (0..7).chain(0..7) {
                v.step(1);
                let (n, x, y) = v.chosen_row().unwrap();
                let (row, scroll) = (v.row(), v.panel.as_ref().unwrap().scroll);
                let top = l.top + i as i32 * row - scroll;
                assert!(n == i && x > l.left && x < l.right && y > top && y < top + row, "{w} {h} {i}");
                assert!(top >= l.top && top + row <= l.bottom, "{w} {h} {i}");
                assert_eq!(v.hit((l.left + l.right) / 2, top + row / 2), Hit::Row(i));
                assert_eq!(v.hit(l.left + 2, top + row / 2), if i == 6 { Hit::None } else { Hit::Row(i) }); // beside the button
            }
            v.step(1);
            v.step(-1);
            assert_eq!(v.chosen, Some(6));
            v.panel = None;
            assert_eq!(v.chosen_row(), None);
        }
    }

    #[test]
    fn the_column_scrolls_by_rows() {
        let mut v = full(900, 400, 96, true);
        v.groups.clear();
        v.tabs = (0..30).map(|i| tab(&i.to_string())).collect();
        v.active = 20;
        let shown = |v: &View| (0..30).filter(|i| v.anchor(Hit::Tab(*i)).1 > 0).collect::<Vec<_>>();
        assert_eq!(shown(&v)[0], 0);
        v.reveal_tab();
        assert_eq!(shown(&v).last(), Some(&20));
        v.scroll_tabs(1);
        assert_eq!(shown(&v).last(), Some(&21));
        v.scroll_tabs(99);
        assert_eq!(shown(&v).last(), Some(&29));
        assert!(v.anchor(Hit::Plus).1 <= v.height);
        v.scroll_tabs(-99);
        assert_eq!((shown(&v)[0], v.tab_scroll), (0, 0));
        v.tab_scroll = 29;
        v.tabs.truncate(3); // tabs were closed
        assert_eq!(shown(&v), [0, 1, 2]);
        assert!(v.over_tabs(60, 200) && !v.over_tabs(20, 200) && !v.over_tabs(500, 200) && !v.over_tabs(500, 10));
        v.vertical = false;
        assert!(v.over_tabs(500, 10) && !v.over_tabs(60, 200));
    }

    #[test]
    fn collapsed_groups_hide_all_but_the_active_tab() {
        let mut v = full(1600, 900, 96, false);
        let there = |v: &View, h| v.hit_rect(h).right > 0;
        assert!(there(&v, Hit::Group(1)) && !there(&v, Hit::Tab(3)) && !there(&v, Hit::Tab(4)) && !there(&v, Hit::Group(3)));
        v.active = 4;
        assert!(!there(&v, Hit::Tab(3)) && there(&v, Hit::Tab(4)));
        v.groups[1].collapsed = false;
        assert!(there(&v, Hit::Tab(3)));
        v.tabs[0].group = Some(77); // a group that is no longer there
        assert!(there(&v, Hit::Tab(0)));
    }

    /// Pinned 1 and 2, then 3, Raids with 4 and 5, Work with 6 and 7 folded, 8, a group without a name with 9, and 10.
    fn dragging(width: i32, height: i32, dpi: u32, vertical: bool) -> View {
        let mut v = full(width * dpi as i32 / 96, height * dpi as i32 / 96, dpi, vertical);
        v.tabs.insert(0, TabView { icon: Icon::from_png(&test_png(32, 0xff30b060)), ..tab("Pinned") });
        v.tabs.insert(1, tab("Pinned too"));
        v.tabs.push(tab("Last"));
        for (t, id) in v.tabs.iter_mut().zip(1..) {
            t.id = id;
            t.pinned = id < 3;
        }
        // 8 is one of two after Work; the other one goes.
        v.tabs.remove(8);
        v.tabs.iter_mut().zip(1..).for_each(|(t, id)| t.id = id);
        (v.active, v.split, v.partner, v.side_open) = (2, None, None, None);
        v
    }

    fn everywhere(mut test: impl FnMut(&mut View)) {
        for vertical in [false, true] {
            for dpi in [96, 144] {
                for extras in [true, false] {
                    let mut v = dragging(1500, 700, dpi, vertical);
                    if !extras {
                        (v.workspace, v.side_on) = (None, false);
                        v.side.clear();
                    }
                    test(&mut v);
                }
            }
        }
    }

    /// A point this many percent along a tab or a name.
    fn along(v: &View, h: Hit, percent: i32) -> (i32, i32) {
        let r = v.hit_rect(h);
        assert!(r.right > r.left, "{h:?} doesn't show");
        let part = |a: i32, b: i32, on: bool| if on { a + (b - a) * percent / 100 } else { (a + b) / 2 };
        (part(r.left, r.right, !v.vertical), part(r.top, r.bottom, v.vertical))
    }

    fn land(v: &View, held: Held, (x, y): (i32, i32)) -> Option<Landing> { v.landing(held, (0, 0), x, y, false) }

    fn slot(before: u32, group: u32, pinned: bool) -> Option<Landing> {
        Some(Landing::Slot { before: (before > 0).then_some(before), group: (group > 0).then_some(group), pinned })
    }

    /// The tabs after letting go there: id, group and whether it is pinned.
    fn landed(v: &View, held: Held, to: Landing) -> Vec<(u32, Option<u32>, bool)> {
        let all = v.tabs.iter().enumerate().map(|(i, t)| (v.holds(held, Line::Tab(i)), (t.id, v.group_of(i).map(|g| g.id), t.pinned)));
        let (mut own, mut rest): (Vec<_>, Vec<_>) = all.partition(|t| t.0);
        let Landing::Slot { before, group, pinned } = to else { panic!("not a slot") };
        if matches!(held, Held::Tab(_)) {
            (own[0].1.1, own[0].1.2) = (group, pinned);
        }
        let at = before.map_or(rest.len(), |id| rest.iter().position(|t| t.1.0 == id).expect("before what is dragged"));
        rest.splice(at..at, own);
        rest.into_iter().map(|t| t.1).collect()
    }

    #[test]
    fn dragged_tabs_land_between_others() {
        everywhere(|v| {
            for (held, over, percent, to) in [
                (10, Hit::Tab(2), 40, slot(3, 0, false)),
                (10, Hit::Tab(2), 60, slot(4, 0, false)),
                (10, Hit::Group(0), 20, slot(4, 0, false)), // before the name
                (10, Hit::Group(0), 80, slot(4, 100, false)), // after it
                (10, Hit::Tab(3), 60, slot(5, 100, false)),
                (10, Hit::Tab(4), 80, slot(6, 100, false)), // over the last one
                (10, Hit::Group(1), 20, slot(6, 0, false)), // past it
                (10, Hit::Group(1), 80, slot(8, 0, false)), // past the hidden ones
                (10, Hit::Tab(8), 80, slot(0, 103, false)),
                (10, Hit::Tab(9), 50, slot(0, 0, false)),
                (3, Hit::Tab(9), 80, slot(0, 0, false)),
                (3, Hit::Group(0), 20, slot(4, 0, false)),
                (4, Hit::Group(0), 20, slot(5, 0, false)), // out of its group, before the name
                (4, Hit::Group(0), 80, slot(5, 100, false)),
                (4, Hit::Tab(4), 80, slot(6, 100, false)),
                (5, Hit::Tab(4), 80, slot(6, 100, false)),
                (5, Hit::Group(1), 20, slot(6, 0, false)),
                (9, Hit::Tab(8), 90, slot(10, 103, false)), // the only one of its group
                (9, Hit::Tab(9), 20, slot(10, 0, false)),
                (9, Hit::Tab(9), 80, slot(0, 0, false)),
                // Pinned ones.
                (3, Hit::Tab(0), 20, slot(1, 0, true)),
                (3, Hit::Tab(0), 80, slot(2, 0, true)),
                (4, Hit::Tab(1), 80, slot(3, 0, true)),
                (3, Hit::Tab(2), 10, slot(4, 0, false)),
                (1, Hit::Tab(1), 80, slot(3, 0, true)),
                (1, Hit::Tab(2), 20, slot(3, 0, false)),
                (1, Hit::Tab(3), 60, slot(5, 100, false)),
                (2, Hit::Tab(0), 20, slot(1, 0, true)),
            ] {
                assert_eq!(land(v, Held::Tab(held), along(v, over, percent)), to, "{held} over {over:?} at {percent}, column {}, {}", v.vertical, v.dpi);
            }
            // Only one is pinned, and it is the dragged one.
            v.tabs[1].pinned = false;
            assert_eq!(land(v, Held::Tab(1), along(v, Hit::Tab(0), 90)), slot(2, 0, true));
            assert_eq!(land(v, Held::Tab(1), along(v, Hit::Tab(1), 20)), slot(2, 0, false));
            // Nothing is pinned.
            v.tabs[0].pinned = false;
            assert_eq!(land(v, Held::Tab(3), along(v, Hit::Tab(0), 10)), slot(1, 0, false));
        });
    }

    #[test]
    fn folded_groups_are_passed_as_one() {
        everywhere(|v| {
            v.active = 6; // the second one of Work, which shows
            let ends = |v: &View| (v.hit_rect(Hit::Group(1)), v.hit_rect(Hit::Tab(6)));
            let (a, b) = ends(v);
            let mid = if v.vertical { (a.top + b.bottom) / 2 } else { (a.left + b.right) / 2 };
            let by = v.s(5);
            let at = |p: i32| if v.vertical { ((a.left + a.right) / 2, p) } else { (p, (a.top + a.bottom) / 2) };
            for held in [Held::Tab(3), Held::Tab(10), Held::Group(100)] {
                assert_eq!(land(v, held, at(mid - by)), slot(6, 0, false));
                assert_eq!(land(v, held, at(mid + by)), slot(8, 0, false));
            }
            // Its own tab stays while the mouse is over its place, and then leaves.
            assert_eq!(land(v, Held::Tab(7), along(v, Hit::Tab(6), 50)), slot(8, 105, false));
            assert_eq!(land(v, Held::Tab(7), along(v, Hit::Tab(7), 20)), slot(8, 0, false));
            assert_eq!(land(v, Held::Tab(7), along(v, Hit::Group(1), 10)), slot(6, 0, false));
            v.active = 5;
            assert_eq!(land(v, Held::Tab(6), along(v, Hit::Tab(5), 50)), slot(7, 105, false));
            assert_eq!(v.landing(Held::Tab(3), (0, 0), along(v, Hit::Tab(5), 50).0, along(v, Hit::Tab(5), 50).1, true), Some(Landing::Onto(6)));
        });
    }

    #[test]
    fn dragged_groups_stay_out_of_others() {
        everywhere(|v| {
            for (held, over, percent, to) in [
                (100, Hit::Tab(0), 10, 3), // never among the pinned ones
                (100, Hit::Tab(2), 20, 3),
                (100, Hit::Tab(4), 50, 6), // over itself
                (100, Hit::Tab(9), 80, 0),
                (103, Hit::Tab(4), 90, 6), // past the middle of Raids
                (103, Hit::Group(0), 50, 4),
                (105, Hit::Group(0), 90, 4),
                (105, Hit::Tab(7), 80, 9),
                (105, Hit::Tab(8), 90, 10),
            ] {
                assert_eq!(land(v, Held::Group(held), along(v, over, percent)), slot(to, 0, false), "{held} over {over:?} at {percent}, column {}, {}", v.vertical, v.dpi);
            }
            let (x, y) = along(v, Hit::Tab(7), 50);
            assert!(matches!(v.landing(Held::Group(100), (0, 0), x, y, true), Some(Landing::Slot { .. })));
        });
    }

    #[test]
    fn resting_on_a_tab_puts_them_together() {
        everywhere(|v| {
            let rest = |v: &View, held, over, percent| { let (x, y) = along(v, over, percent); v.landing(held, (0, 0), x, y, true) };
            for percent in [30, 50, 70] {
                assert_eq!(rest(v, Held::Tab(3), Hit::Tab(7), percent), Some(Landing::Onto(8)));
                assert_eq!(rest(v, Held::Tab(4), Hit::Tab(8), percent), Some(Landing::Onto(9))); // of another group
            }
            assert_eq!(rest(v, Held::Tab(3), Hit::Tab(7), 15), slot(8, 0, false));
            assert_eq!(rest(v, Held::Tab(3), Hit::Tab(7), 85), slot(9, 0, false));
            for (held, over) in [(4, 4), (3, 0), (1, 7), (8, 7)] { // the same group, pinned ones, itself
                assert!(matches!(rest(v, Held::Tab(held), Hit::Tab(over), 50), Some(Landing::Slot { .. })), "{held} {over}");
            }
        });
    }

    #[test]
    fn letting_go_elsewhere_changes_nothing() {
        everywhere(|v| {
            let a = v.tabs_area();
            let (x, y, far) = ((a.left + a.right) / 2, (a.top + a.bottom) / 2, v.s(24));
            for (x, y) in [(a.left - far - 1, y), (a.right + far, y), (x, a.top - far - 1), (x, a.bottom + far)] {
                assert_eq!((land(v, Held::Tab(3), (x, y)), land(v, Held::Group(100), (x, y))), (None, None));
            }
            for (x, y) in [(a.left - far, y), (a.right + far - 1, y), (x, a.top - far), (x, a.bottom + far - 1)] {
                assert!(land(v, Held::Tab(3), (x, y)).is_some() && land(v, Held::Group(100), (x, y)).is_some());
            }
            for held in [Held::Tab(99), Held::Group(99), Held::Group(101)] { // gone, or without tabs
                assert_eq!(land(v, held, (x, y)), None);
            }
            v.fullscreen = true;
            assert_eq!((land(v, Held::Tab(3), (x, y)), v.drag_scroll(y)), (None, 0));
        });
    }

    /// Wherever it goes, groups stay in one piece and pinned tabs first; and over its own place nothing changes.
    #[test]
    fn every_landing_keeps_the_order_sound() {
        for (w, h, more) in [(1500, 700, 0), (420, 300, 0), (420, 300, 30), (900, 420, 60)] {
            for (dpi, vertical) in [(96, false), (96, true), (144, false), (144, true)] {
                let mut v = dragging(w, h, dpi, vertical);
                v.tabs.extend((0..more).map(|i| TabView { id: 20 + i, group: (i % 10 < 4).then_some(4 + i as usize / 10), ..tab("More") }));
                v.groups.extend((0..6).map(|i| GroupView { id: 200 + i, name: "More".into(), color: 0x5fcf80, collapsed: i % 2 == 1 }));
                for active in [2, 5, 6, v.tabs.len() - 1] {
                    v.active = active;
                    v.reveal_tab();
                    let now: Vec<_> = v.tabs.iter().enumerate().map(|(i, t)| (t.id, v.group_of(i).map(|g| g.id), t.pinned)).collect();
                    let (a, rects) = (v.tabs_area(), v.tab_rects());
                    let held = v.tabs.iter().map(|t| Held::Tab(t.id)).chain([100, 105, 103].map(Held::Group));
                    for held in held {
                        for p in (0..if vertical { a.bottom - a.top } else { a.right - a.left }).step_by(7) {
                            let (x, y) = if vertical { (a.left + 30, a.top + p) } else { (a.left + p, 15) };
                            let to = land(&v, held, (x, y)).unwrap();
                            let after = landed(&v, held, to);
                            let mut groups: Vec<_> = after.iter().map(|t| t.1).collect();
                            groups.dedup();
                            let mut once: Vec<_> = groups.iter().flatten().collect();
                            once.sort();
                            assert!(once.windows(2).all(|w| w[0] != w[1]), "{held:?} {to:?} splits a group: {after:?}");
                            assert!(after.windows(2).all(|w| w[0].2 || !w[1].2) && !after.iter().any(|t| t.2 && t.1.is_some()), "{held:?} {to:?}: {after:?}");
                            let own = rects.tabs.iter().enumerate().any(|(i, r)| v.holds(held, Line::Tab(i)) && if vertical { y >= r.top && y < r.bottom } else { x >= r.left && x < r.right });
                            assert!(!own || after == now, "{held:?} {to:?} over its own place, column {vertical}, {dpi}");
                            let Landing::Slot { before, group, pinned } = to else { unreachable!() };
                            let mark = v.mark_at(held, before, group, pinned).unwrap();
                            assert!(if vertical { mark >= a.top && mark <= a.bottom } else { mark >= a.left && mark <= a.right }, "{mark}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn long_columns_scroll_while_dragging() {
        for dpi in [96, 144] {
            let mut v = dragging(900, 400, dpi, true);
            v.tabs.extend((20..50).map(|id| TabView { id, ..tab("More") }));
            let a = v.column();
            let (top, end) = v.column_span(v.lines().len());
            assert_eq!([top, (top + end) / 2, end - 1, a.bottom].map(|y| v.drag_scroll(y)), [0, 0, 1, 1]);
            v.scroll_tabs(5);
            assert_eq!([a.top, top, (top + end) / 2, end - 1].map(|y| v.drag_scroll(y)), [-1, -1, 0, 1]);
            // At the edges it lands beside a line that shows, not among those scrolled out.
            assert_eq!(land(&v, Held::Tab(49), (a.left + 30, a.top)), land(&v, Held::Tab(49), (a.left + 30, top)));
            v.lift = Some(Lift { held: Held::Tab(3), grip: (0, 0), at: (999, end), to: None });
            assert_eq!(v.drag_scroll(end), 0);
            v.lift = None;
            v.scroll_tabs(99);
            assert_eq!([top, end - 1].map(|y| v.drag_scroll(y)), [-1, 0]);
            v.tabs.truncate(3);
            assert_eq!([top, a.bottom].map(|y| v.drag_scroll(y)), [0, 0]);
            v.vertical = false;
            assert_eq!(v.drag_scroll(0), 0);
        }
    }

    /// Set EMBER_PICTURE to a folder to keep the pictures.
    #[test]
    fn draws_what_is_dragged() {
        let _theme = theme_lock();
        let keep = |px: &[u32], v: &View, name: &str| {
            let Some(dir) = std::env::var_os("EMBER_PICTURE") else { return };
            let path = windows::core::HSTRING::from(std::path::Path::new(&dir).join(format!("{name}.png")).as_path());
            let png = windows::core::GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
            unsafe {
                let mut bmp = ptr::null_mut();
                GdipCreateBitmapFromScan0(v.width, v.height, v.width * 4, 0x22009, Some(px.as_ptr() as *const u8), &mut bmp); // 32 bits, no alpha
                GdipSaveImageToFile(Icon(bmp).0 as _, &path, &png, ptr::null());
            }
        };
        let states = [("tab", Held::Tab(3), Hit::Tab(7), 70, false), ("join", Held::Tab(10), Hit::Tab(3), 70, false), ("onto", Held::Tab(3), Hit::Tab(7), 50, true), ("onto-group", Held::Tab(10), Hit::Tab(4), 50, true),
            ("pin", Held::Tab(8), Hit::Tab(0), 70, false), ("pinned", Held::Tab(1), Hit::Tab(1), 70, false), ("group", Held::Group(100), Hit::Tab(7), 70, false), ("folded", Held::Group(105), Hit::Tab(2), 20, false),
            ("nameless", Held::Group(103), Hit::Tab(2), 20, false), ("rest", Held::Tab(5), Hit::Tab(4), 50, false)];
        for (n, theme) in (0..THEMES.len()).enumerate() {
            set_theme(theme, None);
            for (dpi, width, more) in [(96, 1500, 0), (144, 1100, 0), (96, 560, 14)] {
                for vertical in [false, true] {
                    if n > 0 && (dpi, vertical, more) != (96, n % 2 == 1, 0) {
                        continue;
                    }
                    let mut v = dragging(width, if vertical { 620 } else { 130 }, dpi, vertical);
                    v.tabs.extend((0..more).map(|i| TabView { id: 20 + i, ..tab("More") }));
                    v.logo = None; // it moves
                    for &(name, held, over, percent, still) in &states {
                        v.hover = Hit::None;
                        v.lift = None;
                        let plain = pixels(&v, 0x0123fe);
                        let (x, y) = along(&v, over, percent);
                        let to = v.landing(held, (v.s(12), v.s(12)), x, y, still);
                        v.lift = Some(Lift { held, grip: (v.s(12), v.s(12)), at: (x, y), to });
                        let px = pixels(&v, 0x0123fe);
                        keep(&px, &v, &format!("{name}-{}-{dpi}-{width}-{theme}", if vertical { "column" } else { "strip" }));
                        // The line, or the edge of the tab it goes to, in the right colour.
                        let color = match (name, over) { ("join" | "onto-group" | "rest", _) => GROUP_COLORS[0].1, _ => accent() };
                        let count = |px: &[u32]| px.iter().filter(|c| **c == color).count();
                        assert!(count(&px) > count(&plain) || name == "rest", "{name} {dpi} {width} {vertical}: {to:?}");
                        // Only the part with the tabs changes, and the mouse lights nothing up.
                        let a = v.tabs_area();
                        let same = |i: usize| { let (x, y) = (i as i32 % v.width, i as i32 / v.width); x < a.left || x >= a.right || y < a.top || y >= a.bottom };
                        assert!((0..px.len()).all(|i| px[i] == plain[i] || !same(i)), "{name} {dpi} {width} {vertical}");
                        for h in [Hit::Tab(3), Hit::Close(3), Hit::Group(0), Hit::Plus, Hit::Workspace] {
                            v.hover = h;
                            assert!(pixels(&v, 0x0123fe) == px, "{name} {h:?}");
                            if name != "tab" { break; }
                        }
                        // Away from the tabs, and gone meanwhile.
                        v.lift = Some(Lift { held, grip: (0, 0), at: (v.width * 2, v.height * 2), to: None });
                        pixels(&v, 0);
                        v.hover = Hit::None;
                        v.lift = Some(Lift { held: Held::Tab(99), grip: (0, 0), at: (x, y), to: Some(Landing::Slot { before: Some(98), group: Some(97), pinned: false }) });
                        assert!(pixels(&v, 0x0123fe) == plain);
                    }
                }
            }
        }
        set_theme(0, None);
    }

    #[test]
    fn a_pressed_tab_knows_when_it_slips() {
        let mut v = full(1600, 900, 96, false);
        v.active = 4; // in the folded group
        let (held, from) = v.hold(Hit::Tab(5)).unwrap();
        assert_eq!((held, v.held_rect(held)), (Held::Tab(v.tabs[5].id), from));
        v.active = 5;
        assert_ne!(v.held_rect(held), from);
        assert_eq!(v.held_rect(Held::Tab(999)), RECT::default());
        assert!(v.hold(Hit::Plus).is_none());
    }

    #[test]
    fn dropping_on_the_bar() {
        let v = view(&[("One", false), ("Folder", true), ("Two", false)]);
        let r = v.mark_rects();
        let mid = |i: usize| (r[i].left + r[i].right) / 2;
        assert_eq!(v.drop_place(0, 2), Place::Before(0));
        assert_eq!(v.drop_place(mid(1), 0), Place::Into(1));
        assert_eq!(v.drop_place(mid(1) - 1, 1), Place::Before(1)); // not into itself
        assert_eq!(v.drop_place(r[1].right - 1, 0), Place::Before(2));
        assert_eq!(v.drop_place(999, 0), Place::Before(3));
    }

    #[test]
    fn toolbar_makes_room() {
        let mut v = view(&[]);
        let plain = v.edit_rect();
        assert_eq!((v.hit(830, 60), v.hit(860, 60)), (Hit::Field, Hit::Star));
        v.vpn = Some(VpnLight::On);
        v.insecure = true;
        let e = v.edit_rect();
        assert!(e.right < plain.right && e.left > plain.left);
        assert_eq!((v.hit(860, 60), v.hit(910, 60), v.hit(970, 60)), (Hit::Vpn, Hit::Shield, Hit::Menu));
    }

    /// Draws the whole window off screen. Set EMBER_PICTURE to a folder to keep the pictures.
    #[test]
    fn draws_every_state() {
        let _theme = theme_lock();
        let red = Icon::from_png(&test_png(32, 0xffe03030)).unwrap();
        assert!(red.menu_bitmap(16).is_some_and(|b| unsafe { DeleteObject(b.into()).as_bool() }));
        for (n, (light, drop)) in [(VpnLight::On, Some(Place::Into(1))), (VpnLight::Off, Some(Place::Before(1))), (VpnLight::Connecting, None),
            (VpnLight::Failing, Some(Place::Before(3)))].into_iter().enumerate() {
            let mut v = view(&[("One", false), ("Folder", true), ("Two", false)]);
            v.tabs = vec![TabView { title: "Bookmarks".into(), icon: Some(red.clone()), ..Default::default() }];
            v.marks[0].icon = Some(red.clone());
            (v.vpn, v.insecure, v.drop) = (Some(light), n % 2 == 1, drop);
            v.panel = Some(Panel { title: "Site permissions", empty: "", scroll: 0, tall: false, sections: vec![], rows: vec![
                Row { title: "example.com".into(), heading: true, ..Default::default() },
                Row { glyph: "\u{E722}", title: "Camera".into(), detail: "Allowed".into(), ..Default::default() },
                Row { glyph: STAR, icon: Some(red.clone()), title: "With an icon".into(), detail: "a.com".into(), ..Default::default() }] });
            unsafe {
                let mut bmp = ptr::null_mut();
                GdipCreateBitmapFromScan0(v.width, v.height, 0, 0x26200a, None, &mut bmp);
                let bmp = Icon(bmp);
                let mut g = ptr::null_mut();
                GdipGetImageGraphicsContext(bmp.0 as _, &mut g);
                let mut dc = HDC::default();
                GdipGetDC(g, &mut dc);
                v.paint(dc);
                let light = GetPixel(dc, 5, 100);
                GdipReleaseDC(g, dc);
                GdipDeleteGraphics(g);
                assert_eq!(light, colorref(surface()));
                if let Some(dir) = std::env::var_os("EMBER_PICTURE") {
                    let path = windows::core::HSTRING::from(std::path::Path::new(&dir).join(format!("ui{n}.png")).as_path());
                    let png = windows::core::GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
                    GdipSaveImageToFile(bmp.0 as _, &path, &png, ptr::null());
                }
            }
        }
    }}
