//! Bookmarks, and importing them from another browser.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashSet, fs, path::{Path, PathBuf}};

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
    /// Names of the folders it is in, outermost first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folder: Vec<String>,
}

/// A profile of another browser that has something to import.
pub struct Source {
    pub name: String,
    dir: PathBuf,
}

impl Source {
    pub fn bookmarks(&self) -> PathBuf {
        self.dir.join("Bookmarks")
    }
    pub fn icons(&self) -> PathBuf {
        self.dir.join("Favicons")
    }
    pub fn history(&self) -> PathBuf {
        self.dir.join("History")
    }
}

#[derive(Default, PartialEq, Debug)]
pub struct Outcome {
    pub added: usize,
    pub repeated: usize,
    pub unsupported: usize,
}

/// Looks for profiles of other browsers. Only checks which exist: no bookmarks or history are read.
pub fn profiles(local: &Path, roaming: &Path) -> Vec<Source> {
    let mut found = vec![];
    for (name, root) in [("Chrome", local.join("Google/Chrome/User Data")), ("Edge", local.join("Microsoft/Edge/User Data")), ("Opera", roaming.join("Opera Software/Opera Stable")),
        ("Opera GX", roaming.join("Opera Software/Opera GX Stable")), ("Vivaldi", local.join("Vivaldi/User Data")), ("Brave", local.join("BraveSoftware/Brave-Browser/User Data")),
        ("Chromium", local.join("Chromium/User Data"))] {
        let names: Value = fs::read(root.join("Local State")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut profiles: Vec<Source> = fs::read_dir(&root).into_iter().flatten().flatten().map(|d| d.path())
            .chain([root.clone()]) // where older versions of Opera keep it
            .filter_map(|dir| {
                let id = dir.file_name()?.to_string_lossy().into_owned();
                let label = names["profile"]["info_cache"][&id]["name"].as_str().unwrap_or(&id).to_string();
                let source = Source { name: label, dir };
                (source.bookmarks().is_file() || source.history().is_file()).then_some(source)
            })
            .collect();
        profiles.sort_by(|a, b| a.dir.cmp(&b.dir));
        let several = profiles.len() > 1;
        found.extend(profiles.into_iter().map(|p| Source { name: if several { format!("{name}: {}", p.name) } else { name.into() }, ..p }));
    }
    found
}

/// Every folder, as a bookmark inside it and how deep the folder is.
pub fn folders(marks: &[Bookmark]) -> Vec<(usize, usize)> {
    let mut seen = HashSet::new();
    marks.iter().enumerate().flat_map(|(i, b)| (1..=b.folder.len()).map(move |d| (i, d)))
        .filter(|&(i, d)| seen.insert(&marks[i].folder[..d])).collect()
}

pub fn rename_folder(marks: &mut [Bookmark], path: &[String], name: &str) {
    for b in marks.iter_mut().filter(|b| b.folder.starts_with(path)) {
        b.folder[path.len() - 1] = name.into();
    }
}

/// Puts bookmarks in the order of these groups. Any that are in no group go last.
pub fn regroup(marks: &mut Vec<Bookmark>, groups: &[Vec<usize>]) {
    let mut old: Vec<Option<Bookmark>> = marks.drain(..).map(Some).collect();
    let order = groups.iter().flatten().copied().chain(0..old.len()).collect::<Vec<_>>();
    marks.extend(order.into_iter().filter_map(|i| old.get_mut(i)?.take()));
}

pub fn import(source: &Source, into: &mut Vec<Bookmark>) -> Result<Outcome, String> {
    let bytes = fs::read(source.bookmarks()).map_err(|e| e.to_string())?;
    let json: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let roots = &json["roots"];
    if !roots.is_object() {
        return Err("The file isn't in the format Chrome uses.".into());
    }
    let mut have: HashSet<(String, Vec<String>)> = into.iter().map(|b| (b.url.clone(), b.folder.clone())).collect();
    let mut out = Outcome::default();
    // The bar's contents go to the top level, as they are in the other browser.
    for (root, folder) in [("bookmark_bar", vec![]), ("other", vec!["Other bookmarks".into()]), ("synced", vec!["Mobile bookmarks".into()])] {
        walk(&roots[root]["children"], &folder, &mut have, into, &mut out);
    }
    Ok(out)
}

fn walk(children: &Value, folder: &[String], have: &mut HashSet<(String, Vec<String>)>, into: &mut Vec<Bookmark>, out: &mut Outcome) {
    for node in children.as_array().into_iter().flatten() {
        let name = node["name"].as_str().unwrap_or("").trim().to_string();
        if node["type"] == "folder" {
            let mut path = folder.to_vec();
            path.push(if name.is_empty() { "Folder".into() } else { name });
            walk(&node["children"], &path, have, into, out);
        } else if let Some(url) = node["url"].as_str() {
            if !["https://", "http://", "file:///"].iter().any(|p| url.starts_with(p)) {
                out.unsupported += 1; // the browser's own pages, and scripts
            } else if have.insert((url.into(), folder.to_vec())) {
                into.push(Bookmark { title: if name.is_empty() { url.into() } else { name }, url: url.into(), folder: folder.to_vec() });
                out.added += 1;
            } else {
                out.repeated += 1;
            }
        }
    }
}

/// Moves a bookmark into a folder, after what is already in it. The bar shows a folder where its
/// first bookmark is, so putting it anywhere before that would move the folder as well.
pub fn put(marks: &mut Vec<Bookmark>, index: usize, folder: Vec<String>) {
    if index >= marks.len() || marks[index].folder == folder {
        return;
    }
    let mut mark = marks.remove(index);
    let last = marks.iter().rposition(|b| !folder.is_empty() && b.folder.starts_with(&folder))
        .or_else(|| marks.iter().rposition(|b| !folder.is_empty() && b.folder.first() == folder.first()));
    mark.folder = folder;
    marks.insert(last.map_or(index, |l| l + 1), mark);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_stay_where_they_are() {
        let mark = |url: &str, folder: &[&str]| Bookmark { title: "t".into(), url: url.into(), folder: folder.iter().map(|f| f.to_string()).collect() };
        let start = vec![mark("a", &[]), mark("b", &[]), mark("w", &["Work"]), mark("x", &["Work", "Deep"]), mark("c", &[])];
        let after = |index: usize, folder: &[&str]| {
            let mut all = start.clone();
            put(&mut all, index, folder.iter().map(|f| f.to_string()).collect());
            all.iter().map(|b| b.url.clone()).collect::<String>()
        };
        assert_eq!(after(0, &["Work"]), "bwxac");
        assert_eq!(after(4, &["Work", "Deep"]), "abwxc");
        assert_eq!(after(0, &["New"]), "abwxc");
        assert_eq!(after(2, &[]), "abwxc");
        assert_eq!(after(9, &[]), "abwxc");
    }


    #[test]
    fn folders_can_be_changed() {
        let mark = |url: &str, folder: &[&str]| Bookmark { title: "t".into(), url: url.into(), folder: folder.iter().map(|f| f.to_string()).collect() };
        let mut marks = vec![mark("a", &["Work"]), mark("b", &[]), mark("c", &["Work", "Deep"]), mark("d", &["Play", "Deep"])];
        assert_eq!(folders(&marks), [(0, 1), (2, 2), (3, 1), (3, 2)]);
        rename_folder(&mut marks, &["Work".into(), "Deep".into()], "Deeper");
        assert_eq!((marks[2].folder[1].as_str(), marks[3].folder[1].as_str()), ("Deeper", "Deep"));
        rename_folder(&mut marks, &["Work".into()], "Job");
        assert_eq!((marks[0].folder.clone(), marks[2].folder[0].as_str()), (vec!["Job".to_string()], "Job"));
        regroup(&mut marks, &[vec![1], vec![3], vec![0]]);
        assert_eq!(marks.iter().map(|b| b.url.as_str()).collect::<String>(), "bdac");
        regroup(&mut marks, &[vec![0, 0, 9]]);
        assert_eq!(marks.len(), 4);
    }

    #[test]
    fn imports_folders_once() {
        let root = std::env::temp_dir().join(format!("ember-import-{}", std::process::id()));
        let profile = root.join("Google/Chrome/User Data/Default");
        fs::create_dir_all(&profile).unwrap();
        fs::write(profile.join("Bookmarks"), r#"{"roots":{
            "bookmark_bar":{"type":"folder","name":"Bookmarks","children":[
                {"type":"url","name":"A","url":"https://a.test/"},
                {"type":"folder","name":"Work","children":[{"type":"url","name":"","url":"https://b.test/"},
                    {"type":"folder","name":"Deep","children":[{"type":"url","name":"C","url":"https://c.test/"}]}]},
                {"type":"url","name":"Settings","url":"chrome://settings/"},{"type":"url","name":"js","url":"javascript:alert(1)"}]},
            "other":{"type":"folder","children":[{"type":"url","name":"A","url":"https://a.test/"}]}}}"#).unwrap();
        let sources = profiles(&root, &root);
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].name, "Chrome");
        let mut marks = vec![];
        assert_eq!(import(&sources[0], &mut marks), Ok(Outcome { added: 4, repeated: 0, unsupported: 2 }));
        assert_eq!(marks[2].folder, ["Work", "Deep"]);
        assert_eq!(marks[1].title, "https://b.test/");
        assert_eq!(marks[3].folder, ["Other bookmarks"]);
        assert_eq!(import(&sources[0], &mut marks), Ok(Outcome { added: 0, repeated: 4, unsupported: 2 }));
        fs::write(profile.join("Bookmarks"), "{}").unwrap();
        assert!(import(&sources[0], &mut marks).is_err());
        assert_eq!(marks.len(), 4);
        fs::remove_dir_all(root).unwrap();
    }
}
