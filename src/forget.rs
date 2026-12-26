//! Forgetting a site when its last tab closes, for the sites the user chose. Nothing here may ever touch another site.

use crate::{address, detour, tools};
use serde_json::{json, Value};
use std::{cell::Cell, collections::{BTreeMap, BTreeSet}, rc::Rc};
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;

/// Sites whose data is to be deleted, each with the origins that are known to have stored some.
pub type Due = BTreeMap<String, BTreeSet<String>>;

/// The chosen sites that a tab showed and no other tab does. Tabs are given by the origins they have shown, private ones as empty.
pub fn closed(chosen: &BTreeSet<String>, tab: &BTreeSet<String>, others: &[BTreeSet<String>]) -> BTreeSet<String> {
    let open = shown(chosen, others);
    shown(chosen, std::slice::from_ref(tab)).into_iter().filter(|s| !open.contains(s)).collect()
}

/// The chosen sites among those that tabs have shown.
pub fn shown(chosen: &BTreeSet<String>, tabs: &[BTreeSet<String>]) -> BTreeSet<String> {
    tabs.iter().flatten().filter_map(|o| detour::site_of(o)).filter(|s| chosen.contains(s)).collect()
}

/// Whether a cookie goes with one of these sites, as the engine lists it or as `signin` keeps it.
pub fn takes(due: &Due, c: &Value) -> bool {
    let of = |url: &Value| url.as_str().and_then(detour::site_of).is_some_and(|s| due.contains_key(&s));
    if c["partitionKeyOpaque"] == true {
        return false;
    }
    // Kept apart for the site it was used in, so it is that site's.
    match &c["partitionKey"] {
        Value::Null => {}
        Value::Object(k) => return k.get("topLevelSite").is_some_and(of),
        key => return of(key),
    }
    match c["domain"].as_str() {
        Some(d) => due.contains_key(&detour::site(&d.trim_start_matches('.').to_ascii_lowercase())),
        None => of(&c["url"]),
    }
}

/// Where these sites can have stored something.
fn origins(due: &Due, cookies: &[Value]) -> BTreeSet<String> {
    let hosts = cookies.iter().filter(|c| c["partitionKey"].is_null()).filter_map(|c| Some(c["domain"].as_str()?.trim_start_matches('.').to_string()));
    let usual = due.keys().flat_map(|s| [s.clone(), format!("www.{s}")]).chain(hosts).flat_map(|h| [format!("https://{h}"), format!("http://{h}")]);
    // Whatever the list says, only what is part of the site.
    due.values().flatten().filter_map(|o| address::origin(o)).chain(usual).filter(|o| detour::site_of(o).is_some_and(|s| due.contains_key(&s))).collect()
}

/// Deletes the cookies and stored data of these sites, and of no others. `done` is called with whether all of it is gone.
pub fn purge(view: &ICoreWebView2, due: Due, done: impl Fn(bool) + 'static) {
    let (page, done) = (view.clone(), Rc::new(done));
    list(view, move |all| {
        let Some(all) = all else { return done(false) };
        let gone: Vec<Value> = all.into_iter().filter(|c| takes(&due, c)).collect();
        let mut work: Vec<(&str, Value)> = gone.iter().map(|c| {
            let mut which = json!({ "name": c["name"], "domain": c["domain"], "path": c["path"] });
            if !c["partitionKey"].is_null() {
                which["partitionKey"] = c["partitionKey"].clone();
            }
            ("Network.deleteCookies", which)
        }).collect();
        // Not "all", which would include cookies and what isn't kept by origin.
        work.extend(origins(&due, &gone).into_iter().map(|o| ("Storage.clearDataForOrigin",
            json!({ "origin": o, "storageTypes": "file_systems,indexeddb,local_storage,websql,service_workers,cache_storage,storage_buckets" }))));
        if work.is_empty() {
            return done(true);
        }
        let (left, fine) = (Rc::new(Cell::new(work.len())), Rc::new(Cell::new(true)));
        for (method, params) in work {
            let (left, fine, page, due, done) = (left.clone(), fine.clone(), page.clone(), due.clone(), done.clone());
            let answers = page.clone();
            tools::ask(&page, method, params, move |r| {
                fine.set(fine.get() && r.is_ok());
                left.set(left.get() - 1);
                if left.get() == 0 {
                    let (fine, due, done) = (fine.get(), due.clone(), done.clone());
                    list(&answers, move |all| done(fine && all.is_some_and(|all| !all.iter().any(|c| takes(&due, c)))));
                }
            });
        }
    });
}

fn list(view: &ICoreWebView2, then: impl Fn(Option<Vec<Value>>) + 'static) {
    tools::ask(view, "Storage.getCookies", json!({}), move |r| then(r.ok().and_then(|mut r| match r["cookies"].take() { Value::Array(a) => Some(a), _ => None })));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(all: &[&str]) -> BTreeSet<String> {
        all.iter().map(|s| s.to_string()).collect()
    }
    fn due(all: &[&str]) -> Due {
        all.iter().map(|s| (s.to_string(), BTreeSet::new())).collect()
    }

    #[test]
    fn a_site_goes_with_its_last_tab() {
        let chosen = set(&["a.com", "me.github.io"]);
        let gone = |tab: &[&str], others: &[&[&str]]| closed(&chosen, &set(tab), &others.iter().map(|o| set(o)).collect::<Vec<_>>());
        assert_eq!(gone(&["https://www.a.com"], &[]), set(&["a.com"]));
        assert_eq!(gone(&["https://www.a.com"], &[&["https://b.com"]]), set(&["a.com"]));
        assert_eq!(gone(&["https://a.com:8443", "https://me.github.io"], &[]), set(&["a.com", "me.github.io"]));
        // Another tab still has it, or went on from it to somewhere else, such as to sign in.
        assert!(gone(&["https://www.a.com"], &[&["https://shop.a.com"]]).is_empty());
        assert!(gone(&["https://www.a.com"], &[&["https://a.com", "https://accounts.google.com"]]).is_empty());
        // Not chosen, only alike, or private.
        assert!(gone(&["https://b.com"], &[]).is_empty() && gone(&["https://nota.com"], &[]).is_empty() && gone(&["https://a.com.evil.com"], &[]).is_empty());
        assert!(gone(&["https://you.github.io"], &[]).is_empty() && gone(&["https://github.io"], &[]).is_empty() && gone(&[], &[]).is_empty());
        assert!(closed(&BTreeSet::new(), &set(&["https://a.com"]), &[]).is_empty());
    }

    #[test]
    fn takes_only_the_cookies_of_the_site() {
        let d = due(&["a.com", "me.github.io", "127.0.0.1"]);
        for yes in [json!({ "domain": "a.com" }), json!({ "domain": ".a.com" }), json!({ "domain": ".x.y.A.com" }), json!({ "domain": "me.github.io" }), json!({ "domain": "127.0.0.1" }), json!({ "url": "https://www.a.com/x" }),
            json!({ "domain": "tracker.com", "partitionKey": { "topLevelSite": "https://a.com", "hasCrossSiteAncestor": true } }), json!({ "domain": "tracker.com", "partitionKey": "https://a.com" })] {
            assert!(takes(&d, &yes), "{yes}");
        }
        for no in [json!({ "domain": "nota.com" }), json!({ "domain": ".com" }), json!({ "domain": "a.com.evil.com" }), json!({ "domain": "you.github.io" }), json!({ "domain": ".github.io" }), json!({ "domain": "10.0.0.1" }), json!({}), json!({ "domain": "" }),
            json!({ "domain": "a.com", "partitionKey": { "topLevelSite": "https://b.com" } }), json!({ "domain": "a.com", "partitionKey": "https://b.com" }), json!({ "domain": "a.com", "partitionKeyOpaque": true }), json!({ "url": "https://b.com/?a.com" })] {
            assert!(!takes(&d, &no), "{no}");
        }
        assert!(!takes(&Due::new(), &json!({ "domain": "a.com" })) && !takes(&Due::new(), &json!({})));
    }

    #[test]
    fn clears_only_origins_of_the_site() {
        let mut d = due(&["a.com"]);
        d.insert("a.com".into(), set(&["https://shop.a.com:8443", "https://b.com", "junk", "https://a.com.evil.com"])); // as if the file had been changed by hand
        let all = origins(&d, &[json!({ "domain": ".x.a.com" }), json!({ "domain": "tracker.com", "partitionKey": "https://a.com" })]);
        assert_eq!(all, set(&["https://shop.a.com:8443", "https://a.com", "http://a.com", "https://www.a.com", "http://www.a.com", "https://x.a.com", "http://x.a.com"]));
        assert!(origins(&Due::new(), &[]).is_empty());
    }
}
