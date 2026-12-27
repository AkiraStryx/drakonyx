//! A small window that asks for one line of text.

use std::path::{Path, PathBuf};
use windows::core::{s, w, Interface, Result, HRESULT, HSTRING, PCWSTR};
use windows::Win32::{Foundation::*, System::{Com::*, LibraryLoader::*}, UI::{Shell::{Common::COMDLG_FILTERSPEC, *}, Controls::*, Input::KeyboardAndMouse::SetFocus, WindowsAndMessaging::*}};

const FIELD: i32 = 100;

struct Ask {
    initial: HSTRING,
    answer: Option<String>,
    /// Tests close the window before it is ever shown.
    unseen: bool,
}

/// Shows `label` above a text box. `None` if it is cancelled. `secret` hides what is typed.
pub fn ask(owner: HWND, title: &str, label: &str, initial: &str, secret: bool) -> Option<String> {
    show(Some(owner), title, label, secret, Ask { initial: initial.into(), answer: None, unseen: false })
}

fn show(owner: Option<HWND>, title: &str, label: &str, secret: bool, mut ask: Ask) -> Option<String> {
    let lines = 9 * label.lines().count().max(1) as i16;
    let top = 12 + lines;
    let mut t: Vec<u16> = vec![];
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WINDOW_STYLE((DS_MODALFRAME | DS_CENTER | DS_SETFONT) as u32);
    header(&mut t, style, [0, 0, 240, top + 42], None);
    t.splice(4..4, [4]); // how many parts
    t.extend([0, 0]); // no menu, the usual window class
    text(&mut t, title);
    t.push(9);
    text(&mut t, "Segoe UI");
    let field = WS_BORDER | WS_TABSTOP | WINDOW_STYLE((ES_AUTOHSCROLL | if secret { ES_PASSWORD } else { 0 }) as u32);
    let button = |s: i32| WS_TABSTOP | WINDOW_STYLE(s as u32);
    part(&mut t, 0x82, WINDOW_STYLE(0x80), [8, 7, 224, lines + 2], u16::MAX, label); // 0x80: & is an ordinary character
    part(&mut t, 0x81, field, [8, top, 224, 14], FIELD as u16, "");
    part(&mut t, 0x80, button(BS_DEFPUSHBUTTON), [126, top + 22, 50, 14], IDOK.0 as u16, "OK");
    part(&mut t, 0x80, button(BS_PUSHBUTTON), [182, top + 22, 50, 14], IDCANCEL.0 as u16, "Cancel");
    // The template has to start on a multiple of four bytes.
    let aligned: Vec<u32> = t.chunks(2).map(|c| c[0] as u32 | (*c.get(1).unwrap_or(&0) as u32) << 16).collect();
    unsafe {
        DialogBoxIndirectParamW(None, aligned.as_ptr() as *const DLGTEMPLATE, owner, Some(proc), LPARAM(&mut ask as *mut _ as isize));
    }
    ask.answer
}

fn header(t: &mut Vec<u16>, style: WINDOW_STYLE, at: [i16; 4], id: Option<u16>) {
    t.extend([style.0 as u16, (style.0 >> 16) as u16, 0, 0]);
    t.extend(at.map(|v| v as u16));
    t.extend(id);
}
fn text(t: &mut Vec<u16>, s: &str) {
    t.extend(s.encode_utf16().chain([0]));
}
fn part(t: &mut Vec<u16>, class: u16, style: WINDOW_STYLE, at: [i16; 4], id: u16, label: &str) {
    if t.len() % 2 == 1 {
        t.push(0);
    }
    header(t, style | WS_CHILD | WS_VISIBLE, at, Some(id));
    t.extend([0xffff, class]);
    text(t, label);
    t.push(0);
}

unsafe extern "system" fn proc(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    const STATE: WINDOW_LONG_PTR_INDEX = WINDOW_LONG_PTR_INDEX(16); // DWLP_USER
    match msg {
        WM_INITDIALOG => {
            SetWindowLongPtrW(w, STATE, lp.0);
            let ask = &mut *(lp.0 as *mut Ask);
            if let Ok(f) = GetDlgItem(Some(w), FIELD) {
                let _ = SetWindowTextW(f, PCWSTR(ask.initial.as_ptr()));
                let _ = SetFocus(Some(f));
                SendMessageW(f, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            }
            if ask.unseen {
                SendMessageW(w, WM_COMMAND, Some(WPARAM(IDOK.0 as usize)), None);
            }
            0 // the focus is already set
        }
        WM_COMMAND if [IDOK.0, IDCANCEL.0].contains(&((wp.0 & 0xffff) as i32)) => {
            let ask = &mut *(GetWindowLongPtrW(w, STATE) as *mut Ask);
            if (wp.0 & 0xffff) as i32 == IDOK.0 {
                let mut buf = [0u16; 1024];
                let n = GetDlgItemTextW(w, FIELD, &mut buf) as usize;
                ask.answer = Some(String::from_utf16_lossy(&buf[..n]).trim().to_string());
            }
            let _ = EndDialog(w, 0);
            1
        }
        _ => 0,
    }
}

/// Asks where to save a file, starting in the first of `dirs` that is there. None if the user cancels. For a thread of its own.
pub fn save(owner: HWND, dirs: &[PathBuf], name: &str) -> Result<Option<PathBuf>> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        d.SetOptions(d.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT | FOS_NOCHANGEDIR | FOS_DONTADDTORECENT)?;
        d.SetTitle(w!("Save file as"))?;
        // Keeps the kind of file if the user types a name without it.
        if let Some(e) = Path::new(name).extension().and_then(|e| e.to_str()).filter(|e| e.bytes().all(|b| b.is_ascii_alphanumeric())) {
            let (what, which) = (HSTRING::from(format!("{} file", e.to_uppercase())), HSTRING::from(format!("*.{e}")));
            d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(what.as_ptr()), pszSpec: PCWSTR(which.as_ptr()) }, COMDLG_FILTERSPEC { pszName: w!("All files"), pszSpec: w!("*.*") }])?;
            d.SetDefaultExtension(&HSTRING::from(e))?;
        }
        d.SetFileName(&HSTRING::from(name))?;
        chosen(&d.cast()?, owner, dirs.iter().find(|d| d.is_dir()).map(|d| &**d))
    }
}

/// Asks for a folder, starting in `dir`.
pub fn folder(owner: HWND, title: &str, dir: Option<&Path>) -> Option<PathBuf> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        d.SetOptions(d.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR).ok()?;
        d.SetTitle(&HSTRING::from(title)).ok()?;
        chosen(&d.cast().ok()?, owner, dir).ok()?
    }
}

unsafe fn chosen(d: &IFileDialog, owner: HWND, dir: Option<&Path>) -> Result<Option<PathBuf>> {
    unsafe {
        if let Some(dir) = dir.and_then(|p| SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(p), None).ok()) {
            d.SetFolder(&dir)?;
        }
        match d.Show(Some(owner)) {
            Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => return Ok(None),
            shown => shown?,
        }
        let name = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(name.to_hstring().to_os_string());
        CoTaskMemFree(Some(name.0 as _));
        Ok(Some(path))
    }
}

/// Asks whether to go ahead. The safe answer is the default.
pub fn confirm(owner: HWND, title: &str, text: &str) -> bool {
    unsafe { MessageBoxW(Some(owner), &HSTRING::from(text), &HSTRING::from(title), MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2) == IDOK }
}

/// Asks something that needs a longer explanation. `yes` is what the button says that goes ahead; Cancel is the default.
pub fn agree(owner: HWND, title: &str, heading: &str, text: &str, yes: &str) -> bool {
    task(owner, title, heading, text, yes, None, false)
}

/// Asks which of two the user wants, where neither does harm. `no` is the default, and what closing the question means.
pub fn either(owner: HWND, title: &str, heading: &str, text: &str, yes: &str, no: &str) -> bool {
    task(owner, title, heading, text, yes, Some(no), false)
}

/// The same for a question that a website brought about. A page could have the user double-click where the button is about to
/// appear, so that only works after a moment.
pub fn unhurried(owner: HWND, title: &str, heading: &str, text: &str, yes: &str, no: &str) -> bool {
    task(owner, title, heading, text, yes, Some(no), true)
}

unsafe extern "system" fn later(hwnd: HWND, what: TASKDIALOG_NOTIFICATIONS, since: WPARAM, _: LPARAM, _: isize) -> HRESULT {
    let ready = what == TDN_TIMER && since.0 >= 700;
    if ready || what == TDN_CREATED {
        unsafe { SendMessageW(hwnd, TDM_ENABLE_BUTTON.0 as u32, Some(WPARAM(YES as usize)), Some(LPARAM(ready as isize))) };
    }
    S_OK
}

const YES: i32 = 100;

fn task(owner: HWND, title: &str, heading: &str, text: &str, yes: &str, no: Option<&str>, slowly: bool) -> bool {
    let other = no.map(HSTRING::from);
    type Show = unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut i32) -> HRESULT;
    let (title, heading, wide, yes) = (HSTRING::from(title), HSTRING::from(heading), HSTRING::from(text), HSTRING::from(yes));
    let mut buttons = vec![TASKDIALOG_BUTTON { nButtonID: YES, pszButtonText: PCWSTR(yes.as_ptr()) }];
    buttons.extend(other.iter().map(|o| TASKDIALOG_BUTTON { nButtonID: IDCANCEL.0, pszButtonText: PCWSTR(o.as_ptr()) }));
    let mut picked = 0;
    unsafe {
        // Looked up here because only the newer of Windows' two libraries has it, and tests get the older one.
        let show = GetModuleHandleW(w!("comctl32.dll")).ok().and_then(|lib| GetProcAddress(lib, s!("TaskDialogIndirect")));
        let shown = show.is_some_and(|show| {
            let config = TASKDIALOGCONFIG {
                cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
                hwndParent: owner,
                dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW | if slowly { TDF_CALLBACK_TIMER } else { Default::default() },
                pfCallback: if slowly { Some(later) } else { None },
                dwCommonButtons: if no.is_some() { Default::default() } else { TDCBF_CANCEL_BUTTON },
                pszWindowTitle: PCWSTR(title.as_ptr()),
                Anonymous1: TASKDIALOGCONFIG_0 { pszMainIcon: if no.is_some() { TD_INFORMATION_ICON } else { TD_WARNING_ICON } },
                pszMainInstruction: PCWSTR(heading.as_ptr()),
                pszContent: PCWSTR(wide.as_ptr()),
                cButtons: buttons.len() as u32,
                pButtons: buttons.as_ptr(),
                nDefaultButton: IDCANCEL.0,
                ..Default::default()
            };
            std::mem::transmute::<_, Show>(show)(&config, &mut picked, std::ptr::null_mut(), std::ptr::null_mut()).is_ok()
        });
        if shown { picked == YES } else { confirm(owner, &title.to_string(), &format!("{heading}\n\n{text}")) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_without_being_seen() {
        for (label, text) in [("Name:", "Work & play"), ("One\nTwo lines:", "")] {
            let ask = Ask { initial: text.into(), answer: None, unseen: true };
            assert_eq!(show(None, "Odd", label, label.len() > 6, ask).as_deref(), Some(text));
        }
    }
}
