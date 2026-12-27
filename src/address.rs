//! Turns what was typed in the address bar into a URL.

pub const ENGINES: &[(&str, &str)] = &[
    ("DuckDuckGo", "https://duckduckgo.com/?q="),
    ("Google", "https://www.google.com/search?q="),
    ("Bing", "https://www.bing.com/search?q="),
];

/// Drakonyx's own pages. They are drawn natively and never reach the web engine.
pub const HISTORY: &str = "drakonyx:history";
pub const BOOKMARKS: &str = "drakonyx:bookmarks";
pub const PERMISSIONS: &str = "drakonyx:permissions";
pub const TABS: &str = "drakonyx:tabs";
pub const PASSWORDS: &str = "drakonyx:passwords";
pub const SETTINGS: &str = "drakonyx:settings";
pub const WELCOME: &str = "drakonyx:welcome";

pub const OWN: [&str; 7] = [HISTORY, BOOKMARKS, PERMISSIONS, TABS, PASSWORDS, SETTINGS, WELCOME];

pub fn is_own_page(url: &str) -> bool {
    OWN.contains(&url)
}

pub fn to_url(input: &str, search: &str) -> String {
    let text = input.trim();
    let lower = text.to_ascii_lowercase();
    // Habits from other browsers, and from when this one was called Ember.
    let own = ["chrome://", "opera://", "edge://", "ember:"].iter().find_map(|p| lower.strip_prefix(p)).map(|page| match page.trim_end_matches('/') {
        "extensions" | "flags" | "version" => SETTINGS.into(),
        page => format!("drakonyx:{}", page.split('/').next().unwrap_or("")),
    });
    let lower = own.unwrap_or(lower);
    if is_own_page(&lower) {
        return lower;
    }
    if ["http://", "https://", "file:///"].iter().any(|p| lower.starts_with(p)) {
        return text.to_string();
    }
    // A search would tell the search engine the path of a file on this PC, or a password.
    if lower.as_bytes().get(..3).is_some_and(|b| b[0].is_ascii_lowercase() && b[1] == b':' && matches!(b[2], b'\\' | b'/')) {
        if let Some(url) = crate::setup::file_url(std::path::Path::new(text.trim_matches('"'))) {
            return url;
        }
    }
    if lower == "about:blank" || lower.strip_prefix("view-source:").is_some_and(|r| r.starts_with("http://") || r.starts_with("https://")) {
        return text.to_string();
    }
    if !text.contains(char::is_whitespace) {
        let authority = text.split(['/', '?', '#']).next().unwrap_or("");
        let (login, authority) = authority.rsplit_once('@').filter(|(l, _)| l.contains(':')).map_or((false, authority), |(_, a)| (true, a));
        let (host, port_ok) = match authority.rsplit_once(':').filter(|(_, p)| !p.ends_with(']')) {
            Some((h, p)) => (h, !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())),
            None => (authority, true),
        };
        if port_ok && !host.contains('@') {
            if host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::Ipv4Addr>().is_ok()
                || host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).is_some_and(|h| h.parse::<std::net::Ipv6Addr>().is_ok())
                || (login || authority.len() > host.len()) && is_name(host) {
                return format!("http://{text}");
            }
            if looks_like_domain(host) {
                return format!("https://{text}");
            }
        }
    }
    format!("{search}{}", encode(text))
}

/// A single word that can be a device on the home network.
fn is_name(host: &str) -> bool {
    host.starts_with(|c: char| c.is_ascii_alphabetic()) && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn looks_like_domain(host: &str) -> bool {
    let labels: Vec<&str> = host.trim_end_matches('.').split('.').collect();
    let valid = |l: &&str| !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    labels.len() >= 2
        && labels.iter().all(valid)
        && labels.last().is_some_and(|t| t.chars().count() >= 2 && !t.chars().all(|c| c.is_ascii_digit()))
}

pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The extension whose page this is.
pub fn extension(url: &str) -> Option<&str> {
    let id = url.strip_prefix("chrome-extension://")?.split(['/', '?', '#']).next()?;
    (id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))).then_some(id)
}

/// The address that websites send the user to after signing in for this extension. No such site exists: only the browser sees it.
pub fn is_answer(url: &str, id: &str) -> bool {
    url.strip_prefix("https://").and_then(|u| u.strip_prefix(id)).is_some_and(|u| u.starts_with(".chromiumapp.org/"))
}

/// Whether it is such an address of any extension. What is in it is nobody else's business, so no tab ever goes there.
pub fn is_any_answer(url: &str) -> bool {
    host(url).is_some_and(|h| h.trim_end_matches('.').ends_with(".chromiumapp.org"))
}

pub fn is_extension(url: &str) -> bool {
    url.starts_with("chrome-extension:")
}

/// The host part of an http(s) URL, lower-cased, without credentials or port.
pub fn host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '\\', '?', '#']).next()?; // browsers take a backslash for a slash
    let h = authority.rsplit('@').next()?;
    let h = if h.starts_with('[') { h.split_inclusive(']').next()? } else { h.split(':').next()? };
    (!h.is_empty()).then(|| h.to_ascii_lowercase())
}

/// "https://example.org" for any page of that site: what permissions are given to.
pub fn origin(url: &str) -> Option<String> {
    let host = host(url)?;
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    let port = authority.rsplit_once(':').map(|(_, p)| p).filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    Some(format!("{scheme}://{host}{}", port.map(|p| format!(":{p}")).unwrap_or_default()))
}

/// The address without a name and password in it. Those would show, and could pass for the site: http://bank.com@evil.com/
pub fn without_login(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://").filter(|(s, _)| matches!(*s, "http" | "https")) else { return url.into() };
    let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    let from = rest[..end].rfind('@').map_or(0, |i| i + 1);
    format!("{scheme}://{}", &rest[from..])
}

pub fn without_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_belong_to_one_extension() {
        let (id, other) = ("eimadpbcbfnmbkopoojfekhnkhdbieeh", "a".repeat(32));
        let own = |rest: &str| is_answer(&format!("https://{id}{rest}"), id);
        for url in ["https://a.chromiumapp.org/x?code=1", "http://a.chromiumapp.org./", "https://u:p@A.CHROMIUMAPP.ORG:8443#t"] {
            assert!(is_any_answer(url), "{url}");
        }
        assert!(!is_any_answer("https://chromiumapp.org.evil.test/") && !is_any_answer("https://a.test/?to=https://a.chromiumapp.org/"));
        assert!(own(".chromiumapp.org/") && own(".chromiumapp.org/cb?code=1#x"));
        assert!(!own(".chromiumapp.org") && !own(".chromiumapp.org.evil.test/") && !own(".chromiumapp.org:8443/") && !own(".evil.test/.chromiumapp.org/") && !own("@evil.test/"));
        assert!(!is_answer(&format!("https://{id}.chromiumapp.org/cb"), &other) && !is_answer(&format!("http://{id}.chromiumapp.org/"), id));
        assert!(!is_answer(&format!("https://evil.test/https://{id}.chromiumapp.org/"), id) && !is_answer(&format!("https://x.{id}.chromiumapp.org/"), id));
    }

    #[test]
    fn origins() {
        let o = |u| origin(u).unwrap_or_default();
        assert_eq!(o("https://a:b@Example.org:8443/x?y#z"), "https://example.org:8443");
        assert_eq!(o("http://example.org/a:80"), "http://example.org");
        assert_eq!(o("https://[::1]/"), "https://[::1]");
        assert_eq!(o("https://[::1]:90/"), "https://[::1]:90");
        assert_eq!(origin("file:///C:/x"), None);
    }
    const S: &str = "https://s.test/?q=";

    #[test]
    fn extensions() {
        let id = "eimadpbcbfnmbkopoojfekhnkhdbieeh";
        assert_eq!(extension(&format!("chrome-extension://{id}/ui/popup/index.html?a#b")), Some(id));
        assert_eq!(extension(&format!("chrome-extension://{id}")), Some(id));
        for no in ["chrome-extension://invalid/", "chrome-extension://eimadpbcbfnmbkopoojfekhnkhdbieez/", "https://eimadpbcbfnmbkopoojfekhnkhdbieeh/", "chrome-extension:"] {
            assert_eq!(extension(no), None);
        }
    }

    #[test]
    fn addresses() {
        for (input, want) in [
            ("example.com", "https://example.com"),
            (" example.com/a?b=c ", "https://example.com/a?b=c"),
            ("http://example.com", "http://example.com"),
            ("localhost:8080/x", "http://localhost:8080/x"),
            ("192.168.0.1", "http://192.168.0.1"),
            ("example.com:8443", "https://example.com:8443"),
            ("[::1]:80/x", "http://[::1]:80/x"),
            ("[::1]", "http://[::1]"),
            ("router:8080/a", "http://router:8080/a"),
            ("bob:pw@example.com/a", "https://bob:pw@example.com/a"),
            ("about:blank", "about:blank"),
            ("view-source:https://a.b/", "view-source:https://a.b/"),
            ("C:\\a b\\c.html", "file:///C:/a%20b/c.html"),
        ] {
            assert_eq!(to_url(input, S), want);
        }
    }

    #[test]
    fn searches() {
        for (input, want) in [
            ("rust", "https://s.test/?q=rust"),
            ("what is example.com", "https://s.test/?q=what+is+example.com"),
            ("3.14", "https://s.test/?q=3.14"),
            ("a&b=c", "https://s.test/?q=a%26b%3Dc"),
            ("c++:help", "https://s.test/?q=c%2B%2B%3Ahelp"),
            ("note: this", "https://s.test/?q=note%3A+this"),
            ("a:b", "https://s.test/?q=a%3Ab"),
            ("javascript:alert(1)", "https://s.test/?q=javascript%3Aalert%281%29"),
            ("me@example.com", "https://s.test/?q=me%40example.com"),
        ] {
            assert_eq!(to_url(input, S), want);
        }
    }

    #[test]
    fn logins_are_left_out() {
        for (url, want) in [("http://bank.com@evil.com/a", "http://evil.com/a"), ("https://a:b@c.d:8/x@y?z@#@", "https://c.d:8/x@y?z@#@"), ("https://a.b/x@y", "https://a.b/x@y"), ("https://a.b?x@y", "https://a.b?x@y"), ("mailto:a@b", "mailto:a@b")] {
            assert_eq!(without_login(url), want);
        }
    }

    #[test]
    fn hosts() {
        assert_eq!(host("https://u:p@Example.com:443/x").as_deref(), Some("example.com"));
        assert_eq!(host("http://[::1]:80/").as_deref(), Some("[::1]"));
        assert_eq!(host("file:///c:/x"), None);
    }

    #[test]
    fn settings_open_by_the_names_of_other_browsers() {
        for typed in ["drakonyx:settings", "Ember:settings", "Chrome://Settings/privacy", "opera://settings/"] {
            assert_eq!(to_url(typed, "s:"), SETTINGS, "{typed}");
        }
        assert_eq!(to_url("chrome://history", "s:"), HISTORY);
        assert_eq!(to_url(" Drakonyx:Welcome ", "s:"), WELCOME);
    }
}
