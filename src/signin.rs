//! Keeps the user signed in while Drakonyx frees memory.
//!
//! Many sites use cookies that last "until the browser closes", and storage that lasts as long as the tab.
//! The engine forgets the first when its last page goes, and the second whenever a tab is emptied,
//! which to the user is neither. So both are kept here and put back.

use crate::{address, app::{post, Ev}, nord, web::Live};
use serde_json::{json, Value};
use std::{fs, path::Path, rc::Rc};
use webview2_com::{AddScriptToExecuteOnDocumentCreatedCompletedHandler, Microsoft::Web::WebView2::Win32::*};
use windows::core::{Interface, HSTRING};

const FILE: &str = "signin.dat";
const TABS: &str = "signin-tabs.dat";
/// Many times what sites need for this, and little enough to write while Windows shuts down.
const MOST: usize = 16 << 20;

/// Asks for the cookies that go with the engine. The page itself does nothing more.
pub fn collect(l: &Live, done: impl Fn(Vec<Value>) + 'static) {
    if let Ok(v) = l.view.cast::<ICoreWebView2_3>() {
        unsafe { let _ = v.Resume(); }
    }
    crate::tools::ask(&l.view, "Emulation.setScriptExecutionDisabled", json!({ "value": true }), |_| {});
    crate::tools::ask(&l.view, "Storage.getCookies", json!({}), move |r| {
        let all = r.ok().and_then(|mut r| match r["cookies"].take() { Value::Array(a) => Some(a), _ => None }).unwrap_or_default();
        done(all.iter().filter(|c| c["session"] == true).filter_map(to_set).collect());
    });
}

/// The same cookie as the engine wants it back.
fn to_set(c: &Value) -> Option<Value> {
    let (domain, path) = (c["domain"].as_str()?, c["path"].as_str()?);
    let mut new = json!({ "name": c["name"], "value": c["value"], "path": path });
    // Without a dot it belongs to that one host, which the engine only accepts as an address.
    let host = domain.trim_start_matches('.');
    if host != domain {
        new["domain"] = domain.into();
    }
    new["url"] = format!("{}://{host}{path}", if c["secure"] == true { "https" } else { "http" }).into();
    for k in ["secure", "httpOnly", "sameSite", "priority", "sourceScheme", "sourcePort", "partitionKey"] {
        if !c[k].is_null() {
            new[k] = c[k].clone();
        }
    }
    Some(new)
}

/// Gives the cookies to an engine that has just started. `Ev::PutBack` answers.
pub fn put_back(l: &Live, cookies: Vec<Value>) {
    let view = l.view.clone();
    crate::tools::ask(&l.view, "Storage.setCookies", json!({ "cookies": cookies.clone() }), move |r| {
        if r.is_ok() || cookies.is_empty() {
            return post(Ev::PutBack);
        }
        // One that isn't accepted spoils them all, so they go one by one.
        let left = Rc::new(std::cell::Cell::new(cookies.len()));
        for c in &cookies {
            let left = left.clone();
            crate::tools::ask(&view, "Network.setCookie", c.clone(), move |_| {
                left.set(left.get() - 1);
                if left.get() == 0 {
                    post(Ev::PutBack);
                }
            });
        }
    });
}

/// Keeps them until Drakonyx starts again, encrypted for this Windows account.
pub fn save(dir: &Path, cookies: &[Value]) {
    let sealed = if cookies.is_empty() { None } else { serde_json::to_vec(cookies).ok().and_then(|j| nord::protect(&j)) };
    match sealed {
        Some(s) if fs::write(dir.join(FILE), &s).is_ok() => {}
        _ => forget(dir),
    }
}

/// What `save` kept. Each is only used once.
pub fn load(dir: &Path) -> Vec<Value> {
    let found = fs::read(dir.join(FILE)).ok().and_then(|s| nord::unprotect(&s)).and_then(|j| serde_json::from_slice(&j).ok()).unwrap_or_default();
    forget(dir);
    found
}

fn forget(dir: &Path) {
    let _ = fs::remove_file(dir.join(FILE));
}

/// Deletes all that was kept.
pub fn forget_all(dir: &Path) {
    forget(dir);
    let _ = fs::remove_file(dir.join(TABS));
}

/// Keeps what pages stored for as long as their tab is open, with the place and address of the tab. Encrypted like the cookies.
pub fn save_tabs<'a>(dir: &Path, tabs: impl Iterator<Item = (usize, &'a str, &'a Packed)>) {
    let mut room = MOST;
    let all: Vec<Value> = tabs.filter(|(_, url, p)| address::origin(url).as_ref() == Some(&p.origin)).map(|(n, url, p)| json!([n, url, p.origin, p.items]))
        .filter(|v| { let size = v.to_string().len(); let fits = size <= room; if fits { room -= size } fits }).collect();
    let sealed = if all.is_empty() { None } else { serde_json::to_vec(&all).ok().and_then(|j| nord::protect(&j)) };
    if !sealed.is_some_and(|s| fs::write(dir.join(TABS), s).is_ok()) {
        let _ = fs::remove_file(dir.join(TABS));
    }
}

/// What `save_tabs` kept. Only used once, too.
pub fn load_tabs(dir: &Path) -> Vec<(usize, String, Packed)> {
    let found: Vec<(usize, String, String, Value)> = fs::read(dir.join(TABS)).ok().and_then(|s| nord::unprotect(&s)).and_then(|j| serde_json::from_slice(&j).ok()).unwrap_or_default();
    let _ = fs::remove_file(dir.join(TABS));
    found.into_iter().filter_map(|(n, url, origin, items)| pack(&url, items).filter(|p| p.origin == origin).map(|p| (n, url, p))).collect()
}

/// What a page stored for as long as its tab is open, and whose it is.
#[derive(Clone)]
pub struct Packed { pub origin: String, pub items: Value }

/// Fills the storage of the next page before that page can look. `Ev::Unpacked` answers.
pub fn unpack(l: &Live, id: u32, p: &Packed) -> windows::core::Result<()> {
    let js = format!("(()=>{{try{{if(top!==self||location.origin!=={})return;const s={};if(!sessionStorage.length)for(const k in s)sessionStorage.setItem(k,s[k])}}catch{{}}}})()",
        Value::from(p.origin.as_str()), p.items);
    unsafe {
        l.view.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(js), &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |_, script| {
            post(Ev::Unpacked { id, script });
            Ok(())
        })))
    }
}

/// What a page says it stored, or None if there is no answer: it is just falling asleep, or an error is shown in its place.
pub type Answer = Option<Option<Packed>>;

/// `source` is where the engine says the page is. What the page says about that is only believed if it's the same.
pub fn answer(source: &str, claimed: &Value, items: Value) -> Answer {
    let origin = address::origin(source)?;
    (claimed.as_str()?.trim_end_matches('/') == origin).then(|| pack(source, items))
}

/// Only http(s) pages have an origin of their own to give things back to.
pub fn pack(source: &str, items: Value) -> Option<Packed> {
    let origin = address::origin(source)?;
    items.as_object().is_some_and(|o| !o.is_empty()).then(|| Packed { origin: origin.trim_end_matches('/').into(), items })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_go_back_to_where_they_came_from() {
        let host = to_set(&json!({ "name": "__Host-s", "value": "1", "domain": "a.test", "path": "/", "secure": true, "httpOnly": true, "session": true, "expires": -1, "size": 9 })).unwrap();
        assert_eq!(host["url"], "https://a.test/");
        assert!(host["domain"].is_null() && host["httpOnly"] == true && host["expires"].is_null());
        let wide = to_set(&json!({ "name": "s", "value": "1", "domain": ".a.test", "path": "/x", "secure": false })).unwrap();
        assert_eq!((wide["domain"].as_str(), wide["url"].as_str()), (Some(".a.test"), Some("http://a.test/x")));
    }

    #[test]
    fn they_are_stored_encrypted_and_used_once() {
        let dir = std::env::temp_dir().join(format!("ember-signin-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let all = vec![json!({ "name": "s", "value": "very-secret" })];
        save(&dir, &all);
        let raw = fs::read(dir.join(FILE)).unwrap();
        assert!(!raw.windows(11).any(|w| w == b"very-secret"));
        assert_eq!(load(&dir), all);
        assert!(load(&dir).is_empty());
        save(&dir, &all);
        save(&dir, &[]);
        assert!(!dir.join(FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_tabs_stored_is_encrypted_and_used_once() {
        let dir = std::env::temp_dir().join(format!("ember-signin-tabs-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = pack("https://a.test/x", json!({ "token": "very-secret" })).unwrap();
        // The second tab has moved to another site, which must not get it.
        save_tabs(&dir, [(0, "https://a.test/y", &p), (1, "https://b.test/", &p)].into_iter());
        let raw = fs::read(dir.join(TABS)).unwrap();
        assert!(!raw.windows(11).any(|w| w == b"very-secret"));
        let back = load_tabs(&dir);
        assert_eq!(back.len(), 1);
        assert_eq!((back[0].0, back[0].1.as_str(), back[0].2.origin.as_str()), (0, "https://a.test/y", "https://a.test"));
        assert_eq!(back[0].2.items["token"], "very-secret");
        assert!(load_tabs(&dir).is_empty());
        let big = pack("https://a.test/", json!({ "a": "x".repeat(MOST) })).unwrap();
        save_tabs(&dir, [(0, "https://a.test/", &big), (1, "https://a.test/", &p)].into_iter());
        assert_eq!(load_tabs(&dir).iter().map(|t| t.0).collect::<Vec<_>>(), [1]);
        save_tabs(&dir, [(0, "https://a.test/", &p)].into_iter());
        save_tabs(&dir, [].into_iter());
        assert!(!dir.join(TABS).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn storage_belongs_to_a_site() {
        assert!(answer("https://a.test/x", &Value::Null, Value::Null).is_none());
        assert!(answer("https://a.test/x", &json!("null"), json!({})).is_none());
        assert!(answer("https://a.test/x", &json!("https://b.test"), json!({ "a": "1" })).is_none());
        assert!(answer("https://a.test/x", &json!("https://a.test"), json!({})).is_some_and(|p| p.is_none()));
        assert!(answer("https://a.test:8443/x", &json!("https://a.test:8443"), json!({ "a": "1" })).is_some_and(|p| p.is_some()));
        assert!(pack("about:blank", json!({ "a": "1" })).is_none());
        assert!(pack("https://a.test/x", json!({})).is_none());
        assert_eq!(pack("https://a.test/x", json!({ "a": "1" })).unwrap().origin, "https://a.test");
    }
}
