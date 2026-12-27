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

pub fn forget(dir: &Path) {
    let _ = fs::remove_file(dir.join(FILE));
}

/// What a page stored for as long as its tab is open, and whose it is.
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
    fn storage_belongs_to_a_site() {
        assert!(pack("about:blank", json!({ "a": "1" })).is_none());
        assert!(pack("https://a.test/x", json!({})).is_none());
        assert_eq!(pack("https://a.test/x", json!({ "a": "1" })).unwrap().origin, "https://a.test");
    }
}
