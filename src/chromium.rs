//! Reads the history and site icons of browsers built on Chromium. These are SQLite databases, read with the SQLite library
//! that is part of Windows. It is loaded only for an import, and the other browser's files are never opened for writing.

use crate::history::Visit;
use std::{ffi::{c_char, c_int, c_void, CStr, CString}, fs, io, path::{Path, PathBuf}, ptr, thread::sleep, time::Duration};
use windows::core::{s, w, PCSTR};
use windows::Win32::{Foundation::{FreeLibrary, HMODULE}, System::LibraryLoader::*};

/// Seconds from 1601, where Chromium's clock starts, to 1970.
const EPOCH: i64 = 11_644_473_600;
const LONGEST: usize = 2048;
const BUSY: &str = "The other browser is using this data right now. Close it and try again.";

/// The newest pages, at most `limit`, last visited after `oldest` (seconds since 1970).
/// `scratch` is a folder for a short-lived copy, because the browser keeps the original locked while open.
pub fn history(file: &Path, scratch: &Path, oldest: u64, limit: usize) -> Result<Vec<Visit>, String> {
    let sql = format!("SELECT url, title, visit_count, last_visit_time FROM urls WHERE hidden = 0 AND last_visit_time > {} \
        AND (url LIKE 'http://%' OR url LIKE 'https://%') AND length(url) <= {LONGEST} ORDER BY last_visit_time DESC LIMIT {limit}",
        (oldest as i64 + EPOCH) * 1_000_000);
    let mut found = vec![];
    read(file, scratch, "history", &sql, |row| found.push(Visit {
        url: row.text(0),
        title: row.text(1),
        count: row.number(2).clamp(1, u32::MAX as i64) as u32,
        last: (row.number(3) / 1_000_000 - EPOCH).max(0) as u64,
    }))?;
    Ok(found)
}

/// Calls `each` with the address of a page, and the width and data of its icon.
pub fn icons(file: &Path, scratch: &Path, mut each: impl FnMut(&str, i64, &dyn Fn() -> Vec<u8>)) -> Result<(), String> {
    let sql = "SELECT m.page_url, b.width, b.image_data FROM icon_mapping m JOIN favicon_bitmaps b ON b.icon_id = m.icon_id \
        WHERE b.width >= 16 AND length(b.image_data) BETWEEN 1 AND 200000";
    read(file, scratch, "icons", sql, |row| each(&row.text(0), row.number(1), &|| row.blob(2)))
}

fn read(file: &Path, scratch: &Path, name: &str, sql: &str, each: impl FnMut(&Row)) -> Result<(), String> {
    let copy = Copy::make(file, scratch, name).map_err(|e| match e.raw_os_error() {
        Some(32 | 33) => BUSY.to_string(),
        _ => e.to_string(),
    })?;
    unsafe { query(&copy.0, sql, each) }
}

/// A private copy that is deleted again when dropped.
struct Copy(PathBuf);

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(suffix);
    p.into()
}

impl Copy {
    fn make(from: &Path, scratch: &Path, name: &str) -> io::Result<Copy> {
        fs::create_dir_all(scratch)?;
        let copy = Copy(scratch.join(format!("import-{name}.tmp")));
        let stamp = || fs::metadata(from).and_then(|m| Ok((m.len(), m.modified()?)));
        for _ in 0..5 {
            copy.delete();
            let before = stamp()?;
            fs::copy(from, &copy.0)?;
            // With these, SQLite can undo a change that the browser was halfway through.
            for suffix in ["-journal", "-wal"] {
                match fs::copy(with_suffix(from, suffix), with_suffix(&copy.0, suffix)) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            }
            if stamp()? == before {
                return Ok(copy);
            }
            sleep(Duration::from_millis(200)); // it changed during the copy
        }
        Err(io::Error::other(BUSY))
    }

    fn delete(&self) {
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let _ = fs::remove_file(with_suffix(&self.0, suffix));
        }
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        self.delete();
    }
}

struct Library(HMODULE);

impl Drop for Library {
    fn drop(&mut self) {
        unsafe { let _ = FreeLibrary(self.0); }
    }
}

const OK: c_int = 0;
const ROW: c_int = 100;
const DONE: c_int = 101;
const READ_WRITE: c_int = 2; // needed to tidy up an unfinished change, and it is only our copy

/// The current row of a query.
struct Row {
    row: *mut c_void,
    text: unsafe extern "system" fn(*mut c_void, c_int) -> *const c_char,
    number: unsafe extern "system" fn(*mut c_void, c_int) -> i64,
    blob: unsafe extern "system" fn(*mut c_void, c_int) -> *const u8,
    bytes: unsafe extern "system" fn(*mut c_void, c_int) -> c_int,
}

impl Row {
    fn text(&self, column: c_int) -> String {
        unsafe {
            let p = (self.text)(self.row, column);
            if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
        }
    }
    fn number(&self, column: c_int) -> i64 {
        unsafe { (self.number)(self.row, column) }
    }
    fn blob(&self, column: c_int) -> Vec<u8> {
        unsafe {
            let p = (self.blob)(self.row, column);
            let n = (self.bytes)(self.row, column);
            if p.is_null() || n <= 0 { vec![] } else { std::slice::from_raw_parts(p, n as usize).to_vec() }
        }
    }
}

unsafe fn query(file: &Path, sql: &str, mut each: impl FnMut(&Row)) -> Result<(), String> {
    let missing = |_| "Windows' SQLite library could not be loaded.".to_string();
    let lib = Library(LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(missing)?);
    let find = |name: PCSTR| GetProcAddress(lib.0, name).ok_or("Windows' SQLite library is not complete.");
    macro_rules! import {
        ($name:literal, fn($($arg:ty),*) -> $out:ty) => {
            std::mem::transmute::<_, unsafe extern "system" fn($($arg),*) -> $out>(find(s!($name))?)
        };
    }
    let open = import!("sqlite3_open_v2", fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int);
    let close = import!("sqlite3_close", fn(*mut c_void) -> c_int);
    let prepare = import!("sqlite3_prepare_v2", fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int);
    let step = import!("sqlite3_step", fn(*mut c_void) -> c_int);
    let finalize = import!("sqlite3_finalize", fn(*mut c_void) -> c_int);
    let text = import!("sqlite3_column_text", fn(*mut c_void, c_int) -> *const c_char);
    let number = import!("sqlite3_column_int64", fn(*mut c_void, c_int) -> i64);
    let blob = import!("sqlite3_column_blob", fn(*mut c_void, c_int) -> *const u8);
    let bytes = import!("sqlite3_column_bytes", fn(*mut c_void, c_int) -> c_int);

    let path = CString::new(file.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    let sql = CString::new(sql).map_err(|e| e.to_string())?;
    let (mut db, mut rows) = (ptr::null_mut(), ptr::null_mut());
    let mut code = open(path.as_ptr(), &mut db, READ_WRITE, ptr::null());
    if code == OK {
        code = prepare(db, sql.as_ptr(), -1, &mut rows, ptr::null_mut());
    }
    if code == OK {
        code = step(rows);
        while code == ROW {
            each(&Row { row: rows, text, number, blob, bytes });
            code = step(rows);
        }
    }
    finalize(rows);
    close(db);
    if code == DONE { Ok(()) } else { Err(format!("The data could not be read (SQLite error {code}).")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_files_are_reported_and_cleaned_up() {
        let dir = std::env::temp_dir().join(format!("ember-chromium-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("History");
        assert!(history(&file, &dir, 0, 10).is_err());
        fs::write(&file, "this is not a database, just some ordinary text ".repeat(50)).unwrap();
        assert!(history(&file, &dir, 0, 10).err().unwrap().contains("SQLite error"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1); // only the original
        fs::remove_dir_all(dir).unwrap();
    }
}
