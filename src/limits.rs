//! What the web engine may use of this PC, and what it does use.

use std::{cell::{Cell, RefCell}, collections::HashMap};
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

/// The memory this PC has, in bytes.
pub fn total_memory() -> u64 {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let _ = unsafe { GlobalMemoryStatusEx(&mut m) };
    m.ullTotalPhys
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
    use std::{os::windows::process::CommandExt, process::{Child, Command}, time::Duration};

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

    #[test]
    fn cap_holds_and_lifts() {
        let child = Busy::new();
        let pids = [child.0.id()];
        let limit = CpuLimit::new().unwrap();
        assert!(limit.set(Some(2)));
        limit.hold(&pids);
        limit.hold(&pids); // again does no harm
        pause(1000);
        let mut load = Load::new();
        load.sample(&pids);
        pause(2000);
        let capped = load.sample(&pids);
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
        pause(1000);
        let mut load = Load::new();
        load.sample(&pids[3..]);
        pause(2000);
        let capped = load.sample(&pids[3..]);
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
    fn measures_memory() {
        let me = [std::process::id()];
        let before = memory(&me);
        let block = vec![1u8; 200 << 20];
        let after = memory(&me);
        assert!(after > before + (150 << 20), "{before} and {after}");
        drop(block);
        assert!(total_memory() > 1 << 30 && total_memory() > before);
        assert_eq!(memory(&[u32::MAX]), 0);
        assert_eq!(Load::new().sample(&[u32::MAX]), 0.0);
    }
}
