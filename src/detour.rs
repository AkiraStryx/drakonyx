//! Links that lead somewhere only by way of a tracker or a copy of the page. The real address is in them already.

use crate::{address, security};
use base64::Engine as _;

/// Redirectors that do nothing else: (hosts, start of the path, names of the part of the query with the destination).
/// A "*" stands for the endings of a country, as in "www.google.co.uk".
const REDIRECTORS: &[(&[&str], &str, &[&str])] = &[
    (&["l.facebook.com", "lm.facebook.com", "l.messenger.com"], "/l.php", &["u"]),
    (&["l.instagram.com", "l.threads.com", "l.threads.net"], "/", &["u"]),
    (&["out.reddit.com"], "/", &["url"]),
    (&["www.google.*", "google.*"], "/url", &["q", "url"]),
    (&["www.google.*", "www.googleadservices.com"], "/aclk", &["adurl"]),
    (&["www.googleadservices.com"], "/pagead/aclk", &["adurl"]),
    (&["www.youtube.com", "youtube.com", "m.youtube.com"], "/redirect", &["q"]),
    (&["steamcommunity.com"], "/linkfilter", &["u", "url"]),
    (&["t.umblr.com"], "/redirect", &["z"]),
    (&["duckduckgo.com"], "/l", &["uddg"]),
    (&["www.bing.com"], "/ck/a", &["u"]),
    (&["www.linkedin.com"], "/redir/redirect", &["url"]),
    (&["www.linkedin.com"], "/safety/go", &["url"]),
    (&["slack-redir.net"], "/link", &["url"]),
    (&["exit.sc"], "/", &["url"]),
    (&["vk.com", "away.vk.com"], "/away.php", &["to"]),
    // Shops pay through these for whoever sent the customer.
    (&["www.awin1.com"], "/cread.php", &["ued", "p"]),
    (&["go.skimresources.com", "go.redirectingat.com"], "/", &["url"]),
    (&["redirect.viglink.com"], "/", &["u"]),
    (&["click.linksynergy.com"], "/deeplink", &["murl"]),
    (&["shareasale.com", "www.shareasale.com"], "/r.cfm", &["urllink"]),
    (&["www.anrdoezrs.net", "www.dpbolvw.net", "www.jdoqocy.com", "www.kqzyfj.com", "www.tkqlhce.com"], "/click-", &["url"]),
];

/// Where a link really goes, if that isn't where it says. `None` leaves it as it is, also whenever there is any doubt.
pub fn end(url: &str) -> Option<String> {
    let mut at = next(url)?;
    // One redirector can lead to another. Each step leaves a shorter address, so this ends.
    while let Some(on) = next(&at).filter(|n| n.len() < at.len()) {
        at = on;
    }
    (at != url).then_some(at)
}

fn next(url: &str) -> Option<String> {
    // The way in goes by the same rules, so nothing odd is mistaken for one of these sites.
    let host = plain_host(url)?;
    let rest = &url[url.find("://")? + 3..];
    let rest = &rest[rest.find(['/', '?', '#']).unwrap_or(rest.len())..];
    let (path, query) = rest.split('#').next()?.split_once('?').unwrap_or((rest.split('#').next()?, ""));
    if signs_in(&rest[path.len()..]) {
        return None;
    }
    original(&host, path, query).or_else(|| {
        let names = REDIRECTORS.iter().filter(|r| r.0.iter().any(|h| is(&host, h)) && at(path, r.1)).flat_map(|r| r.2);
        names.filter_map(|n| query.split('&').find_map(|p| p.split_once('=').filter(|p| p.0 == *n))).find_map(|p| destination(p.1))
    })
}

fn is(host: &str, pattern: &str) -> bool {
    match pattern.strip_suffix('*') {
        // Only what a country gives out: anyone can have "www.google.github.io".
        Some(name) => host.strip_prefix(name).is_some_and(|end| psl::suffix(end.as_bytes()).is_some_and(|s| s == end && s.typ() == Some(psl::Type::Icann))),
        None => host == pattern,
    }
}

/// The path itself or something below it; "/" is only the front page, except for "/click-" and such.
fn at(path: &str, start: &str) -> bool {
    match start {
        "/" => true,
        _ => path.strip_prefix(start).is_some_and(|r| r.is_empty() || r.starts_with('/') || start.ends_with('-')),
    }
}

/// The address behind a copy of a page that Google or Bing keeps (AMP).
fn original(host: &str, path: &str, query: &str) -> Option<String> {
    let copy = if is(host, "www.google.*") || is(host, "google.*") || host == "www.bing.com" {
        path.strip_prefix("/amp/")?
    } else if host.ends_with(".cdn.ampproject.org") || host == "cdn.ampproject.org" || host.ends_with(".bing-amp.com") {
        path.strip_prefix("/c/").or_else(|| path.strip_prefix("/v/"))?
    } else {
        return None;
    };
    let (scheme, page) = copy.strip_prefix("s/").map_or(("http", copy), |p| ("https", p));
    // The question mark of the page's own address is written as %3F, to tell it from the viewer's.
    let (page, own) = match page.find("%3f").or_else(|| page.find("%3F")) {
        Some(i) => (&page[..i], page[i + 3..].replace("%26", "&").replace("%3D", "=").replace("%3d", "=")),
        None => (page, String::new()),
    };
    const VIEWER: &[&str] = &["amp_js_v", "amp_gsa", "amp_r", "usqp", "aoh", "csi", "referrer", "ampshare", "_tf", "amp_tf", "amp_ct", "_js_v", "viewerUrl"];
    let keep: Vec<&str> = own.split('&').chain(query.split('&')).filter(|p| !p.is_empty() && !VIEWER.contains(&p.split('=').next().unwrap_or(""))).collect();
    let slash = if page.contains('/') { "" } else { "/" };
    real(format!("{scheme}://{page}{slash}{}{}", if keep.is_empty() { "" } else { "?" }, keep.join("&")))
}

/// The address in a part of a query.
fn destination(value: &str) -> Option<String> {
    let text = decoded(value)?;
    if text.starts_with("http") {
        return real(if text.contains("://") { text } else { decoded(&text)? }); // some are encoded twice
    }
    // Bing puts "a1" in front.
    let found = [text.as_str(), text.strip_prefix("a1").unwrap_or("")].into_iter().filter(|t| t.len() > 10).find_map(|t| {
        let t = t.trim_end_matches('=').replace('+', "-").replace('/', "_");
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(t).ok()?;
        real(String::from_utf8(bytes).ok()?)
    });
    found
}

fn decoded(s: &str) -> Option<String> {
    let (b, mut out, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        match b[i] {
            b'%' => {
                let hex = s.get(i + 1..i + 3).filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()))?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 2;
            }
            b'+' => out.extend(b"%20"), // a space, which an address can't have
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// Lets an address through only if there is no doubt what it is: an ordinary page on the internet, and not a step of signing in.
fn real(url: String) -> Option<String> {
    let host = plain_host(&url)?;
    let odd = url.len() > 8000 || url.contains('\\') || url.chars().any(|c| c.is_control() || c.is_whitespace());
    let after = &url[url.find("://")? + 3 + host.len()..];
    (!odd && !security::local(&host) && !security::sign_in(&url) && !security::signing_in(&url) && !signs_in(after) && !signs_in_at(&host, after)).then_some(url)
}

/// The host of an http(s) address that has nothing unusual in front of its path: no user name, no number for a name,
/// no letters that the engine would read as others.
fn plain_host(url: &str) -> Option<String> {
    let authority = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?.split(['/', '?', '#']).next()?;
    let (host, port) = authority.split_once(':').map_or((authority, None), |(h, p)| (h, Some(p)));
    let good = port.is_none_or(|p| p.parse::<u16>().is_ok_and(|n| n > 0) && p.bytes().all(|b| b.is_ascii_digit()))
        && host.len() <= 253 && host.contains('.')
        && host.split('.').all(|l| !l.is_empty() && l.len() <= 63 && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
        // Numbers in any form are an address on some network: 127.1, 0x7f.0.0.1, 2130706433.
        && host.rsplit('.').next().is_some_and(|l| !l.as_bytes()[0].is_ascii_digit());
    good.then(|| host.to_ascii_lowercase())
}

/// What only the addresses of a sign-in carry.
fn signs_in(query: &str) -> bool {
    let query = query.to_ascii_lowercase();
    ["redirect_uri", "client_id", "response_type", "samlrequest", "samlresponse", "relaystate", "id_token", "access_token", "code_challenge", "oauth_token", "openid"]
        .iter().any(|w| query.split(['?', '&', '#', ';', '=', '.']).any(|p| p == *w))
}

fn signs_in_at(host: &str, rest: &str) -> bool {
    const WORDS: &[&str] = &["login", "logon", "signin", "signon", "sso", "oauth", "oauth2", "authorize", "auth", "saml", "saml2", "openid", "2fa", "mfa"];
    let path = rest.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    WORDS.contains(&host.split('.').next().unwrap_or("")) || host.starts_with("accounts.") || host.starts_with("account.") || host.starts_with("id.")
        || path.contains("sign-in") || path.contains("sign_in") || path.contains("log-in") || path.contains("log_in")
        || path.split(['/', '.', '-', '_', ':']).any(|p| WORDS.contains(&p))
}

/// The site a page belongs to, with everything under it: "example.co.uk" for "www.shop.example.co.uk". On hosts that many
/// people share, such as github.io, each has a site of their own. Whatever isn't known is only itself.
pub fn site(host: &str) -> String {
    let host = host.trim_end_matches('.');
    let number = host.starts_with('[') || host.parse::<std::net::IpAddr>().is_ok();
    if number { host.into() } else { psl::domain_str(host).unwrap_or(host).into() }
}

pub fn site_of(url: &str) -> Option<String> {
    address::host(url).map(|h| site(&h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &str) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s)
    }
    fn enc(s: &str) -> String {
        s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
    }

    #[test]
    fn goes_straight_to_the_destination() {
        let to = "https://shop.example.com/a?b=c&d=e%20f#g";
        for start in ["https://l.facebook.com/l.php?h=AT0&u=", "http://lm.facebook.com/l.php?u=", "https://l.instagram.com/?e=1&u=", "https://out.reddit.com/t3_abc?token=x&url=",
            "https://www.google.com/url?sa=t&q=", "https://www.google.co.uk/url?sa=t&rct=j&url=", "https://www.google.de/url?q=&url=", "https://google.com/url?q=",
            "https://www.youtube.com/redirect?event=video_description&redir_token=x&q=", "https://steamcommunity.com/linkfilter/?url=", "https://steamcommunity.com/linkfilter/?u=",
            "https://t.umblr.com/redirect?z=", "https://duckduckgo.com/l/?kh=-1&uddg=", "https://www.awin1.com/cread.php?awinmid=1&awinaffid=2&ued=", "https://go.skimresources.com/?id=1&url=",
            "https://redirect.viglink.com/?key=1&u=", "https://click.linksynergy.com/deeplink?id=x&murl=", "https://www.anrdoezrs.net/click-1-2?url=", "https://exit.sc/?url="] {
            assert_eq!(end(&format!("{start}{}&z9=1", enc(to))).as_deref(), Some(to), "{start}");
            assert_eq!(end(&format!("{start}{}", enc(&enc(to)))).as_deref(), Some(to), "twice: {start}");
            assert_eq!(end(&format!("{start}{}", b64(to))).as_deref(), Some(to), "base64: {start}");
        }
        assert_eq!(end(&format!("https://www.bing.com/ck/a?!&&p=1&u=a1{}&ntb=1", b64(to))).as_deref(), Some(to));
        assert_eq!(end("https://www.google.com/url?q=https://a.example.com/x&sa=D").as_deref(), Some("https://a.example.com/x"));
        assert_eq!(end("https://www.google.com/url?q=https%3A%2F%2Fa.example.com%2F%3Fq%3Da%2Bb+c").as_deref(), Some("https://a.example.com/?q=a+b%20c"));
        // It stays http here. Whether that is opened is decided as for any other address.
        assert_eq!(end("https://out.reddit.com/x?url=http%3A%2F%2Fa.example.com%2F").as_deref(), Some("http://a.example.com/"));
        // One inside another.
        let two = format!("https://l.facebook.com/l.php?u={}", enc(&format!("https://www.awin1.com/cread.php?ued={}", enc(to))));
        assert_eq!(end(&two).as_deref(), Some(to));
    }

    #[test]
    fn leaves_other_addresses_alone() {
        let to = enc("https://a.example.com/");
        for same in [format!("https://example.com/url?q={to}"), format!("https://www.google.com/search?q={to}"), format!("https://www.google.com/urls?q={to}"), format!("https://www.facebook.com/l.php?u={to}"),
            format!("https://www.google.com.example.com/url?q={to}"), format!("https://www.google.github.io/url?q={to}"), format!("https://www.google.evil/url?q={to}"), format!("https://l.facebook.com@example.com/l.php?u={to}"),
            format!("https://example.com\\@l.facebook.com/l.php?u={to}"), format!("https://l.facebook.com/other?u={to}"), format!("https://l.facebook.com/l.php#?u={to}"), format!("https://www.youtube.com/watch?q={to}"),
            format!("https://steamcommunity.com/openid/login?u={to}"), format!("ftp://l.facebook.com/l.php?u={to}"), "https://www.google.com/url".into(), "https://www.google.com/url?q=".into(),
            "https://www.google.com/url?q=weather".into(), "https://www.google.com/url?q=%".into(), "https://www.google.com/url?q=%zz%20".into(), "https://www.google.com/url?q=%c3%28http".into(), "https://l.facebook.com/l.php?u=%F0".into(), String::new(), "drakonyx:settings".into()] {
            assert_eq!(end(&same), None, "{same}");
        }
    }

    #[test]
    fn never_to_anything_but_a_page_on_the_internet() {
        for bad in ["javascript:alert(1)", "JavaScript:alert(1)//http://a.example.com", "data:text/html,<script>1</script>", "file:///C:/Windows/win.ini", "drakonyx:settings", "//a.example.com/", "/x", "about:blank", "blob:https://a.example.com/1",
            "view-source:https://a.example.com/", "ftp://a.example.com/", "ms-settings://x", "httpx://a.example.com", "http:a.example.com", "http:/a.example.com", "https://", "http:///x", "https://?x", "https://.", "https://a..example.com/",
            "http://localhost/", "http://localhost:3000/", "http://x.localhost/", "http://router/", "http://nas.local/", "http://printer.lan/", "http://a.internal/", "http://x.home/", "http://x.home.arpa/", "http://localhost./", "http://nas.local./",
            "http://127.0.0.1/", "http://127.1/", "http://2130706433/", "http://0x7f.0.0.1/", "http://0x7f000001/", "http://0177.0.0.1/", "http://192.168.1.1/admin", "http://10.0.0.1/", "http://169.254.169.254/", "http://0.0.0.0/", "http://8.8.8.8/",
            "http://[::1]/", "http://[::ffff:127.0.0.1]/", "http://\u{ff11}\u{ff12}\u{ff17}.0.0.1/", "http://%31%32%37.0.0.1/", "http://127.0.0.1%2f.example.com/", "http://loc\u{ad}alhost/", "http://127\u{3002}0\u{3002}0\u{3002}1/",
            "https://user@a.example.com/", "https://bank.example.com@evil.example.net/", "https://evil.example.net\\@bank.example.com/", "https:\\\\a.example.com/", "https://a.example.com\\b", "https://a.example.com:x/", "https://a.example.com:/",
            "https://a.example.com:99999/", "https://a.example.com:+80/", "https://a.example.com:0/", "https://a.example.com/\nx", "https://a.exam\tple.com/", " https://a.example.com/", "https://a.example.com/ x", "https://a.example.com/\u{0}"] {
            for value in [enc(bad), enc(&enc(bad)), b64(bad), format!("a1{}", b64(bad))] {
                assert_eq!(end(&format!("https://l.facebook.com/l.php?u={value}")), None, "{bad:?} as {value}");
            }
        }
        assert_eq!(end(&format!("https://l.facebook.com/l.php?u={}", enc(&format!("https://a.example.com/{}", "x".repeat(8000))))), None);
    }

    #[test]
    fn never_for_signing_in() {
        for to in ["https://accounts.google.com/o/oauth2/auth?x=1", "https://login.microsoftonline.com/common", "https://www.facebook.com/login.php", "https://m.facebook.com/login/", "https://github.com/login/oauth/authorize?client_id=1",
            "https://a.example.com/login", "https://a.example.com/users/sign_in", "https://a.example.com/Sign-In?x", "https://a.example.com/oauth/callback?code=1", "https://login.example.com/", "https://sso.example.com/x", "https://accounts.example.com/x",
            "https://a.example.com/x?redirect_uri=https://b.example.com", "https://a.example.com/x?a=1&SAMLRequest=x", "https://a.example.com/#access_token=1", "https://a.example.com/wp-login.php", "https://a.example.com/x?openid.mode=id"] {
            assert_eq!(end(&format!("https://www.google.com/url?q={}", enc(to))), None, "{to}");
            assert_eq!(end(&to.replacen("https://", "https://www.google.com/amp/s/", 1)), None, "{to}");
        }
        assert_eq!(end("https://www.google.com/url?client_id=1&q=https%3A%2F%2Fa.example.com%2F"), None);
        assert_eq!(end("https://www.google.com/url?q=https%3A%2F%2Fa.example.com%2F&redirect_uri=x"), None);
        // Only whole words count.
        assert!(end("https://www.google.com/url?q=https%3A%2F%2Fa.example.com%2Fauthors%2Fblogin%3Fq%3Dlogin").is_some());
    }

    #[test]
    fn goes_to_the_original_of_a_copy() {
        for (copy, original) in [
            ("https://www.google.com/amp/s/www.example.com/news/1", "https://www.example.com/news/1"),
            ("https://www.google.co.uk/amp/s/www.example.com/news/1?amp_js_v=0.1&usqp=mq331&id=7#aoh=1&referrer=x", "https://www.example.com/news/1?id=7"),
            ("https://www.google.com/amp/www.example.com/news/1", "http://www.example.com/news/1"),
            ("https://www.google.com/amp/s/www.example.com/news%3fid%3D7%26x=1?usqp=1", "https://www.example.com/news?id=7&x=1"),
            ("https://www.google.com/amp/s/www.example.com", "https://www.example.com/"),
            ("https://www-example-com.cdn.ampproject.org/c/s/www.example.com/a/b?c=d&amp_js_v=1", "https://www.example.com/a/b?c=d"),
            ("https://www-example-com.cdn.ampproject.org/v/s/www.example.com/a", "https://www.example.com/a"),
            ("https://www-example-com.cdn.ampproject.org/c/www.example.com/a", "http://www.example.com/a"),
            ("https://www.bing.com/amp/s/www.example.com/a", "https://www.example.com/a"),
            ("https://www-example-com.bing-amp.com/c/s/www.example.com/a", "https://www.example.com/a"),
        ] {
            assert_eq!(end(copy).as_deref(), Some(original), "{copy}");
        }
        assert_eq!(end(&format!("https://www.google.com/url?q={}", enc("https://www.google.com/amp/s/www.example.com/a"))).as_deref(), Some("https://www.example.com/a"));
        for same in ["https://www.google.com/amp/", "https://www.google.com/amp/s/", "https://www.google.com/amp/s/localhost/x", "https://www.google.com/amp/s/127.0.0.1/x", "https://www.google.com/amp/s/192.168.1.1/x", "https://www.google.com/amp/s/router/x",
            "https://www.google.com/amp/s/a@b.example.com/x", "https://www.google.com/amp/s/javascript:alert(1)", "https://www.google.com/amp/s//example.com/x", "https://www.google.com/amp/s/%6c%6fcalhost/x", "https://cdn.ampproject.org/v0.js", "https://cdn.ampproject.org/i/s/www.example.com/a.png",
            "https://notcdn.ampproject.org.example.com/c/s/www.example.com/a", "https://evilcdn.ampproject.org/c/s/www.example.com/a", "https://www.example.com/amp/s/www.example.net/a", "https://www.bing.com/c/s/www.example.com/a"] {
            assert_eq!(end(same), None, "{same}");
        }
    }

    #[test]
    fn never_goes_round_in_circles() {
        let mut url = "https://a.example.com/".to_string();
        for _ in 0..8 {
            url = format!("https://www.google.com/url?q={}", enc(&url));
            if url.len() > 7000 { break }
            assert_eq!(end(&url).as_deref(), Some("https://a.example.com/"));
        }
        // Whatever comes out is final.
        for u in ["https://l.facebook.com/l.php?u=https%3A%2F%2Fl.facebook.com%2Fl.php", "https://l.facebook.com/l.php?u=https%3A%2F%2Fl.facebook.com%2Fl.php%3Fu%3Djavascript%253A1", "https://www.google.com/amp/s/www.google.com/amp/s/www.example.com/"] {
            assert!(end(u).is_none_or(|e| end(&e).is_none()), "{u}");
        }
    }

    #[test]
    fn sites() {
        for (host, is) in [("www.example.com", "example.com"), ("example.com", "example.com"), ("a.b.example.co.uk", "example.co.uk"), ("me.github.io", "me.github.io"), ("x.me.github.io", "me.github.io"), ("github.io", "github.io"),
            ("me.blogspot.com", "me.blogspot.com"), ("co.uk", "co.uk"), ("com", "com"), ("localhost", "localhost"), ("127.0.0.1", "127.0.0.1"), ("10.0.0.1", "10.0.0.1"), ("[::1]", "[::1]"), ("nas.local", "nas.local"), ("a.nas.local", "nas.local"),
            ("example.com.", "example.com"), ("www.xn--85x722f.xn--55qx5d.cn", "xn--85x722f.xn--55qx5d.cn"), ("", "")] {
            assert_eq!(site(host), is, "{host}");
        }
        assert_ne!(site("notexample.com"), site("example.com"));
        assert_eq!(site_of("https://U:p@www.Example.com:8443/x").as_deref(), Some("example.com"));
        assert_eq!(site_of("drakonyx:settings"), None);
    }
}
