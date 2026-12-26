//! Extensions from the Chrome Web Store, which Brave uses as well, and from Opera's: which page offers one,
//! fetching and checking it, what it may do in plain words, and updates. The engine's side is in app/plugins.rs.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Store { #[default] Chrome, Opera }

/// One that is installed. Kept in state.json; its files are in `folder` below the "extensions" folder.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Extension {
    /// 32 letters a to p, made from the key its maker signs with. The engine uses the same.
    pub id: String,
    pub store: Store,
    /// How the store calls it in addresses: the id for Chrome's, the last part of the page's address for Opera's.
    pub slug: String,
    pub name: String,
    pub version: String,
    /// Name of the folder with this version, "<id>_<version>".
    pub folder: String,
    pub on: bool,
    /// Has its own button in the toolbar, rather than only being in the menu of extensions.
    pub pinned: bool,
    /// Paths within it: what its button opens, its settings, and its picture.
    pub popup: Option<String>,
    pub options: Option<String>,
    pub icon: Option<String>,
    /// Its button does something without a pop-up.
    pub clickable: bool,
    /// What the user agreed to, in plain words.
    pub may: Vec<String>,
    /// A newer version wants more than that, and waits here until the user agrees.
    pub waiting: Option<Box<Extension>>,
}

/// An extension that a page of a store shows.
#[derive(Clone, PartialEq, Debug)]
pub struct Offer { pub store: Store, pub slug: String }

/// The extension on this page of a store. Only for the stores' real addresses.
pub fn offered(_url: &str) -> Option<Offer> { None }

/// Fetches, checks and unpacks one into `dir`/extensions. Slow, for a thread of its own. `proxy`: the port of the VPN's
/// way out, if it is on. Never goes round it. The result is not switched on yet, and `may` is for asking the user.
pub fn fetch(_dir: &Path, _offer: &Offer, _proxy: Option<u16>) -> Result<Extension, String> { Err("Not there yet.".into()) }

/// Newer versions of these, unpacked. Slow. One that wants no more than was agreed to can simply replace the old one.
pub fn updates(_dir: &Path, _installed: &[Extension], _proxy: Option<u16>) -> Vec<Extension> { vec![] }

/// Deletes the folders that none of these uses any more.
pub fn tidy(_dir: &Path, _installed: &[Extension]) {}

pub fn folder(dir: &Path, e: &Extension) -> PathBuf {
    dir.join("extensions").join(&e.folder)
}
