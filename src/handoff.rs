//! Links that belong to another program, such as a place in Second Life, a Discord invite or an email address.

use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::{Foundation::HWND, System::Registry::{RegGetValueW, HKEY_CLASSES_ROOT, RRF_RT_ANY}, UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL}};

/// What the web engine or Drakonyx opens itself.
const OURS: &[&str] = &["http", "https", "about", "data", "blob", "javascript", "file", "filesystem", "view-source", "ws", "wss", "ftp", "edge", "chrome",
    "chrome-extension", "chrome-error", "chrome-search", "chrome-untrusted", "chrome-native", "devtools", "extension", "read", "drakonyx", "ember"];

/// Parts of Windows that websites have used to attack it, and Edge, which would only take the user out of Drakonyx.
const REFUSED: &[&str] = &["afp", "disk", "disks", "hcp", "ie.http", "its", "jar", "ldap", "microsoft-edge", "mk", "nntp", "res", "rlogin", "search", "search-ms",
    "shell", "telnet", "tn3270", "vbscript", "vnd.ms.radio", "windows.tbauth", "windowsdefender", "wpad"];
/// Of Windows' own many kinds, only these are for links on websites.
const MICROSOFT: &[&str] = &["ms-windows-store", "ms-word", "ms-excel", "ms-powerpoint", "ms-outlook", "ms-teams"];

fn scheme(url: &str) -> Option<String> {
    let s = url.split_once(':')?.0;
    (s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))).then(|| s.to_ascii_lowercase())
}

/// Whether an address that the engine reports is for another program.
pub fn external(url: &str) -> bool {
    scheme(url).is_some_and(|s| !OURS.contains(&s.as_str()))
}

pub enum Way {
    /// The name of the program, and the kind of link it is registered for if that isn't this one.
    Program(String, Option<&'static str>),
    /// Nothing here opens it, but this page shows the same.
    Page(String),
    Nothing(String),
    Refused,
}

pub fn way(url: &str) -> Way {
    let Some(s) = scheme(url).filter(|s| external(url) && !REFUSED.contains(&s.as_str()) && !s.contains("assocprotocol") && (!s.starts_with("ms-") || MICROSOFT.contains(&s.as_str()))) else { return Way::Refused };
    if clean(url).is_none() {
        return Way::Refused;
    }
    if let Some(name) = program(&s) {
        return Way::Program(name, None);
    }
    if s == "secondlife" {
        // Some viewers only register for the other name of these links, but open both.
        if let Some(name) = program("hop") {
            return Way::Program(name, Some("hop"));
        }
        if let Some(page) = on_the_map(url) {
            return Way::Page(page);
        }
    }
    Way::Nothing(s)
}

/// The program that Windows opens this kind of link with.
fn program(scheme: &str) -> Option<String> {
    // Names of file types and parts of Windows are answered as well, but only a kind of link is marked as one.
    unsafe { RegGetValueW(HKEY_CLASSES_ROOT, &HSTRING::from(scheme), w!("URL Protocol"), RRF_RT_ANY, None, None, None) }.ok().ok()?;
    // Windows' own question which app to use, which it shows when there is none.
    if ask(scheme, ASSOCSTR_EXECUTABLE).is_some_and(|p| p.to_ascii_lowercase().ends_with("\\openwith.exe")) {
        return None;
    }
    ask(scheme, ASSOCSTR_FRIENDLYAPPNAME)
}

fn ask(scheme: &str, what: ASSOCSTR) -> Option<String> {
    let mut name = [0u16; 260];
    let mut n = name.len() as u32;
    unsafe { AssocQueryStringW(ASSOCF_IS_PROTOCOL, what, &HSTRING::from(scheme), PCWSTR::null(), Some(PWSTR(name.as_mut_ptr())), &mut n) }.ok().ok()?;
    let name = String::from_utf16_lossy(name.split(|c| *c == 0).next()?).trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// The address as it may stand in a command line: nothing in it can end the argument it is in.
fn clean(url: &str) -> Option<String> {
    let mut out = String::with_capacity(url.len());
    for b in url.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b) { out.push(b as char) } else { out.push_str(&format!("%{b:02X}")) }
    }
    (out.len() <= 2000).then_some(out)
}

/// The public map's page for a place in Second Life.
fn on_the_map(url: &str) -> Option<String> {
    let path = clean(url)?.split_once(':')?.1.trim_start_matches('/').split(['?', '#']).next()?.to_string();
    let path = path.strip_prefix("app/teleport/").or(path.strip_prefix("app/region/")).unwrap_or(&path);
    let mut parts = path.split('/').filter(|p| !p.is_empty());
    let region = parts.next().filter(|r| *r != "app")?;
    let at: String = parts.take(3).take_while(|p| p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit())).map(|p| format!("/{p}")).collect();
    Some(format!("https://maps.secondlife.com/secondlife/{region}{at}"))
}

/// Gives the link to its program, or to the one for links of the kind `like`.
pub fn open(owner: HWND, url: &str, like: Option<&str>) -> bool {
    let Some(url) = clean(url).map(HSTRING::from) else { return false };
    let class = like.map(HSTRING::from);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | if class.is_some() { SEE_MASK_CLASSNAME } else { 0 },
        hwnd: owner,
        lpVerb: w!("open"),
        lpFile: PCWSTR(url.as_ptr()),
        lpClass: class.as_ref().map_or(PCWSTR::null(), |c| PCWSTR(c.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_links_for_other_programs() {
        for u in ["secondlife://Region/1/2/3", "mailto:a@b.c", "steam://run/1", "MS-Word:ofe|u|x", "tel:123"] {
            assert!(external(u), "{u}");
        }
        for u in ["https://a.b", "about:blank", "blob:https://a.b/1", "javascript:1", "drakonyx:settings", "chrome-extension://a/b", "", "no scheme", "a b:c"] {
            assert!(!external(u), "{u}");
        }
    }

    #[test]
    fn refuses_what_is_dangerous() {
        for u in ["ms-msdt:/id x", "search-ms:query=x", "search:x", "ms-officecmd:{}", "ms-settings:x", "SHELL:startup", "Explorer.AssocProtocol.search-ms:query=x", "windows.tbauth:x", "microsoft-edge:https://a.b", "file:///c:/x.exe", "https://a.b"] {
            assert!(matches!(way(u), Way::Refused), "{u}");
        }
        assert!(matches!(way(&format!("mailto:{}", "a".repeat(3000))), Way::Refused));
        assert!(program("htafile").is_none() && program("Folder").is_none() && program("exefile").is_none());
        assert!(matches!(way("drakonyx-nobody-has-this:x"), Way::Nothing(s) if s == "drakonyx-nobody-has-this"));
    }

    #[test]
    fn stays_one_argument() {
        assert_eq!(clean("x://a\" -run \"b\\c|d%20é\n").unwrap(), "x://a%22%20-run%20%22b%5Cc%7Cd%20%C3%A9%0A");
    }

    #[test]
    fn finds_places_on_the_map() {
        for (u, at) in [("secondlife://Test%20Region/128/12/25", "Test%20Region/128/12/25"), ("secondlife:///app/teleport/Sea/1/2/3", "Sea/1/2/3"),
            ("secondlife://Sea", "Sea"), ("secondlife://Sea/1/../x", "Sea/1"), ("secondlife://Sea/1/2/3?a=b", "Sea/1/2/3")] {
            assert_eq!(on_the_map(u).unwrap(), format!("https://maps.secondlife.com/secondlife/{at}"));
        }
        for u in ["secondlife:///app/agent/1/about", "secondlife://"] {
            assert_eq!(on_the_map(u), None);
        }
    }
}
