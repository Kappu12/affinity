//! Handle-based Windows process and thread operations. Never retain a handle
//! between refreshes, and re-check creation time before every mutation.
use anyhow::{Context, Result, bail, ensure};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;
use windows_sys::Win32::{
    Foundation::{
        ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_FILES, FILETIME, HANDLE, INVALID_HANDLE_VALUE,
    },
    System::{Diagnostics::ToolHelp::*, SystemInformation::GROUP_AFFINITY, Threading::*},
};

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

// SAFETY: only pass newly acquired, exclusively owned handles closed by CloseHandle.
unsafe fn own(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn open_process(pid: u32, access: u32) -> io::Result<OwnedHandle> {
    unsafe {
        own(OpenProcess(
            access | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        ))
    }
}

fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

fn times(h: HANDLE, thread: bool) -> io::Result<(u64, u64)> {
    let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    let read = if thread {
        GetThreadTimes
    } else {
        GetProcessTimes
    };
    check(unsafe { read(h, &mut start, &mut end, &mut kernel, &mut user) })?;
    if ticks(end) != 0 {
        return Err(io::Error::new(io::ErrorKind::NotFound, "Target exited"));
    }
    Ok((ticks(start), ticks(kernel) + ticks(user)))
}

fn snapshot_end() -> io::Result<()> {
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
        Ok(())
    } else {
        Err(error)
    }
}

fn cpu_sets(h: HANDLE) -> io::Result<Vec<u32>> {
    let mut ids = vec![0; 64];
    loop {
        let mut count = 0;
        if unsafe { GetProcessDefaultCpuSets(h, ids.as_mut_ptr(), ids.len() as u32, &mut count) }
            != 0
        {
            ids.truncate(count as usize);
            ids.sort_unstable();
            return Ok(ids);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32)
            || count as usize <= ids.len()
        {
            return Err(error);
        }
        ids.resize(count as usize, 0);
    }
}

use crate::{Process, Settings, Thread, Topology, platform::topology};
use std::{collections::HashMap, time::Instant};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};

#[derive(Default)]
pub struct Monitor {
    samples: HashMap<(u32, u64), (Instant, u64, String)>,
}

impl Monitor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn list(&mut self) -> Result<Vec<Process>> {
        let snapshot = unsafe { own(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0))? };
        let mut item = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let cores = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }.max(1) as f64;
        let mut samples = HashMap::new();
        let mut rows = Vec::new();
        let mut valid = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut item) };
        let mut path_buffer = vec![0u16; 32768];
        while valid != 0 {
            let pid = item.th32ProcessID;
            let name = item.szExeFile.split(|&v| v == 0).next().unwrap_or_default();
            let mut row = Process {
                pid,
                name: String::from_utf16_lossy(name),
                parent: item.th32ParentProcessID,
                ..Default::default()
            };
            // Keep protected processes visible, even if Windows denies queries.
            if let Ok(handle) = open_process(pid, 0) {
                let h = handle.as_raw_handle();
                if let Ok((start, total)) = times(h, false) {
                    let now = Instant::now();
                    row.started = start;
                    if let Some(&(last, previous, ref path)) = self.samples.get(&(pid, start)) {
                        row.path.clone_from(path);
                        let elapsed = now.duration_since(last).as_secs_f64();
                        if elapsed > 0.0 {
                            row.cpu = (total.saturating_sub(previous) as f64
                                / (100_000.0 * cores * elapsed))
                                .min(100.0) as f32;
                        }
                    }
                    let mut len = path_buffer.len() as u32;
                    if row.path.is_empty()
                        && unsafe {
                            QueryFullProcessImageNameW(h, 0, path_buffer.as_mut_ptr(), &mut len)
                        } != 0
                    {
                        row.path = String::from_utf16_lossy(&path_buffer[..len as usize]);
                    }
                    samples.insert((pid, start), (now, total, row.path.clone()));
                    if !row.path.is_empty()
                        && let Some(name) = row.path.rsplit('\\').next()
                    {
                        row.name = name.to_owned();
                    }
                }
                let mut ram = PROCESS_MEMORY_COUNTERS::default();
                if unsafe {
                    K32GetProcessMemoryInfo(
                        h,
                        &mut ram,
                        size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                    )
                } != 0
                {
                    row.memory = ram.WorkingSetSize as u64;
                }
            }
            rows.push(row);
            valid = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut item) };
        }
        snapshot_end()?;
        self.samples = samples;
        Ok(rows)
    }
}

fn target(pid: u32, started: u64, access: u32) -> Result<OwnedHandle> {
    let owned = open_process(pid, access).with_context(|| format!("Cannot open PID {pid}"))?;
    let h = owned.as_raw_handle();
    let (actual, _) = times(h, false)?;
    ensure!(
        started == 0 || started == actual,
        "PID {pid} was reused. Refresh the selection."
    );
    if access != 0 {
        let mut critical = 0;
        check(unsafe { IsProcessCritical(h, &mut critical) })?;
        ensure!(
            critical == 0 && pid > 4,
            "Cannot modify a critical system process"
        );
    }
    Ok(owned)
}

const CLASSES: &[(&str, u32)] = &[
    ("low", IDLE_PRIORITY_CLASS),
    ("below-normal", BELOW_NORMAL_PRIORITY_CLASS),
    ("normal", NORMAL_PRIORITY_CLASS),
    ("above-normal", ABOVE_NORMAL_PRIORITY_CLASS),
    ("high", HIGH_PRIORITY_CLASS),
];
const IO_CLASSES: &[(&str, u32)] = &[("very-low", 0), ("low", 1), ("normal", 2)];

fn code(table: &[(&str, u32)], value: &str) -> Result<u32> {
    table
        .iter()
        .find(|p| p.0 == value)
        .map(|p| p.1)
        .with_context(|| format!("Unsupported priority '{value}'"))
}

fn label(table: &[(&str, u32)], value: u32) -> Option<String> {
    table.iter().find(|p| p.1 == value).map(|p| p.0.to_owned())
}

// ntdll does not expose these through the Win32 Threading API. ProcessIoPriority
// uses a single ULONG for both query and set. NT_SUCCESS includes informational codes.
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        h: HANDLE,
        class: u32,
        data: *mut u32,
        len: u32,
        written: *mut u32,
    ) -> i32;
    fn NtSetInformationProcess(h: HANDLE, class: u32, data: *const u32, len: u32) -> i32;
    fn NtSuspendProcess(h: HANDLE) -> i32;
    fn NtResumeProcess(h: HANDLE) -> i32;
    fn RtlNtStatusToDosError(status: i32) -> u32;
}
const PROCESS_IO_PRIORITY: u32 = 33;

fn nt(status: i32) -> io::Result<()> {
    if status < 0 {
        Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ))
    } else {
        Ok(())
    }
}

fn power(h: HANDLE) -> io::Result<PROCESS_POWER_THROTTLING_STATE> {
    let mut info = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ..Default::default()
    };
    check(unsafe {
        GetProcessInformation(
            h,
            ProcessPowerThrottling,
            ptr::from_mut(&mut info).cast(),
            size_of_val(&info) as u32,
        )
    })?;
    Ok(info)
}

fn read(h: HANDLE, topo: &Topology) -> Settings {
    let mut settings = Settings::default();
    let (mut mask, mut system) = (0, 0);
    if unsafe {
        GetActiveProcessorGroupCount() == 1
            && GetProcessAffinityMask(h, &mut mask, &mut system) != 0
    } && mask != 0
    {
        settings.affinity = Some(
            topo.cpus
                .iter()
                .filter(|cpu| mask & 1usize.checked_shl(cpu.logical).unwrap_or_default() != 0)
                .map(|cpu| cpu.index)
                .collect(),
        );
    }
    if let Ok(ids) = cpu_sets(h) {
        let indices: Vec<_> = topo
            .cpus
            .iter()
            .filter(|cpu| ids.contains(&cpu.set_id))
            .map(|cpu| cpu.index)
            .collect();
        if indices.len() == ids.len() {
            settings.cpu_sets = Some(indices);
        }
    }
    settings.priority = label(CLASSES, unsafe { GetPriorityClass(h) });
    let mut disabled = 0;
    if unsafe { GetProcessPriorityBoost(h, &mut disabled) } != 0 {
        settings.boost = Some(disabled == 0);
    }
    if let Ok(info) = power(h) {
        settings.eco = Some(info.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED != 0);
    }
    let mut memory = MEMORY_PRIORITY_INFORMATION::default();
    if unsafe {
        GetProcessInformation(
            h,
            ProcessMemoryPriority,
            ptr::from_mut(&mut memory).cast(),
            size_of_val(&memory) as u32,
        )
    } != 0
    {
        settings.memory_priority = Some(memory.MemoryPriority);
    }
    let mut io = 0;
    if unsafe { NtQueryInformationProcess(h, PROCESS_IO_PRIORITY, &mut io, 4, ptr::null_mut()) }
        >= 0
    {
        settings.io_priority = label(IO_CLASSES, io);
    }
    settings
}

pub fn get(pid: u32, started: u64) -> Result<Settings> {
    let handle = target(pid, started, 0)?;
    Ok(read(handle.as_raw_handle(), &topology()?))
}

pub fn started(pid: u32) -> Result<u64> {
    let owned = open_process(pid, 0)?;
    Ok(times(owned.as_raw_handle(), false)?.0)
}

fn cpu(topo: &Topology, index: u32) -> Result<&crate::Cpu> {
    topo.cpus
        .iter()
        .find(|cpu| cpu.index == index)
        .with_context(|| format!("Unknown CPU {index}"))
}

fn group_mask(topo: &Topology, indices: &[u32]) -> Result<GROUP_AFFINITY> {
    let first = *indices.first().context("Affinity cannot be empty")?;
    let mut group = GROUP_AFFINITY {
        Group: cpu(topo, first)?.group,
        ..Default::default()
    };
    for &index in indices {
        let c = cpu(topo, index)?;
        ensure!(
            c.group == group.Group,
            "Select CPUs from one processor group"
        );
        group.Mask |= 1usize
            .checked_shl(c.logical)
            .context("CPU exceeds native mask width")?;
    }
    Ok(group)
}

struct Plan {
    topo: Topology,
    mask: Option<GROUP_AFFINITY>,
    sets: Option<Vec<u32>>,
    class: Option<u32>,
    io: Option<u32>,
}

pub fn validate(s: &Settings) -> Result<()> {
    plan(s).map(drop)
}

fn plan(s: &Settings) -> Result<Plan> {
    let topo = topology()?;
    // Validate the entire request before the first OS change.
    let mask = s
        .affinity
        .as_ref()
        .map(|ids| {
            ensure!(
                unsafe { GetActiveProcessorGroupCount() } == 1,
                "Use CPU sets on multi-group systems"
            );
            group_mask(&topo, ids)
        })
        .transpose()?;
    let sets = s
        .cpu_sets
        .as_ref()
        .map(|indices| {
            indices
                .iter()
                .map(|&i| Ok(cpu(&topo, i)?.set_id))
                .collect::<Result<Vec<_>>>()
        })
        .transpose()?;
    let class = s.priority.as_ref().map(|p| code(CLASSES, p)).transpose()?;
    let io = s
        .io_priority
        .as_ref()
        .map(|p| code(IO_CLASSES, p))
        .transpose()?;
    if let Some(level) = s.memory_priority {
        ensure!(
            (1..=5).contains(&level),
            "Memory priority must be 1 through 5"
        );
    }

    Ok(Plan {
        topo,
        mask,
        sets,
        class,
        io,
    })
}

pub fn apply(pid: u32, started: u64, s: &Settings) -> Result<Settings> {
    let Plan {
        topo,
        mask,
        sets,
        class,
        io,
    } = plan(s)?;
    let owned = target(
        pid,
        started,
        PROCESS_SET_INFORMATION | PROCESS_QUERY_INFORMATION,
    )?;
    let h = owned.as_raw_handle();
    let power = s
        .eco
        .map(|_| power(h))
        .transpose()
        .context("Reading EcoQoS")?;
    // Windows offers no atomic operation spanning these independent settings.
    let write = || -> Result<()> {
        if let Some(level) = io {
            nt(unsafe { NtSetInformationProcess(h, PROCESS_IO_PRIORITY, &level, 4) })
                .context("I/O priority")?;
        }
        if let Some(level) = s.memory_priority {
            let info = MEMORY_PRIORITY_INFORMATION {
                MemoryPriority: level,
            };
            check(unsafe {
                SetProcessInformation(
                    h,
                    ProcessMemoryPriority,
                    ptr::from_ref(&info).cast(),
                    size_of_val(&info) as u32,
                )
            })
            .context("Memory priority")?;
        }
        if let (Some(enabled), Some(mut state)) = (s.eco, power) {
            let bit = PROCESS_POWER_THROTTLING_EXECUTION_SPEED;
            state.ControlMask |= bit;
            if enabled {
                state.StateMask |= bit;
            } else {
                state.StateMask &= !bit;
            }
            check(unsafe {
                SetProcessInformation(
                    h,
                    ProcessPowerThrottling,
                    ptr::from_ref(&state).cast(),
                    size_of_val(&state) as u32,
                )
            })
            .context("EcoQoS")?;
        }
        if let Some(class) = class {
            check(unsafe { SetPriorityClass(h, class) }).context("Priority class")?;
        }
        if let Some(enabled) = s.boost {
            check(unsafe { SetProcessPriorityBoost(h, (!enabled).into()) })
                .context("Dynamic priority boost")?;
        }
        if let Some(ids) = sets {
            let data = if ids.is_empty() {
                ptr::null()
            } else {
                ids.as_ptr()
            };
            check(unsafe { SetProcessDefaultCpuSets(h, data, ids.len() as u32) })
                .context("Default CPU sets")?;
        }
        if let Some(group) = mask {
            check(unsafe { SetProcessAffinityMask(h, group.Mask) }).context("Process affinity")?;
        }
        Ok(())
    };
    write().context("Windows rejected a setting. Earlier changes may have applied")?;
    let actual = read(h, &topo);
    let mut expected = s.clone();
    for list in [&mut expected.affinity, &mut expected.cpu_sets]
        .into_iter()
        .flatten()
    {
        list.sort_unstable();
        list.dedup();
    }
    macro_rules! verify {
        ($($field:ident),+) => { $(
            ensure!(expected.$field.is_none() || expected.$field == actual.$field,
                "Windows returned a different value for {}. Refresh to see applied settings.", stringify!($field));
        )+ };
    }
    verify!(
        affinity,
        cpu_sets,
        priority,
        boost,
        eco,
        memory_priority,
        io_priority
    );
    Ok(actual)
}

fn open_thread(pid: u32, tid: u32, access: u32) -> Result<OwnedHandle> {
    let owned = unsafe {
        own(OpenThread(
            THREAD_QUERY_LIMITED_INFORMATION | access,
            0,
            tid,
        ))?
    };
    ensure!(
        unsafe { GetProcessIdOfThread(owned.as_raw_handle()) } == pid,
        "Thread {tid} does not belong to PID {pid}"
    );
    Ok(owned)
}

pub fn threads(pid: u32, started: u64) -> Result<Vec<Thread>> {
    let _process = target(pid, started, 0)?;
    let snapshot = unsafe { own(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0))? };
    let mut item = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut valid = unsafe { Thread32First(snapshot.as_raw_handle(), &mut item) };
    let mut result = Vec::new();
    while valid != 0 {
        let tid = item.th32ThreadID;
        if item.th32OwnerProcessID == pid
            && let Ok(thread) = open_thread(pid, tid, 0)
        {
            let h = thread.as_raw_handle();
            let priority = unsafe { GetThreadPriority(h) };
            if priority != i32::MAX
                && let Ok((started, _)) = times(h, true)
            {
                result.push(Thread {
                    tid,
                    started,
                    priority,
                });
            }
        }
        valid = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut item) };
    }
    snapshot_end()?;
    Ok(result)
}

pub fn validate_thread(affinity: Option<&[u32]>, priority: Option<i32>) -> Result<()> {
    thread_plan(affinity, priority).map(drop)
}

fn thread_plan(affinity: Option<&[u32]>, priority: Option<i32>) -> Result<Option<GROUP_AFFINITY>> {
    ensure!(
        affinity.is_some() || priority.is_some(),
        "Select a thread setting"
    );
    ensure!(
        matches!(priority, None | Some(-15 | -2..=2 | 15)),
        "Invalid thread priority"
    );
    affinity
        .map(|ids| group_mask(&topology()?, ids))
        .transpose()
}

pub fn thread_set(
    pid: u32,
    started: u64,
    tid: u32,
    thread_started: u64,
    affinity: Option<Vec<u32>>,
    priority: Option<i32>,
) -> Result<()> {
    let mask = thread_plan(affinity.as_deref(), priority)?;
    let _process = target(pid, started, PROCESS_QUERY_INFORMATION)?;
    let thread = open_thread(pid, tid, THREAD_SET_INFORMATION | THREAD_QUERY_INFORMATION)?;
    let h = thread.as_raw_handle();
    let (actual, _) = times(h, true)?;
    ensure!(
        thread_started == 0 || thread_started == actual,
        "Thread ID was reused"
    );
    if let Some(mask) = mask {
        check(unsafe { SetThreadGroupAffinity(h, &mask, ptr::null_mut()) })
            .context("Thread affinity")?;
        let mut current = GROUP_AFFINITY::default();
        check(unsafe { GetThreadGroupAffinity(h, &mut current) })?;
        ensure!(
            mask.Group == current.Group && mask.Mask == current.Mask,
            "Thread affinity verification failed"
        );
    }
    if let Some(p) = priority {
        check(unsafe { SetThreadPriority(h, p) })
            .context("Thread priority failed. Affinity may have changed")?;
        ensure!(
            unsafe { GetThreadPriority(h) } == p,
            "Thread priority verification failed"
        );
    }
    Ok(())
}

pub fn action(pid: u32, started: u64, action: &str) -> Result<()> {
    ensure!(
        pid != std::process::id(),
        "Cannot suspend or end this utility"
    );
    let access = match action {
        "end" => PROCESS_TERMINATE,
        "suspend" | "resume" => PROCESS_SUSPEND_RESUME,
        _ => bail!("Unknown action {action}"),
    };
    let owned = target(pid, started, access)?;
    let h = owned.as_raw_handle();
    match action {
        "end" => check(unsafe { TerminateProcess(h, 1) })?,
        "suspend" => nt(unsafe { NtSuspendProcess(h) })?,
        _ => nt(unsafe { NtResumeProcess(h) })?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::windows::process::CommandExt,
        process::{Child, Command, Stdio},
    };

    struct Disposable(Child);
    impl Drop for Disposable {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn rejects_invalid_changes() {
        assert!(
            validate(&Settings {
                affinity: Some(vec![]),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            validate(&Settings {
                memory_priority: Some(6),
                ..Default::default()
            })
            .is_err()
        );
        assert!(validate_thread(None, Some(12)).is_err());
        assert!(action(std::process::id(), 0, "suspend").is_err());
    }

    #[test]
    fn controls_disposable_child() -> Result<()> {
        let mut child = Disposable(
            Command::new("cmd.exe")
                .args(["/d", "/q"])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()?,
        );
        let pid = child.0.id();
        let start = started(pid)?;
        let rows = Monitor::new().list()?;
        assert!(
            rows.iter()
                .any(|r| r.pid == pid && r.started == start && r.memory > 0)
        );
        let before = get(pid, start)?;
        let cpu = before
            .affinity
            .as_ref()
            .and_then(|ids| ids.first())
            .copied()
            .unwrap_or(0);
        let request = Settings {
            affinity: before.affinity.as_ref().map(|_| vec![cpu]),
            cpu_sets: Some(vec![cpu]),
            priority: Some("below-normal".into()),
            boost: Some(false),
            ..Default::default()
        };
        assert!(apply(pid, start + 1, &request).is_err());
        apply(pid, start, &request)?;
        assert_eq!(get(pid, start)?.undo_for(&request), request);
        let thread = threads(pid, start)?
            .into_iter()
            .min_by_key(|t| t.started)
            .context("No threads")?;
        assert!(thread_set(pid, start, thread.tid, thread.started + 1, None, Some(-1)).is_err());
        thread_set(
            pid,
            start,
            thread.tid,
            thread.started,
            Some(vec![cpu]),
            Some(-1),
        )?;
        apply(
            pid,
            start,
            &Settings {
                cpu_sets: Some(vec![]),
                ..Default::default()
            },
        )?;
        action(pid, start, "suspend")?;
        action(pid, start, "resume")?;
        action(pid, start, "end")?;
        child.0.wait()?;
        Ok(())
    }
}
