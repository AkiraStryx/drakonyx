//! Keeps the installed Drakonyx up to date. A small signed file on a web server names the newest version. Its
//! package is downloaded while Drakonyx runs, and installed when the user asks or before Drakonyx next opens.
//!
//! What the server sends is only believed if it is signed with the key of whoever makes Drakonyx, so neither
//! the server nor the connection has to be trusted. `tools/make-release.ps1` makes the signed file.

use crate::{setup, shields, store::{self, write_atomic}};
use base64::{prelude::BASE64_STANDARD, Engine};
use ring::{digest, signature::{UnparsedPublicKey, ED25519}};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString, fs::{self, File, OpenOptions}, io::{self, Read, Write}, os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf}, process::{Command, Stdio}, sync::{atomic::{AtomicU64, Ordering::SeqCst}, mpsc::Sender, Mutex}, thread::sleep, time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::core::w;
use windows::Win32::{
    Foundation::{CloseHandle, WAIT_OBJECT_0},
    System::{Registry::*, SystemInformation::GetSystemDirectoryW, Threading::*},
};

/// Where the signed file is, such as "https://github.com/OWNER/REPO/releases/latest/download/drakonyx.update".
/// Empty: updates aren't set up yet.
const ADDRESS: &str = "https://github.com/AkiraStryx/drakonyx/releases/latest/download/drakonyx.update";
/// The public keys that updates may be signed with, one to a line. Empty: updates aren't set up yet.
const KEYS: &str = include_str!("../assets/update.pub");
/// Signed along with the file, so that a signature made for anything else is no good here.
/// The browser's first name stays in here: the versions that still have it only accept this.
const PURPOSE: &[u8] = b"Ember update 1\n";

const MAX_INFO: u64 = 64 * 1024;
const MAX_PACKAGE: u64 = 200 * 1024 * 1024;
const EVERY: u64 = 6 * 3600;
/// How often Drakonyx tries to install a version by itself.
const MAX_TRIES: u32 = 2;
/// An installation that takes longer than this many seconds no longer keeps Drakonyx from opening.
const PATIENCE: u64 = 600;

const INFO: &str = "drakonyx.update";
const PACKAGE: &str = "DrakonyxSetup.msi";
const HELPER: &str = "DrakonyxUpdate.exe";
/// What they were called when the browser was called Ember. The update that brought the new name leaves them.
const OLD_FILES: [&str; 3] = ["ember.update", "EmberSetup.msi", "EmberUpdate.exe"];
const LOCK: &str = "installing";
const HELPER_ARG: &str = "--install-update";
/// Drakonyx is opened with this after an update that failed, so that it doesn't try again at once.
const SKIP_ARG: &str = "--no-update";

const NOT_INSTALLED: &str = "This copy of Drakonyx wasn't installed, so it can't update itself. Install it with DrakonyxSetup.msi.";
const OFFLINE: &str = "The update could not be downloaded. Check your internet connection and try again.";
const UNTRUSTED: &str = "The update was ignored, because it isn't signed by the maker of Drakonyx.";
const BAD_FILE: &str = "The downloaded update was incomplete or changed on the way, so it was deleted.";
const DISK: &str = "The update could not be saved. Check that there is enough space on the disk.";

#[derive(Clone, PartialEq, Debug)]
pub enum Status {
    NotSetUp,
    Idle,
    /// When Drakonyx last asked.
    UpToDate(SystemTime),
    Checking,
    /// Percent.
    Downloading(u8),
    /// Downloaded and checked. It is installed by `install`, or by `at_start` next time.
    Ready { version: String, notes: String },
    Failed(String),
}

/// What is signed: which version there is, and the exact package that holds it.
#[derive(Deserialize)]
struct Info {
    version: String,
    /// A file next to this one, or a full address on the same server.
    url: String,
    size: u64,
    sha256: String,
    #[serde(default)]
    notes: String,
}

type Version = (u8, u8, u16);

/// The limits are those of Windows Installer.
fn version(s: &str) -> Option<Version> {
    let mut parts = s.split('.').map(|p| p.bytes().all(|b| b.is_ascii_digit()).then_some(p));
    let v = (parts.next()??.parse().ok()?, parts.next()??.parse().ok()?, parts.next()??.parse().ok()?);
    parts.next().is_none().then_some(v)
}

/// Where updates come from, and whose signature they need.
struct Source {
    address: String,
    keys: Vec<Vec<u8>>,
    current: Version,
    /// Its downloads end when `stop` was called since.
    turn: u64,
}

impl Source {
    /// None if updates aren't set up.
    fn get() -> Option<Self> {
        let address = std::env::var("EMBER_UPDATE_URL").ok().filter(|a| is_local(a)).unwrap_or_else(|| ADDRESS.into());
        let keys = keys(KEYS);
        (!keys.is_empty() && (address.starts_with("https://") || is_local(&address))).then(|| Self { address, keys, current: version(env!("CARGO_PKG_VERSION")).unwrap_or_default(), turn: TURN.load(SeqCst) })
    }

    /// Reads the signed file: a line with the signature, then what it is for. Nothing in it is looked at before the signature fits.
    fn open(&self, data: &[u8]) -> Option<Info> {
        let end = data.iter().position(|b| *b == b'\n')?;
        let (signature, text) = (BASE64_STANDARD.decode(&data[..end]).ok()?, &data[end + 1..]);
        let signed = [PURPOSE, text].concat();
        if data.len() as u64 > MAX_INFO || !self.keys.iter().any(|k| UnparsedPublicKey::new(&ED25519, k).verify(&signed, &signature).is_ok()) {
            return None;
        }
        let mut info: Info = serde_json::from_slice(text).ok()?;
        info.notes = info.notes.chars().filter(|c| !c.is_control() || *c == '\n').take(4000).collect();
        (version(&info.version).is_some() && (1..=MAX_PACKAGE).contains(&info.size)).then_some(info)
    }

    /// The full address of the package. It can't lead to another server, nor away from HTTPS.
    fn package(&self, url: &str) -> Option<String> {
        let ok = |s: &str| !s.is_empty() && s.len() < 1000 && !s.contains("..") && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-~%+".contains(&b));
        let start = self.address.find("://")? + 3;
        let origin = &self.address[..start + self.address[start..].find('/')? + 1];
        match url.strip_prefix(origin) {
            Some(path) => ok(path).then(|| url.into()),
            None => (ok(url) && !url.contains('/')).then(|| format!("{}{url}", &self.address[..self.address.rfind('/').unwrap() + 1])),
        }
    }

    /// The version that was downloaded last, if it is newer than this one.
    fn pending(&self, dir: &Path) -> Option<Info> {
        let info = self.open(&read_small(&dir.join(INFO))?)?;
        let there = fs::metadata(dir.join(PACKAGE)).is_ok_and(|m| m.len() == info.size);
        (there && version(&info.version)? > self.current).then_some(info)
    }

    fn status(&self, dir: &Path) -> Status {
        let record = Record::load(dir);
        match self.pending(dir) {
            Some(i) => match record.failure(&i.version) {
                Some(text) => Status::Failed(text),
                None => Status::Ready { version: i.version, notes: i.notes },
            },
            None if record.checked > 0 => Status::UpToDate(UNIX_EPOCH + Duration::from_secs(record.checked)),
            None => Status::Idle,
        }
    }
}

/// For tests, updates may come from this computer. They need the same signature as any other.
fn is_local(address: &str) -> bool {
    address.strip_prefix("http://127.0.0.1:").and_then(|a| a.split_once('/')).is_some_and(|(port, _)| port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|p| p > 0))
}

fn keys(text: &str) -> Vec<Vec<u8>> {
    text.lines().filter_map(|l| BASE64_STANDARD.decode(l.trim()).ok()).filter(|k| k.len() == 32).collect()
}

fn read_small(file: &Path) -> Option<Vec<u8>> {
    let mut data = vec![];
    File::open(file).ok()?.take(MAX_INFO + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= MAX_INFO).then_some(data)
}

/// What Drakonyx remembers about updating.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Record {
    /// Seconds since 1970.
    checked: u64,
    /// The version last tried, how often, when, and what went wrong.
    version: String,
    tries: u32,
    started: u64,
    failed: Option<String>,
}

impl Record {
    fn load(dir: &Path) -> Self {
        read_small(&dir.join("record.json")).and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
    }
    fn save(&self, dir: &Path) -> io::Result<()> {
        write_atomic(&dir.join("record.json"), &serde_json::to_vec(self)?)
    }
    fn tries(&self, version: &str) -> u32 {
        if self.version == version { self.tries } else { 0 }
    }
    fn failure(&self, version: &str) -> Option<String> {
        let given_up = self.tries(version) >= MAX_TRIES;
        let text = self.failed.as_deref().filter(|_| self.version == version).or(given_up.then_some("It didn't finish."))?;
        Some(format!("Drakonyx {version} could not be installed. {text}{}", if given_up { " Drakonyx won't try again by itself." } else { "" }))
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn folder(data: &Path) -> PathBuf {
    data.join("update")
}

static TURN: AtomicU64 = AtomicU64::new(0);

/// Ends downloads: they may not use the VPN yet that was switched on since, or Drakonyx closes.
pub fn stop() {
    TURN.fetch_add(1, SeqCst);
}

/// To notice a call of `stop` during another kind of download.
pub fn turn() -> u64 {
    TURN.load(SeqCst)
}

/// Held by whatever changes the files of an update.
static BUSY: Mutex<()> = Mutex::new(());

/// What to show before anything was asked. `data` is Drakonyx's data folder, here and below.
pub fn status(data: &Path) -> Status {
    Source::get().map_or(Status::NotSetUp, |s| s.status(&folder(data)))
}

/// Asks for a newer version and downloads it. Unless the user asked (`manual`), it does so only every few hours,
/// and otherwise sends nothing. `proxy` is the port of the VPN's proxy, if there is one: nothing goes around it.
pub fn check_in_background(data: &Path, proxy: Option<u16>, manual: bool, tx: Sender<Status>, wake: impl Fn() + Send + 'static) {
    let dir = folder(data);
    let send = move |s| {
        let _ = tx.send(s);
        wake();
    };
    let turn = TURN.load(SeqCst); // when `proxy` was right
    std::thread::spawn(move || {
        let Some(source) = Source::get().map(|s| Source { turn, ..s }) else { return if manual { send(Status::NotSetUp) } };
        if !is_local(&source.address) && !can_install() {
            return if manual { send(Status::Failed(NOT_INSTALLED.into())) };
        }
        check(&dir, &source, proxy, manual, &send);
    });
}

fn check(dir: &Path, source: &Source, proxy: Option<u16>, manual: bool, send: &dyn Fn(Status)) {
    let _busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    // A time in the future means that the clock was wrong once.
    if !manual && now().checked_sub(Record::load(dir).checked).is_some_and(|t| t < EVERY) {
        return;
    }
    send(Status::Checking);
    let result = download(dir, source, proxy, manual, send);
    for part in fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "part")) {
        let _ = fs::remove_file(part.path());
    }
    send(match (result, source.status(dir)) {
        // One that arrived earlier is as good as before.
        (Err(text), status) => if let Status::Ready { .. } = status { status } else { Status::Failed(text) },
        (Ok(()), status) => status,
    });
}

fn download(dir: &Path, source: &Source, proxy: Option<u16>, manual: bool, send: &dyn Fn(Status)) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|_| DISK)?;
    let part = |name| dir.join(format!("{name}.{}.part", std::process::id()));
    let (info_part, part) = (part(INFO), part(PACKAGE));
    fetch(source.turn, &source.address, proxy, &info_part, MAX_INFO, &|_| ())?;
    let data = read_small(&info_part).ok_or(OFFLINE)?;
    let info = source.open(&data).ok_or(UNTRUSTED)?;
    let mut record = Record::load(dir);
    if manual {
        (record.tries, record.failed) = (0, None);
    }
    let there = source.pending(dir);
    let newest = there.as_ref().and_then(|i| version(&i.version)).unwrap_or(source.current);
    if version(&info.version) > Some(newest) || there.is_some_and(|i| open_package(dir, &i).is_err()) && version(&info.version) == Some(newest) {
        let url = source.package(&info.url).ok_or("The update was ignored, because it is on another server.")?;
        send(Status::Downloading(0));
        let percent = std::cell::Cell::new(0);
        fetch(source.turn, &url, proxy, &part, info.size, &|n| {
            let p = (n * 100 / info.size).min(100) as u8;
            if percent.replace(p) != p {
                send(Status::Downloading(p));
            }
        })?;
        drop(open_checked(&part, &info).map_err(|_| BAD_FILE)?);
        // In this order, a crash in between leaves no update rather than half of one.
        let _ = fs::remove_file(dir.join(INFO));
        fs::rename(&part, dir.join(PACKAGE)).and_then(|_| write_atomic(&dir.join(INFO), &data)).map_err(|_| DISK)?;
    }
    record.checked = now();
    record.save(dir).map_err(|_| DISK.into())
}

/// Like the block lists, this uses the curl that is part of Windows. `more`: options for it.
pub fn curl(url: &str, proxy: Option<u16>, to: &Path, limit: u64, more: &[&str]) -> Command {
    let mut c = Command::new(shields::curl());
    c.args(["-q", "--fail", "--silent", "--globoff", "--max-time", "1800", "--connect-timeout", "20", "--speed-limit", "500", "--speed-time", "60"]);
    if is_local(url) {
        c.args(["--proto", "=http"]);
    } else {
        c.args(["--location", "--max-redirs", "5", "--proto", "=https", "--proto-redir", "=https"]);
    }
    c.args(["--max-filesize", &limit.to_string()]);
    if let Some(p) = proxy {
        c.args(["--proxy", &format!("socks5h://127.0.0.1:{p}"), "--noproxy", ""]);
    }
    c.args(more).arg("-o").arg(to).arg("--").arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW.0);
    c
}

fn fetch(turn: u64, url: &str, proxy: Option<u16>, to: &Path, limit: u64, progress: &dyn Fn(u64)) -> Result<(), String> {
    let _ = fs::remove_file(to);
    let stopped = || TURN.load(SeqCst) != turn;
    if stopped() {
        return Err(OFFLINE.into());
    }
    let mut child = curl(url, proxy, to, limit, &[]).spawn().map_err(|_| "Windows could not start curl, which downloads updates.")?;
    loop {
        let size = fs::metadata(to).map_or(0, |m| m.len());
        // The server may not say beforehand how much it sends.
        if size > limit || stopped() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(if size > limit { BAD_FILE } else { OFFLINE }.into());
        }
        progress(size);
        match child.try_wait() {
            Ok(None) => sleep(Duration::from_millis(50)),
            Ok(Some(status)) if status.success() => return if fs::metadata(to).is_ok_and(|m| m.len() <= limit) { Ok(()) } else { Err(BAD_FILE.into()) },
            Ok(Some(status)) => return Err(match status.code() {
                Some(22) => "The update isn't on the server right now. Try again later.",
                Some(63) => BAD_FILE,
                Some(23) => DISK,
                _ => OFFLINE,
            }.into()),
            Err(_) => return Err(OFFLINE.into()),
        }
    }
}

/// Opens a package and checks that it is the signed one. Nobody can change, replace or delete it until the
/// result is dropped.
fn open_checked(file: &Path, info: &Info) -> io::Result<File> {
    const FILE_SHARE_READ: u32 = 1;
    let mut tries = 0;
    let mut file = loop {
        match OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(file) {
            // A virus scanner may have it open for a moment.
            Err(e) if e.raw_os_error() == Some(32) && tries < 50 => tries += 1,
            other => break other?,
        }
        sleep(Duration::from_millis(100));
    };
    let mut sum = digest::Context::new(&digest::SHA256);
    let (mut size, mut buffer) = (0, vec![0; 1 << 16]);
    while size <= info.size {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        sum.update(&buffer[..n]);
    }
    let sum: String = sum.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect();
    if size == info.size && sum.eq_ignore_ascii_case(&info.sha256) { Ok(file) } else { Err(io::Error::other(BAD_FILE)) }
}

fn open_package(dir: &Path, info: &Info) -> io::Result<File> {
    open_checked(&dir.join(PACKAGE), info)
}

/// Installs the downloaded version. After `Ok`, Drakonyx has to close (as if the user closed it): a helper waits a
/// minute for that, installs, and opens Drakonyx again, which then gets `links` from `at_start`.
pub fn install(data: &Path, links: &[String]) -> Result<(), String> {
    let source = Source::get().ok_or("Updates aren't set up yet.")?;
    if !can_install() {
        return Err(NOT_INSTALLED.into());
    }
    let _busy = BUSY.try_lock().map_err(|_| "Drakonyx is just looking for a newer version. Try again in a moment.")?;
    launch(&folder(data), &source, links, &spawn_helper)
}

/// To be called with the links from the command line, once it is clear that no other Drakonyx is open and before
/// there is a window. Returns the links to open. None: an update is being installed, and Drakonyx has to end now,
/// having changed nothing. It is opened again afterwards, with the links.
pub fn at_start(data: &Path, automatic: bool, links: Vec<String>) -> Option<Vec<String>> {
    let dir = folder(data);
    if !dir.exists() {
        return Some(links);
    }
    let skip = std::env::args_os().any(|a| a == SKIP_ARG);
    let Some(source) = Source::get().filter(|_| can_install()) else { return Some(take_links(&dir, links)) };
    let result = start(&dir, &source, automatic, skip, links, &spawn_helper);
    if result.is_some() {
        std::thread::spawn(move || tidy(&dir, &source));
    }
    result
}

fn start(dir: &Path, source: &Source, automatic: bool, skip: bool, links: Vec<String>, spawn: Spawn) -> Option<Vec<String>> {
    if let Some(info) = source.pending(dir).filter(|_| !skip) {
        // Opened, perhaps by a link in another program, while the helper is at work.
        let queue = || is_installing(dir) && add_links(dir, &links).is_ok();
        if queue() {
            return None;
        }
        let tries = Record::load(dir).tries(&info.version);
        if automatic && tries < MAX_TRIES && !lock_held(dir) && (launch(dir, source, &links, spawn).is_ok() || queue()) {
            return None;
        }
        // `launch` may have stored them before it failed.
        let mut all = take_links(dir, vec![]);
        all.extend(links.into_iter().filter(|l| !all.contains(l)).collect::<Vec<_>>());
        return Some(all);
    }
    Some(take_links(dir, links))
}

type Spawn<'a> = &'a dyn Fn(&Path) -> io::Result<()>;

/// Counts the attempt before anything else, so that no failure whatsoever can repeat forever.
fn launch(dir: &Path, source: &Source, links: &[String], spawn: Spawn) -> Result<(), String> {
    let info = source.pending(dir).ok_or("There is no update to install.")?;
    let mut record = Record::load(dir);
    record.tries = record.tries(&info.version) + 1;
    (record.version, record.started, record.failed) = (info.version, now(), None);
    record.save(dir).and_then(|_| add_links(dir, links)).map_err(|_| DISK)?;
    spawn(dir).map_err(|e| {
        let text = "Windows could not start the update.";
        record.failed = Some(text.into());
        let _ = record.save(dir);
        format!("{text} {e}")
    })
}

/// The installer replaces drakonyx.exe, which therefore can't be running: a copy of it does the work.
fn spawn_helper(dir: &Path) -> io::Result<()> {
    let helper = dir.join(HELPER);
    fs::copy(std::env::current_exe()?, &helper)?;
    let mut child = helper_command(&helper, std::process::id()).spawn()?;
    // From then on, a Drakonyx that is started meanwhile knows about it.
    let start = Instant::now();
    while !lock_held(dir) {
        if child.try_wait()?.is_some() || start.elapsed().as_secs() >= 10 {
            let _ = child.kill();
            return Err(io::Error::other("The helper didn't start."));
        }
        sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn helper_command(helper: &Path, parent: u32) -> Command {
    let mut c = Command::new(helper);
    c.arg(HELPER_ARG).arg(parent.to_string()).current_dir(system());
    c
}

/// Shows only a progress bar. At this level the package also opens Drakonyx when it is done.
fn installer_command(package: &Path) -> Command {
    let mut c = Command::new(system().join("msiexec.exe"));
    c.arg("/i").arg(package).args(["/passive", "/norestart"]).current_dir(system());
    c
}

fn system() -> PathBuf {
    let mut path = [0; 260];
    let n = unsafe { GetSystemDirectoryW(Some(&mut path)) } as usize;
    if n == 0 || n > path.len() { "C:\\Windows\\System32".into() } else { OsString::from_wide(&path[..n]).into() }
}

/// The helper: installs the update if this was started for that, and returns the exit code.
pub fn run() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != HELPER_ARG {
        return None;
    }
    let dir = folder(&store::data_dir());
    let own = std::env::current_exe().is_ok_and(|e| same(&e, &dir.join(HELPER)));
    let parent = args.next().and_then(|a| a.to_str()?.parse().ok());
    let (Some(source), Some(parent), Some(ember), true) = (Source::get(), parent, installed(), own) else { return Some(1) };
    let done = help(&dir, &source, &|| wait_for(parent), &|mut c| c.status()?.code().ok_or(io::Error::other("no exit code")));
    if done == Done::Failed {
        let _ = Command::new(ember).arg(SKIP_ARG).current_dir(system()).spawn();
    }
    Some((done != Done::Installed) as i32)
}

#[derive(PartialEq, Debug)]
enum Done {
    /// The package opened Drakonyx.
    Installed,
    /// Drakonyx was closed, and has to be opened again.
    Failed,
    /// Drakonyx is still open, or another helper is at work.
    Nothing,
}

fn help(dir: &Path, source: &Source, closed: &dyn Fn() -> bool, run: &dyn Fn(Command) -> io::Result<i32>) -> Done {
    // Whoever only looks whether it is held, holds it for a moment too.
    let mut held = lock(dir);
    for _ in 0..20 {
        if held.is_ok() {
            break;
        }
        sleep(Duration::from_millis(50));
        held = lock(dir);
    }
    let Ok(_lock) = held else { return Done::Nothing };
    let mut record = Record::load(dir);
    if !closed() {
        record.tries = record.tries.saturating_sub(1);
        record.started = 0;
        let _ = record.save(dir);
        return Done::Nothing;
    }
    let mut code = None;
    let text = match source.pending(dir) {
        None => BAD_FILE.into(),
        Some(info) => match open_package(dir, &info) {
            Err(_) => {
                let _ = fs::remove_file(dir.join(INFO)); // to be downloaded again, and soon
                record.checked = 0;
                BAD_FILE.into()
            }
            // Stays open, and so unchanged, until Windows Installer has ended.
            Ok(_package) => match run(installer_command(&dir.join(PACKAGE))) {
                // The others: Windows wants to restart to finish. The package has opened Drakonyx by then.
                Ok(0 | 3010 | 1641) => return Done::Installed,
                Ok(n) => {
                    code = Some(n);
                    explain(n)
                }
                Err(e) => e.to_string(),
            },
        },
    };
    if code == Some(1618) {
        record.tries = record.tries.saturating_sub(1); // not the update's fault
    }
    record.failed = Some(text);
    let _ = record.save(dir);
    Done::Failed
}

fn explain(code: i32) -> String {
    match code {
        1602 => "It was cancelled.".into(),
        1618 => "Windows was installing something else.".into(),
        1625 | 1643 => "The rules of this computer don't allow it.".into(),
        n => format!("Windows Installer reported error {n}."),
    }
}

fn lock(dir: &Path) -> io::Result<File> {
    let mut file = OpenOptions::new().write(true).create(true).truncate(true).share_mode(0).open(dir.join(LOCK))?;
    file.write_all(b"1")?;
    Ok(file)
}

fn lock_held(dir: &Path) -> bool {
    OpenOptions::new().write(true).share_mode(0).open(dir.join(LOCK)).is_err_and(|e| e.raw_os_error() == Some(32))
}

/// If Windows Installer never ends, Drakonyx still has to open some time.
fn is_installing(dir: &Path) -> bool {
    lock_held(dir) && now().abs_diff(Record::load(dir).started) < PATIENCE
}

fn wait_for(process: u32) -> bool {
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) else { return true };
        let gone = WaitForSingleObject(p, 60_000) == WAIT_OBJECT_0;
        let _ = CloseHandle(p);
        gone
    }
}

fn add_links(dir: &Path, links: &[String]) -> io::Result<()> {
    if links.is_empty() {
        return Ok(());
    }
    let file = dir.join("links.json");
    let mut all: Vec<String> = fs::read(&file).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
    all.extend(links.iter().filter(|l| !all.contains(l)).cloned().collect::<Vec<_>>());
    write_atomic(&file, &serde_json::to_vec(&all)?)
}

/// The links that were left for this Drakonyx, and then the given ones.
fn take_links(dir: &Path, links: Vec<String>) -> Vec<String> {
    let file = dir.join("links.json");
    let left: Vec<String> = fs::read(&file).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
    let _ = fs::remove_file(file);
    left.iter().filter_map(|l| setup::link(l)).chain(links).collect()
}

/// Deletes what an update left behind, once it is installed.
fn tidy(dir: &Path, source: &Source) {
    let _busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    let files: &[&str] = if source.pending(dir).is_some() { &[HELPER] } else { &[INFO, PACKAGE, HELPER, LOCK] };
    if files.len() > 1 {
        let _ = Record { checked: Record::load(dir).checked, ..Default::default() }.save(dir);
    }
    // The helper ends a moment after the new Drakonyx has started.
    for _ in 0..40 {
        let left = files.iter().chain(&OLD_FILES).filter(|f| fs::remove_file(dir.join(f)).is_err_and(|e| e.kind() != io::ErrorKind::NotFound)).count();
        if left == 0 {
            break;
        }
        sleep(Duration::from_millis(250));
    }
}

/// The drakonyx.exe that the package installed.
fn installed() -> Option<PathBuf> {
    let mut path = [0u16; 1024];
    let mut size = size_of_val(&path) as u32;
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\drakonyx.exe"), None, RRF_RT_REG_SZ, None,
            Some(path.as_mut_ptr() as _), Some(&mut size)).ok().ok()?
    };
    let n = path.iter().position(|c| *c == 0)?;
    Some(OsString::from_wide(&path[..n]).into())
}

fn same(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Whether this is the installed Drakonyx with the user's own data: the package closes, replaces and opens only that one.
fn can_install() -> bool {
    std::env::var_os("EMBER_DATA_DIR").is_none() && matches!((std::env::current_exe(), installed()), (Ok(e), Some(i)) if same(&e, &i))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{rand::SystemRandom, signature::{Ed25519KeyPair, KeyPair}};
    use std::{cell::{Cell, RefCell}, io::{BufRead, BufReader}, net::TcpListener, sync::Arc};

    /// Each test makes its own key pair. The keys that Drakonyx is built with play no part: `Source` is told which to accept.
    struct Maker(Ed25519KeyPair);

    impl Maker {
        fn new() -> Self {
            Self(Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap().as_ref()).unwrap())
        }
        fn source(&self, address: &str) -> Source {
            Source { address: address.into(), keys: vec![self.0.public_key().as_ref().into()], current: (1, 2, 3), turn: TURN.load(SeqCst) }
        }
        fn sign(&self, text: &str) -> Vec<u8> {
            let signature = self.0.sign(&[PURPOSE, text.as_bytes()].concat());
            [BASE64_STANDARD.encode(signature).as_bytes(), b"\n", text.as_bytes()].concat()
        }
        fn info(&self, version: &str, url: &str, package: &[u8]) -> Vec<u8> {
            let sum: String = digest::digest(&digest::SHA256, package).as_ref().iter().map(|b| format!("{b:02x}")).collect();
            self.sign(&serde_json::json!({ "version": version, "url": url, "size": package.len(), "sha256": sum, "notes": "Better\u{7}\ntabs", "date": "2026-01-01" }).to_string())
        }
        /// As if this version had been downloaded.
        fn place(&self, dir: &Path, version: &str) {
            fs::write(dir.join(INFO), self.info(version, "a.msi", b"package")).unwrap();
            fs::write(dir.join(PACKAGE), b"package").unwrap();
        }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ember-update-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// (path, first lines of the answer, content)
    type Page = (&'static str, String, Vec<u8>);

    fn page(path: &'static str, content: &[u8]) -> Page {
        (path, format!("200 OK\r\nContent-Length: {}", content.len()), content.into())
    }

    /// A web server on this computer. Returns the address of its signed file, and what it was asked for.
    fn serve(pages: impl FnOnce(&str) -> Vec<Page>) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port());
        let (pages, asked) = (pages(&base), Arc::new(Mutex::new(vec![])));
        let log = asked.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|l| !l.is_empty());
                let path = lines.next().and_then(|l| l.split(' ').nth(1).map(String::from)).unwrap_or_default();
                lines.for_each(drop);
                log.lock().unwrap().push(path.clone());
                let (_, head, content) = pages.iter().find(|p| p.0 == path).cloned().unwrap_or(("", "404 Not Found\r\nContent-Length: 0".into(), vec![]));
                let _ = stream.write_all(format!("HTTP/1.1 {head}\r\nConnection: close\r\n\r\n").as_bytes()).and_then(|_| stream.write_all(&content));
            }
        });
        (format!("{base}drakonyx.update"), asked)
    }

    fn checked(dir: &Path, source: &Source, manual: bool) -> Vec<Status> {
        let all = RefCell::new(vec![]);
        check(dir, source, None, manual, &|s| all.borrow_mut().push(s));
        all.into_inner()
    }

    fn failed(text: &str) -> Status {
        Status::Failed(text.into())
    }

    #[test]
    fn versions() {
        assert_eq!(version("1.10.300"), Some((1, 10, 300)));
        assert!(version("1.10.0") > version("1.9.9") && version("2.0.0") > version("1.255.65535"));
        for bad in ["", "1", "1.2", "1.2.3.4", "1.2.x", "+1.2.3", "1.-2.3", "256.0.0", "1. 2.3", "1..3"] {
            assert_eq!(version(bad), None, "{bad}");
        }
        assert!(version(env!("CARGO_PKG_VERSION")).is_some());
    }

    #[test]
    fn built_in_keys_are_whole() {
        assert_eq!(keys(KEYS).len(), KEYS.lines().filter(|l| !l.trim().is_empty()).count());
        assert!(ADDRESS.is_empty() || ADDRESS.starts_with("https://"));
    }

    #[test]
    fn only_the_makers_signature_counts() {
        let maker = Maker::new();
        let source = maker.source("https://a.test/x/drakonyx.update");
        let good = maker.info("2.0.0", "a.msi", b"package");
        assert_eq!(source.open(&good).unwrap().notes, "Better\ntabs");
        assert!(Maker::new().source("").open(&good).is_none());
        assert!(Source { keys: vec![], ..maker.source("") }.open(&good).is_none());
        for at in [0, 40, good.len() / 2, good.len() - 1] {
            let mut changed = good.clone();
            changed[at] ^= 1;
            assert!(source.open(&changed).is_none(), "{at}");
        }
        assert!(source.open(&[&good[..], b" "].concat()).is_none() && source.open(&good[..good.len() - 1]).is_none() && source.open(b"").is_none());
        // Signed with the same key, but as something else.
        let text = br#"{"version":"2.0.0","url":"a","size":1,"sha256":""}"#;
        assert!(source.open(&[BASE64_STANDARD.encode(maker.0.sign(text)).as_bytes(), b"\n", text].concat()).is_none());
        for bad in ["", "[]", "{", "{\"version\":\"2.0.0\"}", r#"{"version":"2","url":"a","size":1,"sha256":""}"#, r#"{"version":"2.0.0","url":"a","size":0,"sha256":""}"#,
            r#"{"version":"2.0.0","url":"a","size":999999999,"sha256":""}"#, r#"{"version":"2.0.0","url":"a","size":-1,"sha256":""}"#] {
            assert!(source.open(&maker.sign(bad)).is_none(), "{bad}");
        }
        assert!(source.open(&maker.sign(&" ".repeat(MAX_INFO as usize))).is_none());
    }

    #[test]
    fn addresses() {
        let source = Maker::new().source("https://a.test/me/releases/latest/download/drakonyx.update");
        assert_eq!(source.package("Drakonyx-2.0.0.msi").as_deref(), Some("https://a.test/me/releases/latest/download/Drakonyx-2.0.0.msi"));
        assert_eq!(source.package("https://a.test/me/v2/a.msi").as_deref(), Some("https://a.test/me/v2/a.msi"));
        for bad in ["http://a.test/a.msi", "https://b.test/a.msi", "https://a.test.b.test/a.msi", "https://a.test@b.test/a.msi", "https://a.test:8/a.msi", "//b.test/a.msi",
            "../a.msi", "", "https://a.test/", "https://a.test/a b", "https://a.test/a\"b", "file:///C:/a.msi", "-o"] {
            assert!(source.package(bad).is_none() || bad == "-o", "{bad}"); // the last one becomes a part of the address
        }
        assert!(is_local("http://127.0.0.1:8080/a"));
        for bad in ["http://127.0.0.1/a", "http://127.0.0.1:0/a", "http://127.0.0.1:80@b.test/a", "http://127.0.0.1:99999/a", "http://localhost:80/a", "https://127.0.0.1:80/a", "http://b.test:80/a", "http://127.0.0.1:80"] {
            assert!(!is_local(bad), "{bad}");
        }
    }

    #[test]
    fn curl_keeps_to_https_and_the_proxy() {
        let args = |url, proxy| curl(url, proxy, Path::new("x"), 5, &[]).get_args().map(|a| a.to_str().unwrap().to_string()).collect::<Vec<_>>().join(" ");
        let real = args("https://a.test/x", Some(7));
        assert!(real.contains("--proto =https --proto-redir =https") && real.contains("--proxy socks5h://127.0.0.1:7 --noproxy ") && real.contains("--max-filesize 5"), "{real}");
        assert!(!args("https://a.test/x", None).contains("proxy"));
        let local = args("http://127.0.0.1:80/x", None);
        assert!(local.contains("--proto =http ") && !local.contains("--location"));
    }

    #[test]
    fn round_trip() {
        let (dir, maker) = (temp("trip"), Maker::new());
        let package = vec![7u8; 300_000];
        let (address, asked) = serve(|base| vec![page("/drakonyx.update", &maker.info("1.3.0", &format!("{base}files/E.msi"), &package)), page("/files/E.msi", &package)]);
        let source = maker.source(&address);
        assert_eq!(source.status(&dir), Status::Idle);
        let ready = Status::Ready { version: "1.3.0".into(), notes: "Better\ntabs".into() };
        let all = checked(&dir, &source, false);
        assert!(all.starts_with(&[Status::Checking, Status::Downloading(0)]) && all.last() == Some(&ready), "{all:?}");
        assert_eq!(*asked.lock().unwrap(), ["/drakonyx.update", "/files/E.msi"]);
        // Not again so soon, and what is there isn't fetched twice.
        assert_eq!(checked(&dir, &source, false), []);
        assert_eq!(checked(&dir, &source, true), [Status::Checking, ready.clone()]);
        assert_eq!(asked.lock().unwrap().len(), 3);
        assert_eq!(source.status(&dir), ready);

        // The next start.
        let spawned = Cell::new(0);
        let spawn = |_: &Path| { spawned.set(spawned.get() + 1); Ok(()) };
        assert_eq!(start(&dir, &source, false, false, vec!["https://a.test/".into()], &spawn), Some(vec!["https://a.test/".into()]));
        assert_eq!(start(&dir, &source, true, false, vec!["https://a.test/".into()], &spawn), None);
        assert_eq!(spawned.get(), 1);
        let ran = Cell::new(false);
        let done = help(&dir, &source, &|| true, &|c| {
            ran.set(true);
            assert!(c.get_program().to_str().unwrap().to_ascii_lowercase().ends_with("\\system32\\msiexec.exe"));
            assert!(c.get_args().eq([Path::new("/i"), &dir.join(PACKAGE), Path::new("/passive"), Path::new("/norestart")]));
            // Nobody can put another file there now.
            assert!(fs::write(dir.join(PACKAGE), "x").is_err() && fs::remove_file(dir.join(PACKAGE)).is_err() && fs::rename(dir.join(PACKAGE), dir.join("x")).is_err());
            assert_eq!(fs::read(dir.join(PACKAGE)).unwrap(), package);
            // A link that is clicked meanwhile waits for the new Drakonyx.
            assert_eq!(start(&dir, &source, true, false, vec!["https://b.test/".into()], &|_| panic!()), None);
            Ok(0)
        });
        assert!(ran.get() && done == Done::Installed);
        let new = Source { current: (1, 3, 0), ..source };
        assert_eq!(start(&dir, &new, true, false, vec!["https://c.test/".into()], &|_| panic!()).unwrap(), ["https://a.test/", "https://b.test/", "https://c.test/"]);
        tidy(&dir, &new);
        let left: Vec<_> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["record.json"]);
        assert!(matches!(new.status(&dir), Status::UpToDate(_)));
        assert!(matches!(checked(&dir, &new, true)[..], [Status::Checking, Status::UpToDate(_)]));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn older_versions_are_not_taken() {
        let (dir, maker) = (temp("older"), Maker::new());
        for v in ["1.2.3", "1.2.2", "0.9.9"] {
            let (address, asked) = serve(|_| vec![page("/drakonyx.update", &maker.info(v, "E.msi", b"package")), page("/E.msi", b"package")]);
            assert!(matches!(checked(&dir, &maker.source(&address), true)[..], [Status::Checking, Status::UpToDate(_)]), "{v}");
            assert_eq!(asked.lock().unwrap().len(), 1);
        }
        // Newer than this Drakonyx, but older than what is already here.
        maker.place(&dir, "2.0.0");
        let (address, _) = serve(|_| vec![page("/drakonyx.update", &maker.info("1.5.0", "E.msi", b"other")), page("/E.msi", b"other")]);
        assert!(matches!(checked(&dir, &maker.source(&address), true).last(), Some(Status::Ready { version, .. }) if version == "2.0.0"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bad_downloads_leave_nothing() {
        let (dir, maker) = (temp("bad"), Maker::new());
        let info = maker.info("2.0.0", "E.msi", b"package");
        let sized = |n: usize| format!("200 OK\r\nContent-Length: {n}");
        let cases: Vec<(&str, Vec<Page>, &str)> = vec![
            ("not there", vec![], "The update isn't on the server right now. Try again later."),
            ("other signature", vec![page("/drakonyx.update", &Maker::new().info("2.0.0", "E.msi", b"package"))], UNTRUSTED),
            ("Wi-Fi sign-in page", vec![page("/drakonyx.update", b"<html>\n</html>")], UNTRUSTED),
            ("endless file", vec![("/drakonyx.update", "200 OK".into(), vec![b'a'; 3_000_000])], BAD_FILE),
            ("no package", vec![page("/drakonyx.update", &info)], "The update isn't on the server right now. Try again later."),
            ("changed", vec![page("/drakonyx.update", &info), page("/E.msi", b"pbckage")], BAD_FILE),
            ("shorter", vec![page("/drakonyx.update", &info), page("/E.msi", b"pack")], BAD_FILE),
            ("longer", vec![page("/drakonyx.update", &info), page("/E.msi", b"package and more")], BAD_FILE),
            ("longer, unannounced", vec![page("/drakonyx.update", &info), ("/E.msi", "200 OK".into(), vec![1; 3_000_000])], BAD_FILE),
            ("interrupted", vec![page("/drakonyx.update", &info), ("/E.msi", sized(7), b"pack".into())], OFFLINE),
            ("elsewhere", vec![page("/drakonyx.update", &maker.info("2.0.0", "https://b.test/E.msi", b"package"))], "The update was ignored, because it is on another server."),
            ("redirected", vec![page("/drakonyx.update", &info), ("/E.msi", "302 Found\r\nLocation: /F.msi\r\nContent-Length: 0".into(), vec![]), page("/F.msi", b"package")], BAD_FILE),
        ];
        for (name, pages, text) in cases {
            let (address, asked) = serve(|_| pages);
            assert_eq!(checked(&dir, &maker.source(&address), true).last(), Some(&failed(text)), "{name}");
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "{name}");
            assert!(!asked.lock().unwrap().contains(&"/F.msi".into()));
        }
        // One that arrived before is kept, and stays ready.
        maker.place(&dir, "1.9.0");
        let (address, _) = serve(|_| vec![page("/drakonyx.update", &info), page("/E.msi", b"pbckage")]);
        assert!(matches!(checked(&dir, &maker.source(&address), true).last(), Some(Status::Ready { version, .. }) if version == "1.9.0"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_goes_around_the_proxy() {
        let (dir, maker) = (temp("proxy"), Maker::new());
        let (address, asked) = serve(|_| vec![page("/drakonyx.update", &maker.info("2.0.0", "E.msi", b"package"))]);
        let last = RefCell::new(None);
        // Nothing listens there.
        check(&dir, &maker.source(&address), Some(1), true, &|s| *last.borrow_mut() = Some(s));
        assert_eq!(last.into_inner(), Some(failed(OFFLINE)));
        assert!(asked.lock().unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn changed_after_the_download() {
        let (dir, maker) = (temp("changed"), Maker::new());
        let source = maker.source("https://a.test/drakonyx.update");
        maker.place(&dir, "2.0.0");
        fs::write(dir.join(PACKAGE), "pbckage").unwrap();
        launch(&dir, &source, &[], &|_| Ok(())).unwrap();
        assert_eq!(help(&dir, &source, &|| true, &|_| panic!("it must not run")), Done::Failed);
        assert!(source.pending(&dir).is_none());
        // The signed file of another maker, or of an older version.
        Maker::new().place(&dir, "2.0.0");
        assert!(source.pending(&dir).is_none() && launch(&dir, &source, &[], &|_| panic!()).is_err());
        maker.place(&dir, "1.2.3");
        assert_eq!(help(&dir, &source, &|| true, &|_| panic!("it must not run")), Done::Failed);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn gives_up_after_two_tries() {
        let (dir, maker) = (temp("tries"), Maker::new());
        let source = maker.source("https://a.test/drakonyx.update");
        maker.place(&dir, "2.0.0");
        let link = vec!["https://a.test/".to_string()];
        for n in 1..=2 {
            assert_eq!(start(&dir, &source, true, false, link.clone(), &|_| Ok(())), None);
            assert_eq!(help(&dir, &source, &|| true, &|_| Ok(1603)), Done::Failed);
            // Drakonyx is opened again right after, and doesn't try then.
            assert_eq!(start(&dir, &source, true, true, vec![], &|_| panic!()), Some(link.clone()));
            assert!(matches!(source.status(&dir), Status::Failed(t) if t.contains("error 1603") && t.contains("won't try again") == (n == 2)));
        }
        assert_eq!(start(&dir, &source, true, false, link.clone(), &|_| panic!()), Some(link.clone()));
        // The user can, and a newer version gets its own chances.
        launch(&dir, &source, &[], &|_| Ok(())).unwrap();
        maker.place(&dir, "2.0.1");
        assert!(matches!(source.status(&dir), Status::Ready { .. }));
        // A helper that ends without a word counts too.
        assert_eq!(start(&dir, &source, true, false, vec![], &|_| Ok(())), None);
        assert_eq!(start(&dir, &source, true, false, vec![], &|_| Ok(())), None);
        assert_eq!(start(&dir, &source, true, false, link.clone(), &|_| panic!()), Some(link.clone()));
        assert!(matches!(source.status(&dir), Status::Failed(_)));
        // If the helper can't be started, Drakonyx just opens.
        maker.place(&dir, "2.0.2");
        assert_eq!(start(&dir, &source, true, false, link.clone(), &|_| Err(io::Error::other("x"))), Some(link));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn waits_for_ember_to_close() {
        let (dir, maker) = (temp("close"), Maker::new());
        let source = maker.source("https://a.test/drakonyx.update");
        maker.place(&dir, "2.0.0");
        launch(&dir, &source, &[], &|_| Ok(())).unwrap();
        assert_eq!(help(&dir, &source, &|| false, &|_| panic!("it must not run")), Done::Nothing);
        assert_eq!(Record::load(&dir).tries, 0);
        let held = lock(&dir).unwrap();
        assert!(lock_held(&dir) && help(&dir, &source, &|| panic!(), &|_| panic!()) == Done::Nothing);
        // An installer that hangs doesn't keep Drakonyx from opening.
        Record { started: now() - PATIENCE - 1, ..Default::default() }.save(&dir).unwrap();
        assert_eq!(start(&dir, &source, true, false, vec![], &|_| panic!()), Some(vec![]));
        drop(held);
        assert!(!lock_held(&dir));
        // Tests are not the installed Drakonyx, so nothing here can start an installation.
        assert!(!can_install() && run().is_none() && wait_for(u32::MAX));
        let c = helper_command(&dir.join(HELPER), 42);
        assert!(c.get_program() == dir.join(HELPER) && c.get_args().eq([HELPER_ARG, "42"]));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stored_links_are_checked() {
        let dir = temp("links");
        add_links(&dir, &["https://a.test/".into(), "javascript:alert(1)".into(), "--close".into()]).unwrap();
        assert_eq!(take_links(&dir, vec!["https://b.test/".into()]), ["https://a.test/", "https://b.test/"]);
        assert!(take_links(&dir, vec![]).is_empty());
        fs::write(dir.join("links.json"), "?").unwrap();
        assert!(take_links(&dir, vec![]).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    /// `EMBER_TEST_RELEASE` is a folder with what tools/make-release.ps1 made, and the public key in "update.pub".
    #[test]
    #[ignore]
    fn accepts_what_the_tool_makes() {
        let dir = PathBuf::from(std::env::var_os("EMBER_TEST_RELEASE").unwrap());
        let source = Source { address: "https://a.test/drakonyx.update".into(), keys: keys(&fs::read_to_string(dir.join("update.pub")).unwrap()), current: (0, 0, 1), turn: 0 };
        let info = source.open(&fs::read(dir.join(INFO)).unwrap()).unwrap();
        open_package(&dir, &info).unwrap();
        println!("{} {} {:?}", info.version, source.package(&info.url).unwrap(), info.notes);
    }
}
