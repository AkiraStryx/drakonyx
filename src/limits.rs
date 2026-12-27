//! What the web engine may use of this PC, and what it does use.

use std::{cell::{Cell, RefCell}, collections::HashMap, time::Duration};
#[cfg(test)]
use std::time::Instant;
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE, STILL_ACTIVE},
    System::{
        JobObjects::*,
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::*,
    },
};

struct Owned(HANDLE);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { let _ = CloseHandle(self.0); }
    }
}

fn process(pid: u32, rights: PROCESS_ACCESS_RIGHTS) -> Option<Owned> {
    unsafe { OpenProcess(rights, false, pid) }.ok().map(Owned)
}

/// Keeps the web engine's processes under a CPU limit with job objects.
/// Closing the handles ends nothing: a job lives on until its last process ends.
///
/// Windows only nests a job inside the ones a process is already in, and the engine gives most processes
/// a job of their own. Those that the browser process starts once it is in `job` are in it as well, but
/// those it had started before can't join. They get a job each, and so the limit each.
pub struct CpuLimit {
    job: Owned,
    late: RefCell<HashMap<u32, Owned>>,
    percent: Cell<Option<u32>>,
}

impl CpuLimit {
    pub fn new() -> Option<Self> {
        Some(CpuLimit { job: job()?, late: Default::default(), percent: Cell::new(None) })
    }

    /// A share of the whole PC, 1 to 100. `None` lifts it.
    pub fn set(&self, percent: Option<u32>) -> bool {
        self.percent.set(percent);
        self.late.borrow().values().for_each(|j| { cap(j, percent); });
        cap(&self.job, percent)
    }

    /// Adds the processes that aren't in it yet. What they start from then on is in it by itself.
    pub fn hold(&self, pids: &[u32]) {
        let mut late = self.late.borrow_mut();
        late.retain(|&pid, j| process(pid, PROCESS_QUERY_LIMITED_INFORMATION).is_some_and(|p| running(&p) && inside(&p, j)));
        for &pid in pids {
            let Some(p) = process(pid, PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION) else { continue };
            if !running(&p) || late.contains_key(&pid) || inside(&p, &self.job) || unsafe { AssignProcessToJobObject(self.job.0, p.0) }.is_ok() {
                continue;
            }
            if let Some(own) = job().filter(|j| unsafe { AssignProcessToJobObject(j.0, p.0) }.is_ok()) {
                cap(&own, self.percent.get());
                late.insert(pid, own);
            }
        }
    }
}

impl Drop for CpuLimit {
    fn drop(&mut self) {
        self.set(None); // the engine may take a moment to close, and shouldn't be slow about it
    }
}

fn job() -> Option<Owned> {
    unsafe { CreateJobObjectW(None, None) }.ok().map(Owned)
}

/// One that has ended can still be opened for a while.
fn running(p: &Owned) -> bool {
    let mut code = 0;
    unsafe { GetExitCodeProcess(p.0, &mut code) }.is_ok() && code == STILL_ACTIVE.0 as u32
}

fn inside(p: &Owned, job: &Owned) -> bool {
    let mut yes = false.into();
    unsafe { IsProcessInJob(p.0, Some(job.0), &mut yes) }.is_ok() && yes.as_bool()
}

fn cap(job: &Owned, percent: Option<u32>) -> bool {
    let mut info = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION::default();
    if let Some(p) = percent {
        info.ControlFlags = JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP;
        info.Anonymous.CpuRate = p.clamp(1, 100) * 100;
    }
    unsafe { SetInformationJobObject(job.0, JobObjectCpuRateControlInformation, &info as *const _ as _, size_of_val(&info) as u32) }.is_ok()
}

/// The memory that belongs to these processes alone, in bytes.
pub fn memory(pids: &[u32]) -> u64 {
    pids.iter().filter_map(|&pid| {
        let p = process(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
        unsafe { GetProcessMemoryInfo(p.0, &mut m as *mut _ as _, size_of_val(&m) as u32) }.ok()?;
        Some(m.PrivateUsage as u64)
    }).sum()
}

/// Zeros if Windows doesn't say.
fn status() -> MEMORYSTATUSEX {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let _ = unsafe { GlobalMemoryStatusEx(&mut m) };
    m
}

/// The memory this PC has, in bytes.
pub fn total_memory() -> u64 {
    status().ullTotalPhys
}

/// Whether Windows itself runs low on memory, whichever program uses it.
pub fn windows_is_low() -> bool {
    let m = status();
    is_low(m.ullTotalPhys, m.ullAvailPhys, m.ullAvailPageFile)
}

/// Windows has a notice of its own for this, but it only comes with some 64 MB left, when the PC has long been slow.
/// `promise`: what programs can still ask for. It runs out before the memory does if the page file is small.
fn is_low(total: u64, free: u64, promise: u64) -> bool {
    total > 0 && free.min(promise) < (total / 20).min(1 << 30)
}

/// A background tab that may be unloaded.
pub struct Idle { pub id: u32, pub left: Duration, pub asleep: bool, pub refused: bool }

/// Which tabs to put to sleep (false) or unload (true) now, the one that was left the longest ago first.
/// A few at a time: it takes a moment to show. `over`: pages use more than the user wants. `low`: Windows runs low.
pub fn to_free(over: bool, low: bool, mut idle: Vec<Idle>) -> Vec<(u32, bool)> {
    let (mut sleep, mut unload) = if over { (usize::MAX, 3) } else if low { (2, 2) } else { return vec![] };
    // A PC can stay low for hours, and must not lose the page that the user only looked away from.
    idle.retain(|t| t.left.as_secs() >= if over { 10 } else { 60 });
    idle.sort_by_key(|t| std::cmp::Reverse((t.left, t.id)));
    idle.retain(|t| {
        // One that won't sleep must not keep the others waiting.
        let left = if t.asleep { &mut unload } else if over || !t.refused { &mut sleep } else { return false };
        let go = *left > 0;
        *left -= go as usize;
        go
    });
    idle.into_iter().map(|t| (t.id, t.asleep)).collect()
}

#[cfg(test)]
use windows::Win32::Foundation::FILETIME;

/// How busy processes keep the PC.
#[cfg(test)]
pub struct Load {
    /// When each process started and the time it had used, by its number. Numbers are used again.
    seen: HashMap<u32, (u64, u64)>,
    at: Instant,
    processors: u32,
}

#[cfg(test)]
impl Load {
    pub fn new() -> Self {
        Load { seen: HashMap::new(), at: Instant::now(), processors: unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }.max(1) }
    }

    /// Percent of the whole PC since the last call. A process counts from the second call that names it.
    pub fn sample(&mut self, pids: &[u32]) -> f32 {
        let now: HashMap<u32, (u64, u64)> = pids.iter().filter_map(|&pid| Some((pid, used(pid)?))).collect();
        let spent: u64 = now.iter().filter_map(|(pid, (start, used))| {
            self.seen.get(pid).filter(|was| was.0 == *start).map(|was| used.saturating_sub(was.1))
        }).sum();
        let passed = std::mem::replace(&mut self.at, Instant::now()).elapsed().as_secs_f64();
        self.seen = now;
        (spent as f64 / 1e7 / passed.max(0.001) / self.processors as f64 * 100.0).min(100.0) as f32
    }
}

/// When a process started, and the processor time it has used, in units of 100 ns.
#[cfg(test)]
fn used(pid: u32) -> Option<(u64, u64)> {
    let p = process(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    unsafe { GetProcessTimes(p.0, &mut start, &mut end, &mut kernel, &mut user) }.ok()?;
    let n = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    Some((n(start), n(kernel) + n(user)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::windows::process::CommandExt, process::{Child, Command}};

    /// A process of our own that keeps eight processors busy. It ends by itself if the test can't end it.
    struct Busy(Child);
    impl Busy {
        fn new() -> Busy {
            let me = std::env::current_exe().unwrap();
            Busy(Command::new(me).args(["--ignored", "--exact", "limits::tests::spin"]).env("EMBER_SPIN", "1")
                .stdout(std::process::Stdio::null()).creation_flags(CREATE_NO_WINDOW.0).spawn().unwrap())
        }
    }
    impl Drop for Busy {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    #[ignore]
    fn spin() {
        if std::env::var_os("EMBER_SPIN").is_none() { return }
        let start = Instant::now();
        let threads: Vec<_> = (0..8).map(|_| std::thread::spawn(move || while start.elapsed().as_secs() < 30 { std::hint::spin_loop() })).collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
    }

    fn pause(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    /// The load under a cap of 2%. A busy PC can push one reading a little over, so up to three count;
    /// without a cap, all of them would be far above.
    fn capped(load: &mut Load, pids: &[u32]) -> f32 {
        pause(1000);
        load.sample(pids);
        let mut lowest = f32::MAX;
        for _ in 0..3 {
            pause(2000);
            lowest = lowest.min(load.sample(pids));
            if lowest < 3.0 { break }
        }
        lowest
    }

    #[test]
    fn cap_holds_and_lifts() {
        let child = Busy::new();
        let pids = [child.0.id()];
        let limit = CpuLimit::new().unwrap();
        assert!(limit.set(Some(2)));
        limit.hold(&pids);
        limit.hold(&pids); // again does no harm
        let mut load = Load::new();
        let capped = capped(&mut load, &pids);
        assert!(limit.set(None));
        pause(300);
        load.sample(&pids);
        pause(1500);
        let free = load.sample(&pids);
        // A limit that is dropped while it is on ends nothing and leaves nothing behind.
        assert!(limit.set(Some(2)));
        drop(limit);
        pause(300);
        load.sample(&pids);
        pause(1500);
        let after = load.sample(&pids);
        println!("{capped:.2}% with a cap of 2%, {free:.2}% without, {after:.2}% after dropping it");
        assert!((0.2..3.0).contains(&capped), "{capped}");
        assert!(free > capped * 1.7 && after > capped * 1.7, "{free} and {after}");
    }

    /// Like a page that the engine had started, in a job of its own, before the browser process joined.
    #[test]
    fn late_ones_are_held_too() {
        let (first, second) = (Busy::new(), Busy::new());
        let (ours, other) = (CpuLimit::new().unwrap(), job().unwrap());
        let open = process(second.0.id(), PROCESS_ALL_ACCESS).unwrap();
        let screen = JOBOBJECT_BASIC_UI_RESTRICTIONS { UIRestrictionsClass: JOB_OBJECT_UILIMIT_HANDLES | JOB_OBJECT_UILIMIT_READCLIPBOARD };
        unsafe {
            SetInformationJobObject(other.0, JobObjectBasicUIRestrictions, &screen as *const _ as _, size_of_val(&screen) as u32).unwrap();
            AssignProcessToJobObject(other.0, open.0).unwrap();
        }
        ours.set(Some(2));
        let pids = [first.0.id(), 0, u32::MAX, second.0.id()];
        ours.hold(&pids);
        ours.hold(&pids);
        assert_eq!(ours.late.borrow().len(), 1);
        let mut load = Load::new();
        let capped = capped(&mut load, &pids[3..]);
        ours.set(None);
        pause(300);
        load.sample(&pids[3..]);
        pause(1500);
        let free = load.sample(&pids[3..]);
        println!("late: {capped:.2}% with a cap of 2%, {free:.2}% without");
        assert!((0.2..3.0).contains(&capped) && free > capped * 1.7, "{capped} and {free}");
        drop((second, open));
        ours.hold(&pids);
        assert!(ours.late.borrow().is_empty());
    }

    #[test]
    fn knows_when_windows_is_low() {
        const GB: u64 = 1 << 30;
        assert!(!is_low(16 * GB, 4 * GB, 10 * GB) && !is_low(16 * GB, GB, 2 * GB));
        assert!(is_low(16 * GB, GB / 2, 10 * GB) && is_low(16 * GB, 8 * GB, GB / 2)); // memory, and what may be asked for
        assert!(!is_low(4 * GB, GB / 4, GB) && is_low(4 * GB, GB / 6, GB)); // a small PC always has less left
        assert!(!is_low(128 * GB, 2 * GB, 2 * GB) && is_low(128 * GB, GB - 1, 2 * GB)); // and a large one more
        assert!(!is_low(0, 0, 0)); // Windows didn't say
        assert!(status().ullTotalPhys > GB && status().ullAvailPageFile > 0);
    }

    fn idle(id: u32, left: u64, asleep: bool) -> Idle {
        Idle { id, left: Duration::from_secs(left), asleep, refused: false }
    }

    #[test]
    fn frees_the_longest_unused_first() {
        let tabs = || vec![idle(1, 60, true), idle(2, 500, true), idle(3, 9, true), idle(4, 90, true), idle(5, 300, false), idle(6, 200, false), idle(7, 100, false)];
        assert_eq!(to_free(false, false, tabs()), []);
        assert_eq!(to_free(false, true, tabs()), [(2, true), (5, false), (6, false), (4, true)]);
        assert_eq!(to_free(true, false, tabs()), [(2, true), (5, false), (6, false), (7, false), (4, true), (1, true)]);
        assert_eq!(to_free(true, true, tabs()), to_free(true, false, tabs()));
        assert_eq!(to_free(false, true, vec![]), []);
        assert_eq!(to_free(false, true, vec![idle(1, 59, true)]), []); // just left
        assert_eq!(to_free(true, true, vec![idle(1, 59, true)]), [(1, true)]);
        // Those that won't sleep let others go first.
        let mut stuck = tabs();
        stuck.iter_mut().filter(|t| t.id == 5 || t.id == 6).for_each(|t| t.refused = true);
        assert_eq!(to_free(false, true, stuck), [(2, true), (7, false), (4, true)]);
    }

    /// Windows is low for four rounds and then has enough again.
    #[test]
    fn stops_when_there_is_enough_again() {
        let mut open: Vec<Idle> = (1..=9).map(|n| idle(n, 1000 - n as u64, false)).collect();
        let mut gone = vec![];
        for low in [true, true, true, true, false, false] {
            let before = gone.len();
            for (id, unload) in to_free(false, low, open.iter().map(|t| idle(t.id, t.left.as_secs(), t.asleep)).collect()) {
                if unload { gone.push(id) } else { open.iter_mut().find(|t| t.id == id).unwrap().asleep = true }
            }
            assert!(gone.len() - before <= 2);
            open.retain(|t| !gone.contains(&t.id));
        }
        assert_eq!(gone, [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn measures_memory() {
        let me = [std::process::id()];
        let before = memory(&me);
        let block = std::hint::black_box(vec![1u8; 200 << 20]); // or an optimised build leaves it out
        let after = memory(&me);
        assert!(after > before + (150 << 20), "{before} and {after}");
        drop(block);
        assert!(total_memory() > 1 << 30 && total_memory() > before);
        assert_eq!(memory(&[u32::MAX]), 0);
        assert_eq!(Load::new().sample(&[u32::MAX]), 0.0);
    }
}
