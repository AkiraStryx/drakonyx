//! The parts of installing that need Drakonyx itself. Windows Installer copies, registers and removes
//! the files: `tools/make-installer.ps1` builds the package that calls the commands below.

use crate::{app, store};
use std::{fs, io, path::Path, thread::sleep, time::Duration};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::{
    Foundation::*,
    System::{Com::*, Registry::*, Threading::*},
    UI::{Controls::*, HiDpi::*, Shell::*, WindowsAndMessaging::*},
};

const PAGE_TYPES: [&str; 3] = [".htm", ".html", ".xhtml"];
/// Other files that the engine shows. Drakonyx opens them, but doesn't offer itself for them.
const SHOWN: [&str; 14] = [".pdf", ".svg", ".shtml", ".mht", ".mhtml", ".xml", ".txt", ".json", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif"];

/// Handles the commands the installer uses. Returns the exit code if this was one of them.
pub fn run() -> Option<i32> {
    let arg = std::env::args_os().nth(1)?;
    let command = arg.to_str().filter(|c| ["--close", "--removing", "--welcome", "--renamed"].contains(c))?;
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    match command {
        "--welcome" => {
            if !is_default() {
                let answers = [(11, "Start browsing"),
                    (12, "Choose Drakonyx as your default browser\nOpens Windows Settings, where you press \"Set default\"")];
                if let Ok(12) = dialog("Drakonyx is installed", "You can find it in the Start menu.", &answers) {
                    open_default_settings();
                }
            }
            return None; // carry on and open the browser
        }
        "--renamed" => {
            let _ = dialog("Ember is now Drakonyx", "It is the same browser, with a new name and logo. Your tabs, bookmarks, passwords and sign-ins are all here.\n\n\
                If you had pinned Ember to the taskbar, pin Drakonyx in its place.", &[(11, "Open Drakonyx")]);
            return None;
        }
        "--removing" => {
            let _ = close_running();
            let dir = store::data_dir();
            if dir.exists() {
                let answers = [(11, "Keep them\nThey will be here if you install Drakonyx again"), (12, "Delete them\nThis can't be undone")];
                let picked = dialog("Keep your bookmarks, history, passwords and sign-ins?", "Drakonyx is being removed from this computer.", &answers);
                if matches!(picked, Ok(12)) && close_running().is_err() { // it may have been opened again meanwhile
                    app::alert(&format!("Drakonyx is still open, so your data was kept.\n\nClose Drakonyx, then delete this folder yourself:\n{}", dir.display()));
                } else if let Ok(12) = picked {
                    if let Err(e) = delete_browsing_data(&dir) {
                        app::alert(&format!("Some of the data could not be deleted.\n\n{e}\n\nIt is in {}", dir.display()));
                    }
                }
            }
        }
        _ => if close_running().is_err() {
            return Some(1);
        },
    }
    Some(0)
}

/// Deletes what Drakonyx itself puts in its data folder, and nothing else that may be there.
/// Goes on if something can't be deleted, and then returns the first problem.
fn delete_browsing_data(dir: &Path) -> io::Result<()> {
    let own = |name: &str| {
        let database = |n: &str| ["", "-journal", "-wal", "-shm"].iter().any(|end| n.ends_with(&format!("-history.tmp{end}")) || n.ends_with(&format!("-icons.tmp{end}")));
        ["state", "history", "icons"].iter().any(|n| name == format!("{n}.json") || name == format!("{n}.tmp"))
            || ["signin", "signin-tabs", "logins"].iter().any(|n| name == format!("{n}.dat") || name == format!("{n}.tmp")) || name.starts_with("state.damaged") && name.ends_with(".json") || database(name)
    };
    let mut result = Ok(());
    // The web engine takes a moment to let go of its files after the window closes.
    for folder in ["profile", "filters", "update", "extensions"] {
        result = result.and(retry(|| match fs::remove_dir_all(dir.join(folder)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }));
    }
    for file in fs::read_dir(dir)?.flatten() {
        if file.file_name().to_str().is_some_and(own) {
            result = result.and(retry(|| remove(&file.path())));
        }
    }
    let _ = fs::remove_dir(dir);
    result
}

/// Whether web links open in Drakonyx.
pub fn is_default() -> bool {
    unsafe {
        let Ok(reg) = CoCreateInstance::<_, IApplicationAssociationRegistration>(&ApplicationAssociationRegistration, None, CLSCTX_INPROC_SERVER)
        else { return false };
        reg.QueryCurrentDefault(w!("https"), AT_URLPROTOCOL, AL_EFFECTIVE).is_ok_and(|p| {
            let ours = p.to_string().is_ok_and(|s| s == "DrakonyxHTML" || s == "EmberHTML");
            CoTaskMemFree(Some(p.0 as _));
            ours
        })
    }
}

/// Windows lets only the user change the default browser, so this opens the right page of Settings.
pub fn choose_default() {
    let installed = unsafe {
        let mut size = 0;
        RegGetValueW(HKEY_CURRENT_USER, w!("Software\\RegisteredApplications"), w!("Drakonyx"), RRF_RT_REG_SZ, None, None, Some(&mut size)).is_ok()
    };
    if installed {
        open_default_settings();
    } else {
        app::alert("Windows only offers installed browsers as the default.\n\nInstall Drakonyx with DrakonyxSetup.msi first, then choose this again.");
    }
}

fn open_default_settings() {
    unsafe { ShellExecuteW(None, w!("open"), w!("ms-settings:defaultapps?registeredAppUser=Drakonyx"), None, None, SW_SHOWNORMAL) };
}

/// The address for something passed on the command line: a web link, or a page saved on disk.
pub fn link(arg: &str) -> Option<String> {
    let lower = arg.to_ascii_lowercase();
    if ["https://", "http://", "file:///"].iter().any(|p| lower.starts_with(p)) {
        return Some(arg.into());
    }
    let path = Path::new(arg);
    if !path.extension().is_some_and(|e| PAGE_TYPES.iter().chain(&SHOWN).any(|t| e.eq_ignore_ascii_case(&t[1..]))) {
        return None;
    }
    file_url(&std::path::absolute(path).ok().filter(|p| p.is_file())?)
}

pub fn file_url(path: &Path) -> Option<String> {
    let mut url = vec![0u16; 2084];
    let mut n = url.len() as u32;
    unsafe { UrlCreateFromPathW(&HSTRING::from(path), windows::core::PWSTR(url.as_mut_ptr()), &mut n, 0).ok()? };
    Some(String::from_utf16_lossy(&url[..n as usize]))
}

fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Files can stay locked briefly after a program closes.
fn retry(mut f: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for _ in 0..40 {
        if f().is_ok() {
            return Ok(());
        }
        sleep(Duration::from_millis(250));
    }
    f()
}

fn window() -> Option<HWND> {
    unsafe { FindWindowW(&app::window_class(&store::data_dir()), PCWSTR::null()).ok() }
}

/// Asks an open Drakonyx to close, which saves its tabs, and waits until it has.
fn close_running() -> io::Result<()> {
    let Some(w) = window() else { return Ok(()) };
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(w, Some(&mut id));
        let process = OpenProcess(PROCESS_SYNCHRONIZE, false, id)?;
        let _ = PostMessageW(Some(w), WM_CLOSE, WPARAM(0), LPARAM(0));
        let gone = WaitForSingleObject(process, 15_000) == WAIT_OBJECT_0;
        let _ = CloseHandle(process);
        if gone { Ok(()) } else { Err(io::Error::other("Drakonyx is still open. Close it and try again.")) }
    }
}

/// Shows a question with large answer buttons, and returns the one pressed.
fn dialog(title: &str, text: &str, answers: &[(i32, &str)]) -> windows::core::Result<i32> {
    let (title, text) = (HSTRING::from(title), HSTRING::from(text));
    let labels: Vec<HSTRING> = answers.iter().map(|b| HSTRING::from(b.1)).collect();
    let buttons: Vec<TASKDIALOG_BUTTON> = answers.iter().zip(&labels)
        .map(|(b, l)| TASKDIALOG_BUTTON { nButtonID: b.0, pszButtonText: PCWSTR(l.as_ptr()) }).collect();
    let mut picked = 0;
    unsafe {
        let config = TASKDIALOGCONFIG {
            cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
            hInstance: windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?.into(),
            dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_USE_COMMAND_LINKS,
            pszWindowTitle: w!("Drakonyx"),
            Anonymous1: TASKDIALOGCONFIG_0 { pszMainIcon: PCWSTR(1 as _) }, // the program's icon
            pszMainInstruction: PCWSTR(title.as_ptr()),
            pszContent: PCWSTR(text.as_ptr()),
            cButtons: buttons.len() as u32,
            pButtons: buttons.as_ptr(),
            nDefaultButton: answers[0].0,
            ..Default::default()
        };
        TaskDialogIndirect(&config, Some(&mut picked), None, None)?;
    }
    Ok(picked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_from_the_command_line() {
        assert_eq!(link("https://a.test/?q=1 2").as_deref(), Some("https://a.test/?q=1 2"));
        assert_eq!(link("HTTP://A.test/").as_deref(), Some("HTTP://A.test/"));
        for no in ["--uninstall", "javascript:alert(1)", "C:/Windows/notepad.exe", "missing.html", ""] {
            assert_eq!(link(no), None, "{no}");
        }
        let file = std::env::temp_dir().join(format!("ember 100% #{}.HTML", std::process::id()));
        fs::write(&file, "x").unwrap();
        let url = link(&file.display().to_string()).unwrap();
        fs::remove_file(file).unwrap();
        assert!(url.starts_with("file:///") && url.contains("ember%20100%25%20%23") && !url.contains('\\'), "{url}");
    }

    #[test]
    fn deletes_only_its_own_data() {
        let dir = std::env::temp_dir().join(format!("ember-data-{}", std::process::id()));
        fs::create_dir_all(dir.join("profile/x")).unwrap();
        fs::create_dir_all(dir.join("extensions/x")).unwrap();
        for f in ["signin.dat", "signin-tabs.dat", "logins.dat", "logins.tmp", "state.json", "history.json", "state.damaged.json", "import-history.tmp-wal", "my thesis.txt"] {
            fs::write(dir.join(f), "x").unwrap();
        }
        delete_browsing_data(&dir).unwrap();
        let left: Vec<_> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["my thesis.txt"]);
        fs::remove_dir_all(dir).unwrap();
    }
}
