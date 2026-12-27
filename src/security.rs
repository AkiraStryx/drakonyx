//! Rules for safer addresses: HTTPS wherever possible, and no tracking codes in links.

use crate::{address, autoplay};
use std::{cell::{Cell, RefCell}, collections::{BTreeSet, HashMap, HashSet}, net::IpAddr};

/// The switches that web pages are checked against.
#[derive(Default)]
pub struct Guard {
    pub https: Cell<bool>,
    /// Sites the user agreed to open without HTTPS, until Drakonyx closes.
    pub plain: RefCell<HashSet<String>>,
    /// Kinds of permission that are refused everywhere.
    pub refused: RefCell<BTreeSet<i32>>,
    /// Pages report sign-ins, so that Drakonyx can offer to save them.
    pub logins: Cell<bool>,
    /// Pages may open windows only after a click, except on the sites that may always.
    pub block_popups: Cell<bool>,
    pub popup_sites: RefCell<BTreeSet<String>>,
    /// Whether videos may start by themselves (see autoplay.rs), except on the sites where they always may.
    pub autoplay: Cell<u8>,
    pub autoplay_sites: RefCell<BTreeSet<String>>,
    /// Pages get slightly changed answers about this PC.
    pub disguise: Cell<bool>,
    /// Links go straight to where they lead.
    pub detours: Cell<bool>,
    /// The extensions that are on, what only their service workers know, and their shortcuts.
    pub extensions: RefCell<BTreeSet<String>>,
    pub workers: RefCell<HashMap<String, String>>,
    pub shortcuts: RefCell<Vec<crate::webext::Shortcut>>,
}

impl Guard {
    /// The page may open windows as it likes.
    pub fn free(&self, page: &str) -> bool {
        !self.block_popups.get() || address::host(page).is_some_and(|h| self.popup_sites.borrow().contains(&h))
    }
    /// The rule for videos on this page.
    pub fn autoplay_on(&self, page: &str) -> u8 {
        if address::host(page).is_some_and(|h| self.autoplay_sites.borrow().contains(&h)) { autoplay::ALLOW } else { self.autoplay.get() }
    }
}

/// What is known about a window that a page wants to open.
#[derive(Clone, Copy, Default)]
pub struct Window {
    /// Drakonyx's own pages are not for websites to open.
    pub own: bool,
    /// Its address is on the block lists.
    pub ad: bool,
    /// The page is on a site that may always open windows, or nobody minds.
    pub free: bool,
    /// The user clicked or pressed a key for it.
    pub asked: bool,
    /// That click already opened another one.
    pub again: bool,
    pub ctrl: bool,
    /// A small window, such as for signing in, rather than a tab.
    pub sized: bool,
}

/// None if the window is refused, or else whether it opens in the background.
pub fn opens(w: Window) -> Option<bool> {
    let wanted = w.asked && !w.again;
    // What the user didn't ask for doesn't take them away from the page.
    (!w.own && !w.ad && (wanted || w.free)).then_some(!wanted || w.ctrl && !w.sized)
}

/// Adds the address of a refused window to the list. False if it isn't worth showing.
pub fn note_popup(list: &mut Vec<String>, url: String) -> bool {
    // The oldest stay, so that a menu made from the list keeps fitting it.
    let new = address::host(&url).is_some() && url.len() <= 2000 && list.len() < 20 && !list.contains(&url);
    if new {
        list.push(url);
    }
    new
}

/// Drakonyx's own scheme, however it is written.
pub fn own(url: &str) -> bool {
    ["drakonyx:", "ember:"].iter().any(|own| url.trim_start().get(..own.len()).is_some_and(|s| s.eq_ignore_ascii_case(own)))
}

/// Where people sign in for other sites.
const SIGN_IN: &[&str] = &["accounts.google.com", "login.microsoftonline.com", "login.live.com", "appleid.apple.com", "www.facebook.com",
    "github.com", "gitlab.com", "discord.com", "id.twitch.tv", "steamcommunity.com", "api.twitter.com", "api.x.com", "www.linkedin.com",
    "www.paypal.com", "login.yahoo.com"];

pub fn sign_in(url: &str) -> bool {
    url.starts_with("https://") && address::host(url).is_some_and(|h| SIGN_IN.contains(&h.as_str()))
}

/// Whether people use this site, or an address under it, to sign in to others.
pub fn signs_in_elsewhere(site: &str) -> bool {
    SIGN_IN.iter().any(|h| crate::detour::site(h) == site)
}

/// A step of signing in to one of the sites whose own pages the block lists change the most. These steps show no ads,
/// and what they send and wait for has to arrive.
pub fn signing_in(url: &str) -> bool {
    let of = |h: &str| ["facebook.com", "messenger.com", "instagram.com", "threads.com", "meta.com"].iter().any(|s| h.strip_suffix(s).is_some_and(|r| r.is_empty() || r.ends_with('.')));
    if !url.starts_with("https://") || !address::host(url).is_some_and(|h| of(&h)) {
        return false;
    }
    let path = url["https://".len()..].split(['?', '#']).next().unwrap_or("").split_once('/').map_or("", |p| p.1);
    ["login", "login.php", "checkpoint", "two_step_verification", "two_factor", "auth_platform", "recover", "challenge"].contains(&path.split('/').next().unwrap_or(""))
        || path.starts_with("accounts/login") || path.starts_with("accounts/two_factor") || path.starts_with("accounts/onetap")
}

/// A page that may be waiting for the user to approve a sign-in on their phone.
pub fn awaits_approval(url: &str) -> bool {
    signing_in(url) || url.starts_with("https://") && address::host(url).is_some_and(|h|
        ["accounts.google.com", "login.microsoftonline.com", "login.live.com", "appleid.apple.com", "id.twitch.tv", "login.yahoo.com"].contains(&h.as_str()))
}

/// On this PC or the home network, where HTTPS is rarely available.
pub fn local(host: &str) -> bool {
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(a) => a.is_loopback() || a.is_private() || a.is_link_local(),
            IpAddr::V6(a) => a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local(),
        };
    }
    let last = host.trim_end_matches('.').rsplit('.').next().unwrap_or("");
    !host.trim_end_matches('.').contains('.') || ["localhost", "local", "lan", "home", "internal", "test", "arpa"].contains(&last)
}

/// A page from the internet that anyone on the way could read or change.
pub fn insecure(url: &str) -> bool {
    url.starts_with("http://") && address::host(url).is_some_and(|h| !local(&h))
}

/// The HTTPS form of an address that should not be opened as it is.
pub fn upgraded(url: &str) -> Option<String> {
    let rest = url.strip_prefix("http://").filter(|_| insecure(url))?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (site, path) = rest.split_at(end);
    // On another port there is no telling where HTTPS would be.
    let site = site.strip_suffix(":80").unwrap_or(site);
    let port = site.rsplit_once(':').is_some_and(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    (!port).then(|| format!("https://{site}{path}"))
}

/// Codes that only identify the person who clicked. The page doesn't need them.
const CODES: &[&str] = &["fbclid", "gclid", "gbraid", "wbraid", "dclid", "msclkid", "twclid", "ttclid", "igshid", "yclid", "mc_eid",
    "_hsenc", "_hsmi", "__hssc", "__hstc", "__hsfp", "hsctatracking", "vero_id", "oly_enc_id", "oly_anon_id", "rb_clickid", "s_cid",
    "wickedid", "li_fat_id", "srsltid"];

/// The address without tracking codes, if it had any.
pub fn cleaned(url: &str) -> Option<String> {
    address::host(url)?;
    let (rest, fragment) = url.split_once('#').map_or((url, None), |(a, b)| (a, Some(b)));
    let (base, query) = rest.split_once('?')?;
    let keep: Vec<&str> = query.split('&')
        .filter(|p| !CODES.contains(&p.split('=').next().unwrap_or("").to_ascii_lowercase().as_str())).collect();
    if keep.len() == query.split('&').count() {
        return None;
    }
    let mut out = base.to_string();
    if !keep.is_empty() {
        out = out + "?" + &keep.join("&");
    }
    if let Some(f) = fragment {
        out = out + "#" + f;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lets_videos_start_where_the_user_wants() {
        let g = Guard::default();
        assert_eq!(g.autoplay_on("https://a.com/x"), autoplay::ALLOW);
        g.autoplay.set(autoplay::NEVER);
        g.autoplay_sites.borrow_mut().insert("a.com".into());
        assert!(g.autoplay_on("https://a.com/x") == autoplay::ALLOW && g.autoplay_on("https://b.com/?a.com") == autoplay::NEVER && g.autoplay_on("about:blank") == autoplay::NEVER);
    }

    #[test]
    fn upgrades_public_sites_only() {
        let up = |u: &str| upgraded(u);
        assert_eq!(up("http://a.com/x?u=http://b.com").as_deref(), Some("https://a.com/x?u=http://b.com"));
        assert_eq!(up("http://a.com:80").as_deref(), Some("https://a.com"));
        for same in ["https://a.com/", "http://a.com:8080/", "http://localhost:3000/", "http://127.0.0.1/", "http://192.168.1.1/admin",
            "http://router/", "http://nas.local/", "http://[::1]/", "file:///C:/x", "about:blank"] {
            assert_eq!(up(same), None, "{same}");
        }
        assert!(insecure("http://a.com:8080/") && insecure("http://8.8.8.8/") && !insecure("http://10.0.0.1/") && !insecure("https://a.com"));
    }

    #[test]
    fn windows() {
        let asked = Window { asked: true, ..Default::default() };
        let unasked = Window::default();
        assert_eq!(opens(unasked), None);
        assert_eq!(opens(asked), Some(false));
        assert_eq!(opens(Window { ctrl: true, ..asked }), Some(true));
        assert_eq!(opens(Window { ctrl: true, sized: true, ..asked }), Some(false));
        assert_eq!(opens(Window { again: true, ..asked }), None);
        // An allowed site opens what it likes, but doesn't take the user away.
        assert_eq!(opens(Window { free: true, ..unasked }), Some(true));
        assert_eq!(opens(Window { free: true, sized: true, ..unasked }), Some(true));
        assert_eq!(opens(Window { free: true, again: true, ..asked }), Some(true));
        assert_eq!(opens(Window { free: true, ..asked }), Some(false));
        for never in [Window { ad: true, free: true, ..asked }, Window { own: true, free: true, ..asked }] {
            assert_eq!(opens(never), None);
        }
    }

    #[test]
    fn sites_that_may_open_windows() {
        let g = Guard::default();
        assert!(g.free("https://a.com/")); // the switch is off
        g.block_popups.set(true);
        g.popup_sites.borrow_mut().insert("a.com".into());
        assert!(g.free("https://A.com:8443/x") && !g.free("https://b.a.com/") && !g.free("about:blank"));
    }

    #[test]
    fn notes_refused_windows() {
        let mut list = vec![];
        assert!(note_popup(&mut list, "https://a.com/".into()));
        for no in ["https://a.com/", "", "about:blank", "drakonyx:settings", "javascript:x()", "file:///C:/x", &format!("https://a.com/{}", "x".repeat(2000))] {
            assert!(!note_popup(&mut list, no.into()), "{no}");
        }
        for n in 0..30 {
            note_popup(&mut list, format!("https://a.com/{n}"));
        }
        assert!(list.len() == 20 && list[0] == "https://a.com/" && list[19] == "https://a.com/18");
    }

    #[test]
    fn own_and_sign_in_addresses() {
        assert!(own("drakonyx:settings") && own(" DRAKONYX:x") && own("Ember:settings") && !own("https://drakonyx:1/") && !own("embér:x") && !own(""));
        for yes in ["https://www.facebook.com/two_step_verification/two_factor/?encrypted_context=x", "https://m.facebook.com/login.php", "https://www.facebook.com/checkpoint/?next",
            "https://facebook.com/login", "https://www.instagram.com/accounts/login/"] {
            assert!(signing_in(yes) && awaits_approval(yes), "{yes}");
        }
        for no in ["https://www.facebook.com/", "https://www.facebook.com/loginfans", "https://www.facebook.com/?u=/login/", "http://www.facebook.com/login/", "https://notfacebook.com/login/",
            "https://www.facebook.com.ads.test/login/", "https://ads.test/login/", "https://ads.test\\www.facebook.com/login/"] {
            assert!(!signing_in(no) && !awaits_approval(no), "{no}");
        }
        assert!(sign_in("https://accounts.google.com/o/oauth2/auth?x"));
        assert!(!sign_in("http://accounts.google.com/") && !sign_in("https://accounts.google.com.ads.test/") && !sign_in("https://ads.test/?accounts.google.com"));
    }

    #[test]
    fn removes_tracking_codes_only() {
        assert_eq!(cleaned("https://a.com/p?id=1&fbclid=XX&q=a+b#top").as_deref(), Some("https://a.com/p?id=1&q=a+b#top"));
        assert_eq!(cleaned("https://a.com/p?GCLID=1").as_deref(), Some("https://a.com/p"));
        for same in ["https://a.com/p?id=1", "https://a.com/p", "https://a.com/#?fbclid=1", "https://a.com/?x=fbclid", "file:///a?fbclid=1"] {
            assert_eq!(cleaned(same), None, "{same}");
        }
    }
}
