//! The settings page.

use super::*;
use ui::Control;

const START: &str = "Get started";
const BLOCKER: &str = "Drakonyx Shield";
const PRIVACY: &str = "Privacy and security";
const PASSWORDS: &str = "Passwords";
const SEARCH: &str = "Search engine";
const LOOK: &str = "Appearance";
const SIDE: &str = "Sidebar and sound";
const SPEED: &str = "Performance";
pub(super) const EXTENSIONS: &str = "Extensions";
const DOWNLOADS: &str = "Downloads";
pub(super) const UPDATES: &str = "Updates";
const ABOUT: &str = "About Drakonyx";

/// The list at the left: (glyph, heading of the rows it stands for).
pub(super) const SECTIONS: &[(&str, &str)] = &[
    ("\u{E80F}", START), ("\u{EA18}", BLOCKER), ("\u{E72E}", PRIVACY), ("\u{E8D7}", PASSWORDS), (addons::PUZZLE, EXTENSIONS), ("\u{E721}", SEARCH), ("\u{E790}", LOOK),
    ("\u{E7FC}", SIDE), ("\u{EC4A}", SPEED), ("\u{E896}", DOWNLOADS),
    ("\u{E895}", UPDATES),
    ("\u{E946}", ABOUT),
];

/// A setting with more than two values, which a click offers in a menu.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Choice {
    // One of several values: see `values`.
    Engine, Theme, Unload, Memory, Cpu, Network, Autoplay, Tracking, NewTab,
    // Lists and actions: see `App::choose`.
    Import, AdSites, PopUpSites, ForgetSites, Lists, Refuse, Vpn, Workspaces, AddToSidebar, RemoveFromSidebar,
}

/// What a setting can be: (name, command that sets it, whether it is that now). Empty for the other choices.
fn values(s: &State, c: Choice) -> Vec<(String, Cmd, bool)> {
    let none = |cmd, now| ("No limit".to_string(), cmd, now);
    match c {
        Choice::Engine => address::ENGINES.iter().enumerate().map(|(i, (name, url))| (name.to_string(), Cmd::Search(i), s.search == *url)).collect(),
        Choice::Theme => ui::THEMES.iter().enumerate().map(|(i, t)| (t.name.to_string(), Cmd::Theme(i), s.theme == i)).collect(),
        Choice::Unload => [("After 1 minute", 60), ("After 5 minutes", 300), ("After 15 minutes", 900), ("After 1 hour", 3600), ("Never", 0)]
            .map(|(name, secs)| (name.to_string(), Cmd::UnloadAfter(secs), s.discard_secs == secs)).into(),
        Choice::Autoplay => [("Allow", autoplay::ALLOW), ("Only without sound", autoplay::QUIET), ("Never", autoplay::NEVER)]
            .map(|(name, rule)| (name.to_string(), Cmd::Autoplay(rule), s.autoplay == rule)).into(),
        Choice::Tracking => [("Standard", false), ("Strict", true)]
            .map(|(name, strict)| (name.to_string(), Cmd::StrictTracking(strict), s.strict_tracking == strict)).into(),
        Choice::NewTab => {
            let its = s.extensions.iter().enumerate().filter(|(_, e)| e.new_tab_page().is_some());
            let its: Vec<_> = its.map(|(i, e)| (format!("{}{}", e.name, if e.on { "" } else { " (off)" }), Cmd::NewTabPage(Some(i)), s.new_tab.as_ref() == Some(&e.id))).collect();
            std::iter::once(("Drakonyx's own".to_string(), Cmd::NewTabPage(None), !its.iter().any(|v| v.2))).chain(its).collect()
        }
        Choice::Memory => {
            let all = limits::total_memory() >> 20;
            let sizes = [1u64, 2, 3, 4, 6, 8, 12, 16].into_iter().map(|gb| gb * 1024).filter(|mb| *mb < all || *mb == s.ram_limit);
            std::iter::once(none(Cmd::RamLimit(0), s.ram_limit == 0))
                .chain(sizes.map(|mb| (format!("{} GB", mb / 1024), Cmd::RamLimit(mb), s.ram_limit == mb))).collect()
        }
        Choice::Cpu => std::iter::once(none(Cmd::CpuLimit(0), s.cpu_limit == 0))
            .chain([10, 20, 30, 50, 75].map(|p| (format!("{p}% of this PC"), Cmd::CpuLimit(p), s.cpu_limit == p))).collect(),
        Choice::Network => std::iter::once(none(Cmd::NetLimit(0), s.net_limit == 0)).chain([1u64, 2, 5, 10, 25, 50, 100].map(|mbit| {
            let kb = mbit * 1_000_000 / 8 / 1024;
            (format!("{mbit} Mbit/s"), Cmd::NetLimit(kb), s.net_limit == kb)
        })).collect(),
        _ => vec![],
    }
}

/// Every row of the page, in the order of `SECTIONS`. The rest is what `State` doesn't tell.
fn rows(s: &State, is_default: bool, vpn: &str, update: &Update) -> Vec<(String, Row, Item)> {
    let mut all = vec![];
    let mut add = |heading: &str, glyph: &'static str, title: &str, detail: &str, control: Control, item: Item|
        all.push((heading.to_string(), Row { glyph, title: title.into(), detail: detail.into(), control, ..Default::default() }, item));
    let on = Control::Switch;
    let button = |text: &str| Control::Button(text.into());
    let some = |n: usize, what: &str| Control::Choice(if n == 0 { "None".into() } else { count(n, what) });
    let now = |c| Control::Choice(values(s, c).into_iter().find(|v| v.2).map_or("Other".into(), |v| v.0));

    add(START, ui::GLOBE, "Default browser", if is_default { "Links from other programs open in Drakonyx." }
        else { "Drakonyx is not your default browser. This opens Windows Settings, where you press \"Set default\"." },
        button(if is_default { "Change" } else { "Make default" }), Item::Do(Cmd::Default));
    add(START, ui::CLOCK, "Open the tabs from last time", "When Drakonyx starts, your tabs come back. If this is off you start with a new tab, and only pinned tabs come back.",
        on(s.restore_tabs), Item::Do(Cmd::RestoreTabs));
    add(START, "\u{E8B5}", "Import from another browser", "Bookmarks and history straight from most other browsers, and passwords from a file that another browser made.",
        button("Import"), Item::Choose(Choice::Import));

    add(BLOCKER, "\u{EA18}", "Block ads and trackers", "Removes most ads, and hidden code that follows you from site to site. A few can slip through.",
        on(s.block_ads), Item::Do(Cmd::BlockAds));
    add(BLOCKER, "\u{E8A7}", "Block pop-ups", "Stops pages from opening windows you didn't ask for.", on(s.block_popups), Item::Do(Cmd::BlockPopUps));
    add(BLOCKER, "\u{E8AD}", "Skip tracking detours", "Links that go by way of a tracker, or to Google's or Bing's copy of a page (AMP), open the real page straight away.",
        on(s.skip_detours), Item::Do(Cmd::Detours));
    add(BLOCKER, "\u{E8FB}", "Sites where ads are allowed", "You turned the shield off on these. Click the shield next to the address of a site to add it.",
        some(s.shields_off.len(), "site"), Item::Choose(Choice::AdSites));
    add(BLOCKER, "\u{E8FB}", "Sites that may open pop-ups", "These may open windows even while pop-ups are blocked.",
        some(s.popup_sites.len(), "site"), Item::Choose(Choice::PopUpSites));
    add(BLOCKER, "\u{E74D}", "Sites to forget when you close them", "Cookies, stored data and history go with their last tab. Click the shield on a site to add it.",
        some(s.forget_sites.len(), "site"), Item::Choose(Choice::ForgetSites));
    add(BLOCKER, "\u{EA37}", "Extra block lists", "Also block cookie notices, social buttons, dangerous sites, or ads in other languages. More lists can break more sites.",
        some(s.lists.len(), "list"), Item::Choose(Choice::Lists));
    add(BLOCKER, "\u{E70F}", "My own rules", "For experts: a text file with rules of your own, written as for uBlock Origin.", button("Open"), Item::Do(Cmd::OwnRules));

    add(PRIVACY, "\u{E72E}", "Always use secure connections (HTTPS)", "Nobody in between can read or change what you see. Drakonyx asks before it opens a site that has no secure connection.",
        on(s.https), Item::Do(Cmd::Https));
    add(PRIVACY, "\u{E928}", "Hide this PC from fingerprinting", "Sites get slightly changed answers about your graphics, sound and hardware. You are harder to recognise, but not invisible.",
        on(s.disguise), Item::Do(Cmd::Disguise));
    add(PRIVACY, "\u{E83D}", "Tracking protection by the web engine", "Also in private tabs. Strict stops more trackers, but some sites and sign-ins may stop working.",
        now(Choice::Tracking), Item::Choose(Choice::Tracking));
    let free = match s.autoplay_sites.len() { 0 => "The shield menu can leave a site out.".into(), n => format!("They always may on {}, as you chose.", count(n, "site")) };
    add(PRIVACY, "\u{E768}", "Videos that start by themselves", &format!("Whether videos and music may play before you click. {free}"),
        now(Choice::Autoplay), Item::Choose(Choice::Autoplay));
    add(PRIVACY, "\u{E7E8}", "Clear browsing data on exit", "Deletes history, cookies and stored files each time you close Drakonyx. You have to sign in to websites again.",
        on(s.clear_on_exit), Item::Do(Cmd::ClearOnExit));
    add(PRIVACY, "\u{E74D}", "Delete browsing data", "Deletes history, cookies and stored files now, and signs you out of websites. Bookmarks and passwords stay.",
        button("Delete…"), Item::Do(Cmd::ClearData));
    add(PRIVACY, "\u{E713}", "Site permissions", "Which sites may use things such as your camera or location. You can change each answer.", button("Open"), Item::Do(Cmd::Permissions));
    let refused: Vec<&str> = PERMISSIONS.iter().filter(|p| s.refused.contains(&p.0)).map(|p| p.1).collect();
    add(PRIVACY, "\u{E8F8}", "Refuse on every site", "What no site gets, without asking you: camera, microphone, location, notifications or reading the clipboard.",
        match refused[..] { [one] => Control::Choice(one.into()), _ => some(refused.len(), "thing") }, Item::Choose(Choice::Refuse));
    add(PRIVACY, "\u{E705}", "NordVPN", "Hides your location and address from websites. Only for Drakonyx, not for other programs, and you need a NordVPN subscription.",
        Control::Choice(vpn.into()), Item::Choose(Choice::Vpn));

    add(PASSWORDS, "\u{E8D7}", "Saved passwords", "See, copy or remove them. Windows encrypts them for your account on this PC.", button("Open"), Item::Do(Cmd::Passwords));
    add(PASSWORDS, "\u{E74E}", "Offer to save passwords", "Drakonyx asks when you sign in somewhere. A change counts for tabs you open from now on.",
        on(s.offer_passwords), Item::Do(Cmd::OfferPasswords));
    add(PASSWORDS, "\u{E8E5}", "Import passwords from a file", "Takes the CSV file that other browsers can export. Anyone can read that file, so delete it afterwards.",
        button("Import…"), Item::Do(Cmd::ImportPasswords));

    for (i, (name, detail, on)) in addons::described(&s.extensions).enumerate() {
        add(EXTENSIONS, addons::PUZZLE, name, &detail, Control::More(on), Item::Do(Cmd::SwitchAddon(i)));
    }
    add(EXTENSIONS, "\u{E710}", "Get more extensions", "Opens the Chrome Web Store. On an extension's page, press \"Add to Drakonyx\" in the address bar.",
        button("Open"), Item::Do(Cmd::ChromeStore));
    add(EXTENSIONS, "\u{E710}", "Opera add-ons", "Another store, which works the same way. Extensions aren't used in private tabs.", button("Open"), Item::Do(Cmd::OperaStore));

    add(SEARCH, ui::SEARCH, "Search with", "Where words you type in the address bar are looked up.", now(Choice::Engine), Item::Choose(Choice::Engine));

    add(LOOK, "\u{E790}", "Theme", "The colours of Drakonyx's own window. Choosing one replaces your own colour.", now(Choice::Theme), Item::Choose(Choice::Theme));
    add(LOOK, "\u{EF3C}", "My own colour", &s.accent.map_or("Use a colour you like in place of the theme's bright one.".into(), |c| format!("Now #{c:06x}. Leave it empty to go back to the theme's.")),
        button("Choose…"), Item::Do(Cmd::Accent));
    add(LOOK, ui::STAR, "Bookmarks bar", "A row of your bookmarks under the address bar. It shows once you have a bookmark.", on(s.bookmarks_bar), Item::Do(Cmd::BookmarksBar));
    add(LOOK, "\u{E90C}", "Tabs on the left", "Lists your tabs in a column at the side, with room for longer names.", on(s.vertical_tabs), Item::Do(Cmd::VerticalTabs));
    add(LOOK, "\u{E7C4}", "Workspaces", "Separate sets of tabs, for example for school and for games.",
        Control::Choice(s.workspaces.get(s.workspace).cloned().unwrap_or_default()), Item::Choose(Choice::Workspaces));
    let light = match s.light_sites.len() { 0 => String::new(), n => format!(" Not on {}, as you chose.", count(n, "site")) };
    add(LOOK, "\u{E708}", "Make all sites dark", &format!("Turns bright pages dark. Some may look odd: you can leave a site out in the menu under More tools.{light}"),
        on(s.dark_pages), Item::Do(Cmd::DarkPages));
    if s.extensions.iter().any(|e| e.new_tab_page().is_some()) {
        add(LOOK, "\u{E7C3}", "New tab page", "Drakonyx's own needs almost no memory. An extension's loads like a website. Private tabs keep Drakonyx's.",
            now(Choice::NewTab), Item::Choose(Choice::NewTab));
    }
    add(LOOK, "\u{E80A}", "Speed dial on new tabs", "Big buttons for your favourite sites on every new tab.", on(s.speed_dial), Item::Do(Cmd::SpeedDial));
    add(LOOK, "\u{E710}", "Add a site to the speed dial", "It gets a button of its own on new tabs.", button("Add…"), Item::Do(Cmd::AddDial));

    add(SIDE, "\u{E89F}", "Sidebar", "A strip at the left edge with apps such as Discord, which open next to your page.", on(s.sidebar), Item::Do(Cmd::Sidebar));
    add(SIDE, "\u{E710}", "Add to the sidebar", "Chat, music and video sites, or any website you like.", some(s.side_apps.len(), "app"), Item::Choose(Choice::AddToSidebar));
    if !s.side_apps.is_empty() {
        add(SIDE, "\u{E74D}", "Remove from the sidebar", "Takes an app away. You stay signed in to its website.", button("Remove"), Item::Choose(Choice::RemoveFromSidebar));
    }
    add(SIDE, "\u{E767}", "Sounds", "Small sounds when you type, and when you open, close or switch tabs.", on(s.sounds), Item::Do(Cmd::Sounds));

    add(SPEED, "\u{E823}", "Free memory from idle tabs", "A tab you haven't used for this long is emptied, and loads again when you open it. Tabs with sound or typed text are left alone. If Windows runs low on memory, this happens sooner, even with Never.",
        now(Choice::Unload), Item::Choose(Choice::Unload));
    add(SPEED, "\u{E964}", "Memory limit", "Over the limit, the tabs you left longest ago are emptied. Tabs in use are not, so Drakonyx can still go over it.",
        now(Choice::Memory), Item::Choose(Choice::Memory));
    add(SPEED, "\u{E950}", "CPU limit", "Leaves computing power for games. With a low limit, videos and heavy pages can stutter.", now(Choice::Cpu), Item::Choose(Choice::Cpu));
    add(SPEED, "\u{E968}", "Network limit", "The most that all pages and downloads in Drakonyx may use together. Other programs are not limited.",
        now(Choice::Network), Item::Choose(Choice::Network));
    add(SPEED, "\u{E9D9}", "Memory and CPU by tab", "Shows what each page uses right now. At least one page has to be open.", button("Open"), Item::Do(Cmd::TaskManager));

    add(DOWNLOADS, "\u{E792}", "Ask where to save each file", "Before a download starts, you choose its folder and name. If this is off, files go straight to your downloads folder.",
        on(s.ask_where), Item::Do(Cmd::AskWhere));
    add(DOWNLOADS, "\u{E8DE}", "Downloads folder", &match &s.download_dir {
        Some(d) => format!("Files go to {} unless you choose another place.", d.display()),
        None => "Files go to the Downloads folder of Windows unless you choose another place.".into(),
    }, button("Change…"), Item::Do(Cmd::DownloadFolder));
    add(DOWNLOADS, "\u{E838}", "Your downloads", "Opens the downloads folder. On a page, Ctrl+J shows the latest downloads.", button("Open"), Item::Do(Cmd::OpenDownloads));

    let (told, does) = match update {
        Update::NotSetUp => ("Updates aren't set up in this version yet.".into(), ("Check", Cmd::CheckUpdate)),
        Update::Idle => ("Drakonyx has not looked for a newer version yet.".into(), ("Check now", Cmd::CheckUpdate)),
        Update::UpToDate(_) => ("You have the newest version.".into(), ("Check again", Cmd::CheckUpdate)),
        Update::Checking => ("Looking for a newer version…".into(), ("Check now", Cmd::CheckUpdate)),
        Update::Downloading(p) => (format!("Downloading the newer version: {p}%"), ("Check now", Cmd::CheckUpdate)),
        Update::Ready { version, .. } => (format!("Drakonyx {version} is ready. Drakonyx closes, updates and opens again with your tabs. Private tabs are lost."), ("Update now", Cmd::InstallUpdate)),
        Update::Failed(text) => (text.clone(), ("Try again", Cmd::CheckUpdate)),
    };
    add(UPDATES, "\u{E895}", "Update Drakonyx", &told, button(does.0), Item::Do(does.1));
    add(UPDATES, "\u{E777}", "Update by itself", "Installs a downloaded update when you next start Drakonyx. Only updates signed by the maker of Drakonyx are accepted.",
        on(s.auto_update), Item::Do(Cmd::AutoUpdate));

    add(ABOUT, "\u{E946}", concat!("Drakonyx ", env!("CARGO_PKG_VERSION")), "The version you have, and what Drakonyx is made of.", button("Details"), Item::Do(Cmd::About));
    add(ABOUT, "\u{E76E}", "Show the welcome page", "The first choices once more, as when you started Drakonyx for the first time.", button("Open"), Item::Do(Cmd::Welcome));
    add(ABOUT, "\u{E8A5}", "Source code and licences", "Drakonyx is free software under the GNU GPL, version 3, and comes without any warranty. Opens its page on GitHub.", button("Open"), Item::Do(Cmd::Source));
    all
}

/// The rows that have every word of the query (lower case) in their title, detail or heading.
fn found(mut all: Vec<(String, Row, Item)>, query: &str) -> Vec<(String, Row, Item)> {
    all.retain(|(heading, r, _)| history::matches(query, "", &format!("{} {} {heading}", r.title, r.detail)));
    all
}

/// The welcome page: some of the settings, described for someone new, and the button that ends it.
fn welcome(all: Vec<(String, Row, Item)>) -> Vec<(Row, Item)> {
    const PICKED: [(&str, &str); 6] = [
        ("Search with", "Where Drakonyx looks up the words you type."),
        ("Theme", "The colours of Drakonyx's own window."),
        ("Tabs on the left", "On: a column at the side. Off: a row along the top."),
        ("Block ads and trackers", "Removes most ads, and hidden code that follows you from site to site."),
        ("Import from another browser", "Brings your bookmarks, history and passwords with you."),
        ("Default browser", "Opens Windows Settings, where you make the choice."),
    ];
    let mut rows: Vec<_> = all.into_iter().filter_map(|(_, r, item)| {
        let at = PICKED.iter().position(|p| p.0 == r.title)?;
        Some((at, (Row { detail: PICKED[at].1.into(), ..r }, item)))
    }).collect();
    rows.sort_by_key(|r| r.0);
    rows.into_iter().map(|r| r.1).chain([(Row { control: Control::Button("Start browsing".into()), ..Default::default() }, Item::Do(Cmd::NewTab))]).collect()
}

/// The page is made afresh all the time, but asking Windows takes a while.
fn is_default() -> bool {
    thread_local!(static KNOWN: Cell<Option<(Instant, bool)>> = const { Cell::new(None) });
    match KNOWN.get() {
        Some((at, known)) if at.elapsed() < Duration::from_secs(2) => known,
        _ => {
            let known = setup::is_default();
            KNOWN.set(Some((Instant::now(), known)));
            known
        }
    }
}

impl App {
    /// The rows of the page: (heading, row, what a click does).
    pub(super) fn settings_rows(&self, query: &str) -> Vec<(String, Row, Item)> {
        let vpn = match self.vpn_status() {
            None if self.linking => "Linking…",
            None => "Not linked",
            Some(Status::Off) => "Off",
            Some(Status::On(_)) => "Connected",
            Some(Status::Connecting) => "Connecting…",
            Some(Status::Failing) => "Can't connect",
        };
        let mut all = found(rows(&self.state, is_default(), vpn, &self.update), query);
        self.picture_rows(&mut all);
        all
    }

    pub(super) fn welcome_rows(&self) -> Vec<(Row, Item)> {
        welcome(self.settings_rows(""))
    }

    /// Offers the values of a setting in a menu, at the mouse if no place is given.
    pub(super) fn choose(&mut self, c: Choice, place: Option<POINT>) {
        let (mut at, mut area) = (POINT::default(), RECT::default());
        unsafe {
            let _ = GetCursorPos(&mut at);
            let _ = ScreenToClient(self.hwnd, &mut at);
            let _ = GetClientRect(self.hwnd, &mut area);
        }
        let at = place.unwrap_or(at);
        let at = POINT { x: at.x.min(area.right).max(0), y: at.y.min(area.bottom).max(0) };
        self.pop_up(at, TPM_LEFTALIGN, |app, menu, item| {
            let s = &app.state;
            let line = || unsafe { let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()); };
            let note = |text: &str| unsafe { let _ = AppendMenuW(menu, MF_GRAYED, 0, &HSTRING::from(text)); };
            match c {
                Choice::Engine | Choice::Theme | Choice::Unload | Choice::Memory | Choice::Cpu | Choice::Network | Choice::Autoplay | Choice::Tracking | Choice::NewTab => {
                    for (name, cmd, now) in values(s, c) {
                        item(menu, &name, cmd, now);
                    }
                }
                Choice::Import => {
                    let sources = other_browsers();
                    if sources.is_empty() {
                        note("No other browser was found on this PC");
                    }
                    for (i, from) in sources.iter().enumerate() {
                        if from.bookmarks().is_file() {
                            item(menu, &format!("Bookmarks from {}", from.name), Cmd::ImportBookmarks(i), false);
                        }
                        if from.history().is_file() {
                            item(menu, &format!("History from {}", from.name), Cmd::ImportHistory(i), false);
                        }
                    }
                    line();
                    item(menu, "Passwords from a file (CSV)…", Cmd::ImportPasswords, false);
                }
                Choice::AdSites => {
                    note(if s.shields_off.is_empty() { "No sites yet" } else { "Click a site to block its ads again" });
                    for (i, site) in s.shields_off.iter().enumerate() {
                        item(menu, site, Cmd::ShieldsBackOn(i), true);
                    }
                }
                Choice::PopUpSites => {
                    note(if s.popup_sites.is_empty() { "No sites yet" } else { "Click a site to block its pop-ups again" });
                    for (i, site) in s.popup_sites.iter().enumerate() {
                        item(menu, site, Cmd::ForgetPopUpSite(i), true);
                    }
                }
                Choice::ForgetSites => {
                    note(if s.forget_sites.is_empty() { "No sites yet" } else { "Click a site to keep its data from now on" });
                    for (i, site) in s.forget_sites.iter().enumerate() {
                        item(menu, site, Cmd::KeepSite(i), true);
                    }
                }
                Choice::Lists => {
                    for (i, e) in shields::EXTRAS.iter().enumerate() {
                        item(menu, e.name, Cmd::ExtraList(i), s.lists.iter().any(|l| l == e.url));
                    }
                    line();
                    for (i, l) in s.lists.iter().enumerate().filter(|(_, l)| !shields::EXTRAS.iter().any(|e| e.url == **l)) {
                        item(menu, &format!("Remove {}", history::bare(l)), Cmd::RemoveList(i), false);
                    }
                    item(menu, "Add a list by address…", Cmd::AddList, false);
                }
                Choice::Refuse => for (kind, name, _) in &PERMISSIONS[..COMMON] {
                    item(menu, name, Cmd::RefuseEverywhere(*kind), s.refused.contains(kind));
                },
                Choice::Vpn => app.fill_vpn(menu, item),
                Choice::Workspaces => app.fill_workspaces(menu, item),
                Choice::AddToSidebar => app.fill_side_apps(menu, item),
                Choice::RemoveFromSidebar => for (i, a) in s.side_apps.iter().enumerate() {
                    item(menu, &a.name, Cmd::RemoveSideApp(i), false);
                },
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE_OF: [Choice; 8] = [Choice::Engine, Choice::Theme, Choice::Unload, Choice::Memory, Choice::Cpu, Choice::Network, Choice::Autoplay, Choice::Tracking];

    #[test]
    fn settings_follow_the_sections() {
        let all = rows(&State::default(), false, "Off", &Update::Idle);
        // Each heading appears once, so the rows of a section have to be together and in the same order.
        let mut headings: Vec<&str> = all.iter().map(|r| r.0.as_str()).collect();
        headings.dedup();
        assert_eq!(headings, SECTIONS.iter().map(|s| s.1).collect::<Vec<_>>());
        let mut titles = HashSet::new();
        for (_, r, item) in &all {
            assert!(titles.insert(&r.title) && !r.title.is_empty() && !r.detail.is_empty() && !r.glyph.is_empty() && !r.heading, "{}", r.title);
            // A switch switches, a choice offers something, and nothing has the button that removes a row.
            assert!(match r.control { Control::Remove => false, Control::Switch(_) | Control::More(_) => matches!(item, Item::Do(_)),
                Control::Choice(_) => matches!(item, Item::Choose(_)), Control::Button(_) => matches!(item, Item::Do(_) | Item::Choose(_)) }, "{}", r.title);
        }
    }

    #[test]
    fn welcome_has_the_same_controls() {
        for is_default in [false, true] {
            let s = State { vertical_tabs: true, block_ads: false, ..Default::default() };
            let mut all = welcome(rows(&s, is_default, "Off", &Update::Idle));
            let (last, item) = all.pop().unwrap();
            assert!(last.title.is_empty() && last.control == Control::Button("Start browsing".into()) && matches!(item, Item::Do(Cmd::NewTab)));
            let titles: Vec<_> = all.iter().map(|r| r.0.title.as_str()).collect();
            assert_eq!(titles, ["Search with", "Theme", "Tabs on the left", "Block ads and trackers", "Import from another browser", "Default browser"]);
            assert!(all.iter().all(|r| !r.0.detail.is_empty() && !r.0.heading));
            assert!(all[2].0.control == Control::Switch(true) && all[3].0.control == Control::Switch(false));
            assert!(matches!((&all[0].1, &all[1].1, &all[4].1), (Item::Choose(Choice::Engine), Item::Choose(Choice::Theme), Item::Choose(Choice::Import))));
            assert!(matches!((&all[2].1, &all[3].1, &all[5].1), (Item::Do(Cmd::VerticalTabs), Item::Do(Cmd::BlockAds), Item::Do(Cmd::Default))));
        }
        assert!(passing(address::WELCOME) && passing(address::TABS) && !passing(address::SETTINGS) && !passing(""));
    }

    #[test]
    fn settings_show_the_state() {
        let mut s = State::default();
        let shown = |s: &State, title: &str| rows(s, true, "Off", &Update::Idle).into_iter().find(|r| r.1.title == title).unwrap().1.control;
        let is = |text: &str| Control::Choice(text.into());
        assert!(shown(&s, "Block pop-ups") == Control::Switch(true) && shown(&s, "Sounds") == Control::Switch(false));
        assert!(shown(&s, "Search with") == is("DuckDuckGo") && shown(&s, "Extra block lists") == is("None") && shown(&s, "Refuse on every site") == is("None"));
        (s.block_popups, s.search, s.discard_secs, s.cpu_limit) = (false, address::ENGINES[1].1.into(), 0, 30);
        s.lists.push("https://a.test/list.txt".into());
        s.refused.insert(2);
        assert!(shown(&s, "Block pop-ups") == Control::Switch(false) && shown(&s, "Search with") == is("Google") && shown(&s, "Extra block lists") == is("1 list"));
        assert!(shown(&s, "Free memory from idle tabs") == is("Never") && shown(&s, "CPU limit") == is("30% of this PC") && shown(&s, "Refuse on every site") == is("Camera"));
        s.refused.insert(1);
        s.cpu_limit = 31; // set by hand in the file
        assert!(shown(&s, "Refuse on every site") == is("2 things") && shown(&s, "CPU limit") == is("Other"));
        assert!(shown(&s, "Videos that start by themselves") == is("Allow") && shown(&s, "Tracking protection by the web engine") == is("Standard"));
        (s.autoplay, s.strict_tracking) = (autoplay::QUIET, true);
        assert!(shown(&s, "Videos that start by themselves") == is("Only without sound") && shown(&s, "Tracking protection by the web engine") == is("Strict"));
        s.side_apps.clear();
        assert!(rows(&s, true, "Off", &Update::Idle).iter().all(|r| r.1.title != "Remove from the sidebar"));
    }

    #[test]
    fn settings_have_one_present_value() {
        let s = State { ram_limit: 16 * 1024, ..Default::default() }; // even on a PC with less memory
        for c in ONE_OF {
            let all = values(&s, c);
            assert!(all.len() > 1 && all.iter().filter(|v| v.2).count() == 1, "{c:?}");
        }
    }

    #[test]
    fn new_tabs_can_be_an_extensions() {
        let one = |id: &str, page: &str| crate::extensions::Extension { id: id.repeat(32), name: id.into(), new_tab: Some(page.into()), on: true, ..Default::default() };
        let mut s = State { extensions: vec![one("a", "")], ..Default::default() };
        let row = |s: &State| rows(s, true, "Off", &Update::Idle).into_iter().find(|r| r.1.title == "New tab page").map(|r| r.1.control);
        assert!(row(&s).is_none());
        s.extensions.push(one("b", "new.html"));
        assert!(row(&s) == Some(Control::Choice("Drakonyx's own".into())));
        s.new_tab = Some("b".repeat(32));
        assert!(row(&s) == Some(Control::Choice("b".into())));
        assert_eq!(values(&s, Choice::NewTab), [("Drakonyx's own".to_string(), Cmd::NewTabPage(None), false), ("b".into(), Cmd::NewTabPage(Some(1)), true)]);
        s.new_tab = Some("c".repeat(32)); // it is gone
        assert!(row(&s) == Some(Control::Choice("Drakonyx's own".into())));
    }

    #[test]
    fn settings_can_be_searched() {
        let titles = |query: &str| found(rows(&State::default(), false, "Off", &Update::Idle), query).into_iter().map(|r| r.1.title).collect::<Vec<_>>();
        assert_eq!(titles("").len(), rows(&State::default(), false, "Off", &Update::Idle).len());
        assert_eq!(titles("memory limit"), ["Memory limit"]);
        assert_eq!(titles("nordvpn"), ["NordVPN"]);
        assert_eq!(titles("search engine"), ["Search with"]); // by its heading
        let with = State { extensions: vec![crate::extensions::Extension { name: "Page Tidier".into(), may: vec!["Read a.com".into()], ..Default::default() }], ..Default::default() };
        for query in ["tidier", "read a.com", "extensions chrome web store tidier"] {
            assert_eq!(found(rows(&with, false, "Off", &Update::Idle), query)[0].1.title, "Page Tidier");
        }
        assert!(titles("pop-up").len() >= 2 && titles("no such setting").is_empty());
    }
}
