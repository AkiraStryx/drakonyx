//! Pages visited, and the address suggestions made from them. Nothing here uses the network.

use crate::{address, bookmarks::Bookmark, store::write_atomic};
use serde::{Deserialize, Serialize};
use std::{collections::{HashMap, HashSet}, path::Path};

pub const MAX_PAGES: usize = 5000;
pub const MAX_AGE: u64 = 90 * DAY;
const DAY: u64 = 24 * 3600;

#[derive(Serialize, Deserialize, Clone)]
pub struct Visit {
    pub url: String,
    pub title: String,
    /// Seconds since 1970.
    pub last: u64,
    pub count: u32,
}

/// One entry per address, oldest first.
#[derive(Default)]
pub struct History {
    pub pages: Vec<Visit>,
    pub changed: bool,
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl History {
    pub fn load(dir: &Path) -> Self {
        let mut pages: Vec<Visit> =
            crate::store::read(&dir.join("history.json")).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let oldest = now().saturating_sub(MAX_AGE);
        let before = pages.len();
        pages.retain(|p| p.last >= oldest);
        // Those that are too old go from the disk as well.
        History { changed: pages.len() < before, pages }
    }

    pub fn save(&mut self, dir: &Path) {
        if std::mem::take(&mut self.changed) {
            if let Ok(json) = serde_json::to_vec(&self.pages) {
                self.changed = write_atomic(&dir.join("history.json"), &json).is_err();
            }
        }
    }

    pub fn visit(&mut self, url: &str, title: &str, now: u64) {
        let url = address::without_login(address::without_fragment(url));
        let url = url.as_str();
        if address::host(url).is_none() {
            return; // only web pages
        }
        if url.len() > 2000 {
            return; // such as a page that keeps its data in the address
        }
        let title = title.char_indices().nth(300).map_or(title, |(i, _)| &title[..i]);
        let old = self.pages.iter().rposition(|p| p.url == url).map(|i| self.pages.remove(i));
        let mut page = old.unwrap_or_else(|| Visit { url: url.into(), title: String::new(), last: 0, count: 0 });
        if now.saturating_sub(page.last) > 60 {
            page.count += 1; // a reload straight away isn't another visit
        }
        page.last = now;
        if !title.is_empty() {
            page.title = title.into();
        }
        self.pages.push(page);
        if self.pages.len() > MAX_PAGES {
            // A site with many pages makes room itself, so one that keeps reloading can't push out all the others.
            let site = address::host(url);
            let own = |p: &Visit| address::host(&p.url) == site;
            let crowded = self.pages.iter().filter(|p| own(p)).count() > MAX_PAGES / 10;
            let old = if crowded { self.pages.iter().position(own).unwrap_or(0) } else { 0 };
            self.pages.remove(old);
        }
        self.changed = true;
    }

    /// Merges in pages from another browser. Returns how many are new here, and how many were known.
    pub fn import(&mut self, visits: Vec<Visit>, now: u64) -> (usize, usize) {
        let mut at: HashMap<String, usize> = self.pages.iter().enumerate().map(|(i, p)| (p.url.clone(), i)).collect();
        let had = self.pages.len();
        let mut known = HashSet::new();
        for mut v in visits {
            v.url = address::without_fragment(&v.url).into();
            v.last = v.last.min(now);
            if address::host(&v.url).is_none() {
                continue;
            }
            let Some(&i) = at.get(&v.url) else {
                at.insert(v.url.clone(), self.pages.len());
                self.pages.push(v);
                continue;
            };
            if i < had {
                known.insert(i);
            }
            let p = &mut self.pages[i];
            if p.title.is_empty() || v.last > p.last && !v.title.is_empty() {
                p.title = v.title;
            }
            // The larger count, not the sum, so that importing twice changes nothing.
            p.count = p.count.max(v.count);
            p.last = p.last.max(v.last);
        }
        let added: HashSet<String> = self.pages[had..].iter().map(|p| p.url.clone()).collect();
        self.pages.sort_by_key(|p| p.last);
        let extra = self.pages.len().saturating_sub(MAX_PAGES);
        self.pages.drain(..extra);
        self.changed = true;
        (self.pages.iter().filter(|p| added.contains(&p.url)).count(), known.len())
    }

    pub fn set_title(&mut self, url: &str, title: &str) {
        let url = address::without_fragment(url);
        if let Some(p) = self.pages.iter_mut().rev().find(|p| p.url == url) {
            p.title = title.into();
            self.changed = true;
        }
    }

    pub fn remove(&mut self, url: &str) {
        self.pages.retain(|p| p.url != url);
        self.changed = true;
    }

    pub fn clear(&mut self) {
        self.pages.clear();
        self.changed = true;
    }
}

/// An address without the parts nobody types.
pub fn bare(url: &str) -> &str {
    let s = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
    s.strip_prefix("www.").unwrap_or(s)
}

/// Whether every word of `query` (lower case) appears in the address or title.
pub fn matches(query: &str, url: &str, title: &str) -> bool {
    let text = format!("{} {}", bare(url), title).to_lowercase();
    query.split_whitespace().all(|w| text.contains(w))
}

pub struct Suggestion {
    pub url: String,
    pub title: String,
    pub bookmark: bool,
}

pub fn suggest(query: &str, history: &History, bookmarks: &[Bookmark], now: u64, limit: usize) -> Vec<Suggestion> {
    let query = query.trim().to_lowercase();
    let query = bare(&query);
    let Some(first) = query.split_whitespace().next() else { return vec![] };
    let marked: HashSet<&str> = bookmarks.iter().map(|b| b.url.as_str()).collect();
    let visited: HashSet<&str> = history.pages.iter().map(|p| p.url.as_str()).collect();

    let pages = history.pages.iter().map(|p| (p.url.as_str(), p.title.as_str(), p.count, p.last));
    let unvisited = bookmarks.iter().filter(|b| !visited.contains(b.url.as_str())).map(|b| (b.url.as_str(), b.title.as_str(), 0, 0));
    let mut found: Vec<(f64, Suggestion)> = pages.chain(unvisited)
        .filter(|(url, title, ..)| matches(query, url, title))
        .map(|(url, title, count, last)| {
            let mut score = (1.0 + count as f64).ln() * 10.0;
            score += 15.0 * (-(now.saturating_sub(last) as f64) / (14 * DAY) as f64).exp();
            if bare(url).to_lowercase().starts_with(query) {
                score += 100.0;
            }
            if title.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(first)) {
                score += 30.0;
            }
            let bookmark = marked.contains(url);
            if bookmark {
                score += 20.0;
            }
            // A site's front page is usually meant, rather than something deep inside it.
            score -= (url.len() as f64 / 10.0).min(15.0);
            (score, Suggestion { url: url.into(), title: title.into(), bookmark })
        })
        .collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut seen = HashSet::new();
    found.into_iter().map(|(_, s)| s)
        .filter(|s| seen.insert(bare(&s.url).trim_end_matches('/').to_string()))
        .take(limit).collect()
}

/// "Today", "Yesterday" or a date, and the time of day. `offset` is the local time zone in seconds.
pub fn day_and_time(at: u64, now: u64, offset: i64) -> (String, String) {
    let local = at as i64 + offset;
    let day = local.div_euclid(DAY as i64);
    let ago = (now as i64 + offset).div_euclid(DAY as i64) - day;
    let minutes = local.rem_euclid(DAY as i64) / 60;
    let time = format!("{:02}:{:02}", minutes / 60, minutes % 60);
    let name = match ago {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => {
            const DAYS: [&str; 7] = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"];
            const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July",
                "August", "September", "October", "November", "December"];
            // Days to a calendar date, counting years from March so that leap days come last.
            let z = day + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z.rem_euclid(146_097);
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let month = (mp + 2) % 12;
            let year = yoe + era * 400 + (month < 2) as i64;
            format!("{} {} {} {year}", DAYS[day.rem_euclid(7) as usize], doy - (153 * mp + 2) / 5 + 1, MONTHS[month as usize])
        }
    };
    (name, time)
}

#[cfg(test)]
mod tests {
    use super::*;
    const NOW: u64 = 1_798_200_000;

    fn history(pages: &[(&str, &str, u32, u64)]) -> History {
        let pages = pages.iter().map(|&(url, title, count, days)| Visit { url: url.into(), title: title.into(), count, last: NOW - days * DAY });
        History { pages: pages.collect(), changed: false }
    }
    fn urls(q: &str, h: &History, b: &[Bookmark]) -> Vec<String> {
        suggest(q, h, b, NOW, 8).into_iter().map(|s| s.url).collect()
    }

    #[test]
    fn records_each_page_once() {
        let mut h = History::default();
        h.visit("https://a.test/#top", "A", NOW);
        h.visit("https://b.test/", "B", NOW + 10);
        h.visit("https://a.test/", "", NOW + 20);
        h.visit("https://a.test/", "A2", NOW + 500);
        h.visit("file:///c:/x", "no", NOW);
        assert_eq!(h.pages.iter().map(|p| (p.url.as_str(), p.title.as_str(), p.count)).collect::<Vec<_>>(),
            [("https://b.test/", "B", 1), ("https://a.test/", "A2", 2)]);
    }

    #[test]
    fn a_site_cannot_push_out_the_others() {
        let mut h = History::default();
        for i in 0..MAX_PAGES as u64 {
            h.visit(&format!("https://site{}.test/{i}", i % 100), "", NOW);
        }
        for i in 0..2 * MAX_PAGES as u64 {
            h.visit(&format!("https://noisy.test/?{i}"), "", NOW + i);
        }
        let noisy = h.pages.iter().filter(|p| p.url.contains("noisy")).count();
        assert_eq!((h.pages.len(), noisy), (MAX_PAGES, MAX_PAGES / 10));
        assert_eq!(h.pages.last().unwrap().url, format!("https://noisy.test/?{}", 2 * MAX_PAGES - 1));
    }

    #[test]
    fn importing_merges_once() {
        let mut h = history(&[("https://a.test/", "A here", 5, 1), ("https://b.test/", "", 1, 3)]);
        let theirs = || history(&[("https://a.test/#x", "A there", 2, 2), ("https://b.test/", "B", 9, 1), ("https://c.test/#1", "C", 1, 4),
            ("https://c.test/#2", "C2", 3, 2), ("chrome://settings/", "no", 1, 1)]).pages;
        assert_eq!(h.import(theirs(), NOW), (1, 2));
        let all = |h: &History| h.pages.iter().map(|p| (p.url.clone(), p.title.clone(), p.count, (NOW - p.last) / DAY)).collect::<Vec<_>>();
        let first = all(&h);
        assert_eq!(first.iter().map(|p| (p.0.as_str(), p.1.as_str(), p.2, p.3)).collect::<Vec<_>>(),
            [("https://c.test/", "C2", 3, 2), ("https://a.test/", "A here", 5, 1), ("https://b.test/", "B", 9, 1)]);
        assert_eq!(h.import(theirs(), NOW), (0, 3));
        assert_eq!(all(&h), first);
        let many = (0..6000).map(|i| Visit { url: format!("https://m.test/{i}"), title: String::new(), last: NOW - 30 * DAY - i, count: 1 }).collect();
        assert_eq!(h.import(many, NOW), (4997, 0));
        assert_eq!(h.pages.len(), MAX_PAGES);
    }

    #[test]
    fn best_match_comes_first() {
        let h = history(&[
            ("https://github.com/ember/ember-browser", "Ember browser", 1, 0),
            ("https://news.test/github-outage", "GitHub is down", 9, 0),
            ("https://github.com/", "GitHub", 3, 5),
        ]);
        assert_eq!(urls("gith", &h, &[])[0], "https://github.com/");
        assert_eq!(urls("https://www.gith", &h, &[]).len(), 3);
        assert_eq!(urls("ember github", &h, &[]), ["https://github.com/ember/ember-browser"]);
        assert!(urls("zzz", &h, &[]).is_empty() && urls("  ", &h, &[]).is_empty());
    }

    #[test]
    fn bookmarks_are_suggested_without_repeats() {
        let mark = |url: &str| Bookmark { title: "Recipes".into(), url: url.into(), folder: vec![] };
        let h = history(&[("https://food.test/", "Recipes", 1, 1), ("http://www.food.test", "Recipes", 1, 30)]);
        assert_eq!(urls("recip", &h, &[mark("https://food.test/"), mark("https://cook.test/")]).len(), 2);
    }

    #[test]
    fn dates() {
        let (day, time) = day_and_time(NOW - 3 * DAY, NOW, 0);
        assert_eq!((day.as_str(), time.as_str()), ("Tuesday 22 December 2026", "12:00"));
        assert_eq!(day_and_time(NOW - DAY, NOW, 3600).0, "Yesterday");
        assert_eq!(day_and_time(1_709_164_800, NOW, 0).0, "Thursday 29 February 2024");
    }
}
