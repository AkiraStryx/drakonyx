//! The icons of bookmarked sites. They come from pages as they are visited and from another browser when
//! importing. Nothing is downloaded for them, and no other site's icon is kept.

use crate::{address, bookmarks::Bookmark, chromium, history::bare, store::write_atomic, ui::{self, Icon}};
use base64::{prelude::BASE64_STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, collections::{BTreeMap, HashMap, HashSet}, path::Path, rc::Rc};

#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct Saved {
    /// From the bookmarked page itself, rather than another page of the same site.
    exact: bool,
    /// Base64.
    png: String,
}

/// Icons by the address of the bookmark.
#[derive(Default)]
pub struct Icons {
    saved: BTreeMap<String, Saved>,
    drawn: RefCell<HashMap<String, Rc<Icon>>>,
    changed: bool,
}

/// What makes two addresses the same page here: not the scheme, "www.", a final slash or the #part.
fn page(url: &str) -> &str {
    bare(address::without_fragment(url)).trim_end_matches('/')
}

fn site(url: &str) -> Option<String> {
    address::host(url).map(|h| h.strip_prefix("www.").map(String::from).unwrap_or(h))
}

impl Icons {
    pub fn load(dir: &Path) -> Self {
        let saved = crate::store::read(&dir.join("icons.json")).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Icons { saved, ..Default::default() }
    }

    /// Saves if anything changed, leaving out bookmarks that no longer exist.
    pub fn save(&mut self, dir: &Path, bookmarks: &[Bookmark]) {
        let wanted: HashSet<&str> = bookmarks.iter().map(|b| b.url.as_str()).collect();
        let before = self.saved.len();
        self.saved.retain(|url, _| wanted.contains(url.as_str()));
        self.drawn.get_mut().retain(|url, _| wanted.contains(url.as_str()));
        if std::mem::take(&mut self.changed) || self.saved.len() != before {
            if let Ok(json) = serde_json::to_vec(&self.saved) {
                self.changed = write_atomic(&dir.join("icons.json"), &json).is_err();
            }
        }
    }

    pub fn get(&self, url: &str) -> Option<Rc<Icon>> {
        let mut drawn = self.drawn.borrow_mut();
        if !drawn.contains_key(url) {
            let png = BASE64_STANDARD.decode(&self.saved.get(url)?.png).ok()?;
            drawn.insert(url.into(), Icon::from_png(&png)?);
        }
        drawn.get(url).cloned()
    }

    fn put(&mut self, url: &str, exact: bool, png: String) -> bool {
        let new = Saved { exact, png };
        if self.saved.get(url) == Some(&new) {
            return false;
        }
        self.saved.insert(url.into(), new);
        self.drawn.get_mut().remove(url);
        self.changed = true;
        true
    }

    /// Takes the icon of a visited page for the bookmarks it suits. Returns whether any changed.
    pub fn visited(&mut self, url: &str, png: &[u8], bookmarks: &[Bookmark]) -> bool {
        let Some(from) = site(url) else { return false };
        let targets: Vec<(&str, bool)> = bookmarks.iter()
            .filter(|b| site(&b.url).as_ref() == Some(&from))
            .map(|b| (b.url.as_str(), page(&b.url) == page(url)))
            .filter(|(url, exact)| *exact || !self.saved.contains_key(*url))
            .collect();
        if targets.is_empty() {
            return false;
        }
        let Some(png) = ui::small_png(png).map(|p| BASE64_STANDARD.encode(p)) else { return false };
        targets.into_iter().fold(false, |any, (url, exact)| self.put(url, exact, png.clone()) || any)
    }

    /// Fills in icons from another browser. Those that Drakonyx got from the page itself are kept.
    pub fn import(&mut self, favicons: &Path, scratch: &Path, bookmarks: &[Bookmark]) -> Result<(), String> {
        let (mut pages, mut sites): (HashMap<&str, Vec<&str>>, HashMap<String, Vec<&str>>) = Default::default();
        for b in bookmarks.iter().filter(|b| !self.saved.get(&b.url).is_some_and(|s| s.exact)) {
            pages.entry(page(&b.url)).or_default().push(&b.url);
            if let Some(s) = site(&b.url) {
                sites.entry(s).or_default().push(&b.url);
            }
        }
        let mut best: HashMap<&str, (i64, Vec<u8>)> = HashMap::new();
        chromium::icons(favicons, scratch, |url, width, png| {
            // 32 pixels is ideal, then larger, then smaller.
            let size = if width >= 32 { 1000 - width.min(900) } else { width };
            let exact = pages.get(page(url)).into_iter().flatten().map(|b| (*b, size + 10_000));
            let same_site = site(url).and_then(|s| sites.get(&s)).into_iter().flatten().map(|b| (*b, size));
            for (bookmark, score) in exact.chain(same_site) {
                if best.get(bookmark).is_none_or(|b| b.0 < score) {
                    best.insert(bookmark, (score, png()));
                }
            }
        })?;
        for (url, (score, png)) in best {
            let exact = score >= 10_000;
            if let (Some(png), true) = (ui::small_png(&png), exact || !self.saved.contains_key(url)) {
                self.put(url, exact, BASE64_STANDARD.encode(png));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_go_to_the_right_bookmarks() {
        ui::start_gdiplus();
        let mark = |url: &str| Bookmark { title: "t".into(), url: url.into(), folder: vec![] };
        let marks = [mark("http://www.a.test/x/"), mark("https://a.test/y"), mark("https://b.test/"), mark("https://docs.a.test/")];
        let (red, blue) = (ui::test_png(200, 0xffff0000), ui::test_png(16, 0xff0000ff));
        let mut icons = Icons::default();
        let has = |i: &Icons| marks.iter().map(|m| i.saved.get(&m.url).map(|s| s.exact)).collect::<Vec<_>>();
        assert!(icons.visited("https://a.test/x#top", &red, &marks));
        assert_eq!(has(&icons), [Some(true), Some(false), None, None]);
        assert!(!icons.visited("https://a.test/other", &blue, &marks)); // both have one already
        assert!(icons.visited("https://a.test/y", &blue, &marks));
        assert_eq!(has(&icons), [Some(true), Some(true), None, None]);
        assert!(!icons.visited("https://c.test/", &red, &marks) && !icons.visited("https://b.test/", b"not an image", &marks));
        assert!(icons.get(&marks[0].url).is_some() && icons.get(&marks[2].url).is_none());
        // Large icons are stored small.
        assert_eq!(ui::png_size(&BASE64_STANDARD.decode(&icons.saved[&marks[0].url].png).unwrap()), Some((32, 32)));

        let dir = std::env::temp_dir().join(format!("ember-icons-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        icons.save(&dir, &marks[1..]);
        assert_eq!(Icons::load(&dir).saved.keys().collect::<Vec<_>>(), [&marks[1].url]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
