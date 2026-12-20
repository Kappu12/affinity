use crate::{Cpu, Topology};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::io;

use std::ptr::null_mut;
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS},
        System::{
            Kernel::PROCESSOR_NUMBER, Registry::*, SystemInformation::*,
            Threading::GetNumaProcessorNodeEx,
        },
    },
    core::{PCWSTR, w},
};

fn cpu_sets() -> Result<Vec<SYSTEM_CPU_SET_INFORMATION_0_0>> {
    let mut bytes = 0;
    let mut data = Vec::<u64>::new();
    loop {
        let capacity = bytes;
        data.resize((capacity as usize).div_ceil(8), 0);
        let ptr = if capacity == 0 {
            null_mut()
        } else {
            data.as_mut_ptr().cast()
        };
        // The API reports a byte count and may require another resize after a hotplug.
        if unsafe { GetSystemCpuSetInformation(ptr, capacity, &mut bytes, null_mut(), 0) } != 0 {
            break;
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) || bytes <= capacity {
            return Err(err).context("Reading CPU sets");
        }
    }

    let mut sets = Vec::new();
    let mut pos = 0;
    let len = bytes as usize;
    while pos < len {
        ensure!(len - pos >= 8, "Short CPU set header");
        // Windows returns variable-length records. Skip unrecognized record types.
        let ptr = unsafe { data.as_ptr().cast::<u8>().add(pos) };
        let size = unsafe { ptr.cast::<u32>().read_unaligned() } as usize;
        let ty = unsafe { ptr.add(4).cast::<i32>().read_unaligned() };
        ensure!((8..=len - pos).contains(&size), "Invalid CPU set size");
        if ty == CpuSetInformation {
            ensure!(
                size >= size_of::<SYSTEM_CPU_SET_INFORMATION>(),
                "Short CPU set"
            );
            sets.push(unsafe {
                ptr.cast::<SYSTEM_CPU_SET_INFORMATION>()
                    .read_unaligned()
                    .Anonymous
                    .CpuSet
            });
        }
        pos += size;
    }
    ensure!(!sets.is_empty(), "Windows reported no CPU sets");
    sets.sort_by_key(|s| (s.Group, s.LogicalProcessorIndex));
    Ok(sets)
}

/// Map processor-group bits to L3 capacity. Missing data is non-fatal for
/// affinity operations and disables size-based selection.
fn l3_sizes() -> Option<BTreeMap<(u16, u8), u32>> {
    use std::mem::offset_of;
    let mut bytes = 0;
    unsafe {
        GetLogicalProcessorInformationEx(RelationCache, null_mut(), &mut bytes);
    }
    if bytes == 0 {
        return None;
    }
    let mut data = vec![0u64; (bytes as usize).div_ceil(8)];
    if unsafe {
        GetLogicalProcessorInformationEx(RelationCache, data.as_mut_ptr().cast(), &mut bytes)
    } == 0
    {
        return None;
    }
    let mut result = BTreeMap::new();
    let mut pos = 0;
    let len = bytes as usize;
    const HEADER: usize = offset_of!(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Anonymous);
    const MASKS: usize = HEADER + offset_of!(CACHE_RELATIONSHIP, Anonymous);
    while pos < len {
        if len - pos < HEADER + size_of::<CACHE_RELATIONSHIP>() {
            return None;
        }
        // The API packs variable-length cache records, each with a trailing
        // array of GROUP_AFFINITY masks. Do not read the full outer union.
        let ptr = unsafe { data.as_ptr().cast::<u8>().add(pos) };
        let size = unsafe { ptr.add(4).cast::<u32>().read_unaligned() } as usize;
        if !(HEADER + size_of::<CACHE_RELATIONSHIP>()..=len - pos).contains(&size) {
            return None;
        }
        let cache = unsafe {
            ptr.add(HEADER)
                .cast::<CACHE_RELATIONSHIP>()
                .read_unaligned()
        };
        if cache.Level == 3 && (cache.Type == CacheUnified || cache.Type == CacheData) {
            // Older Windows versions have a single mask and no GroupCount.
            let groups = cache.GroupCount.max(1) as usize;
            if MASKS + groups * size_of::<GROUP_AFFINITY>() > size {
                return None;
            }
            for i in 0..groups {
                let affinity = unsafe {
                    ptr.add(MASKS)
                        .cast::<GROUP_AFFINITY>()
                        .add(i)
                        .read_unaligned()
                };
                let mut mask = affinity.Mask;
                while mask != 0 {
                    let key = (affinity.Group, mask.trailing_zeros() as u8);
                    result.insert(key, cache.CacheSize / (1024 * 1024));
                    mask &= mask - 1;
                }
            }
        }
        pos += size;
    }
    Some(result)
}
pub fn topology() -> Result<Topology> {
    let sets = cpu_sets()?;
    let sizes = l3_sizes().unwrap_or_default();
    let max_class = sets
        .iter()
        .map(|s| s.EfficiencyClass)
        .max()
        .unwrap_or_default();
    let hybrid = sets.iter().any(|s| s.EfficiencyClass != max_class);
    // Core and cache indices are group-relative, whereas our selectors are global.
    let mut cores = BTreeMap::new();
    let mut caches = BTreeMap::new();
    let mut cpus = Vec::with_capacity(sets.len());
    for s in sets {
        let processor = PROCESSOR_NUMBER {
            Group: s.Group,
            Number: s.LogicalProcessorIndex,
            Reserved: 0,
        };
        let mut node = 0;
        if unsafe { GetNumaProcessorNodeEx(&processor, &mut node) } == 0 {
            return Err(io::Error::last_os_error()).context("Reading NUMA topology");
        }
        let next_core = cores.len() as u32;
        let next_cache = caches.len() as u32;
        let kind = if !hybrid {
            "Standard"
        } else if s.EfficiencyClass == max_class {
            "P"
        } else {
            "E"
        };
        cpus.push(Cpu {
            index: cpus.len() as u32,
            set_id: s.Id,
            group: s.Group,
            logical: s.LogicalProcessorIndex.into(),
            core: *cores.entry((s.Group, s.CoreIndex)).or_insert(next_core),
            l3: *caches
                .entry((s.Group, s.LastLevelCacheIndex))
                .or_insert(next_cache),
            l3_mb: sizes
                .get(&(s.Group, s.LogicalProcessorIndex))
                .copied()
                .unwrap_or_default(),
            numa: node.into(),
            parked: unsafe { s.Anonymous1.AllFlags } as u32 & SYSTEM_CPU_SET_INFORMATION_PARKED
                != 0,
            kind: kind.into(),
        });
    }
    let model = read_string(
        HKEY_LOCAL_MACHINE,
        w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
        w!("ProcessorNameString"),
    )
    .ok()
    .flatten()
    .unwrap_or_else(|| "Unknown CPU".into())
    .trim()
    .to_owned();
    Ok(Topology { model, cpus })
}

/// Commas form unions. Validate each term separately so typos cannot silently
/// narrow a process to a subset of the requested processors.
pub fn parse_cpus(input: &str, topo: &Topology) -> Result<Vec<u32>> {
    let available: BTreeSet<_> = topo.cpus.iter().map(|c| c.index).collect();
    let mut result = BTreeSet::new();
    for token in input.to_ascii_lowercase().split(',') {
        let token = token.trim();
        ensure!(!token.is_empty(), "Expected a CPU selector");
        let mut selected = Vec::new();
        if let Some(hex) = token.strip_prefix("0x") {
            for (i, ch) in hex.chars().rev().enumerate() {
                let nibble = ch.to_digit(16).context("Invalid CPU mask")?;
                for bit in 0..4 {
                    if nibble & (1 << bit) != 0 {
                        selected.push(u32::try_from(i * 4 + bit)?);
                    }
                }
            }
        } else if token == "largest-l3" {
            ensure!(
                topo.cpus.iter().all(|c| c.l3_mb > 0),
                "L3 size unavailable for one or more CPUs"
            );
            let largest = topo.cpus.iter().map(|c| c.l3_mb).max().context("No CPUs")?;
            selected.extend(
                topo.cpus
                    .iter()
                    .filter(|c| c.l3_mb == largest)
                    .map(|c| c.index),
            );
        } else if token.starts_with(|c: char| c.is_ascii_digit()) {
            let (lo, hi) = token.split_once('-').unwrap_or((token, token));
            let lo: u32 = lo.trim().parse().context("Invalid CPU number")?;
            let hi: u32 = hi.trim().parse().context("Invalid CPU number")?;
            ensure!(
                lo <= hi && hi - lo < available.len() as u32,
                "Invalid CPU range {token}"
            );
            selected.extend(lo..=hi);
        } else {
            let mut seen = BTreeSet::new();
            for c in &topo.cpus {
                let include = match token {
                    "all" => true,
                    "physical" => seen.insert((c.group, c.core)),
                    "p" | "e" => c.kind.eq_ignore_ascii_case(token),
                    _ => {
                        let (name, n) = token
                            .split_once(':')
                            .with_context(|| format!("Unknown CPU selector {token}"))?;
                        let id: u32 = n.parse().context("Invalid topology index")?;
                        match name {
                            "l3" => c.l3 == id,
                            "numa" => c.numa == id,
                            "group" => u32::from(c.group) == id,
                            "core" => c.core == id,
                            _ => bail!("Unknown CPU selector {token}"),
                        }
                    }
                };
                if include {
                    selected.push(c.index);
                }
            }
        }
        ensure!(!selected.is_empty(), "No CPUs match {token}");
        for index in selected {
            ensure!(available.contains(&index), "CPU {index} is unavailable");
            result.insert(index);
        }
    }
    Ok(result.into_iter().collect())
}

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const ENTRY: PCWSTR = w!("AffinityUI");

fn read_string(root: HKEY, path: PCWSTR, key: PCWSTR) -> Result<Option<String>> {
    let mut value = [0u16; 1024];
    let mut size = size_of_val(&value) as u32;
    let rc = unsafe {
        RegGetValueW(
            root,
            path,
            key,
            RRF_RT_REG_SZ,
            null_mut(),
            value.as_mut_ptr().cast(),
            &mut size,
        )
    };
    match rc {
        ERROR_FILE_NOT_FOUND => Ok(None),
        ERROR_SUCCESS => Ok(Some(String::from_utf16(
            &value[..(size as usize / 2).saturating_sub(1)],
        )?)),
        _ => Err(io::Error::from_raw_os_error(rc as i32).into()),
    }
}

fn command() -> Result<String> {
    let path = std::env::current_exe()?.with_file_name("affinity-ui.exe");
    Ok(format!(
        "\"{}\" --minimized",
        path.to_str().context("Invalid UI path")?
    ))
}

pub fn installed() -> bool {
    let Some(root) = std::env::var_os("ProgramFiles") else {
        return false;
    };
    std::env::current_exe().is_ok_and(|exe| {
        exe.parent().is_some_and(|dir| {
            dir.as_os_str()
                .eq_ignore_ascii_case(std::path::Path::new(&root).join("Affinity").as_os_str())
        })
    })
}

fn scheduled_startup(mode: &str) -> Result<bool> {
    use std::os::windows::process::CommandExt;
    let shell =
        std::path::PathBuf::from(std::env::var_os("SystemRoot").context("Missing SystemRoot")?)
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let script = format!("$mode = '{mode}'\n{}", include_str!("startup.ps1"));
    let result = std::process::Command::new(shell)
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .context("Contacting Windows Task Scheduler")?;
    match result.status.code() {
        Some(0) => Ok(mode != "off"),
        Some(10) if mode == "status" => Ok(false),
        _ => bail!(
            "Could not manage sign-in task. Check administrator approval. {}",
            String::from_utf8_lossy(&result.stderr).trim()
        ),
    }
}

pub fn startup() -> Result<bool> {
    if installed() {
        return scheduled_startup("status");
    }
    let cmd = command()?;
    Ok(read_string(HKEY_CURRENT_USER, RUN, ENTRY)?.is_some_and(|v| v.eq_ignore_ascii_case(&cmd)))
}

pub fn set_startup(enabled: bool) -> Result<()> {
    if installed() {
        scheduled_startup(if enabled { "on" } else { "off" })?;
        return Ok(());
    }
    let rc = if enabled {
        let path = std::env::current_exe()?.with_file_name("affinity-ui.exe");
        ensure!(path.is_file(), "Cannot find {}", path.display());
        if let Some(existing) = read_string(HKEY_CURRENT_USER, RUN, ENTRY)? {
            ensure!(
                existing
                    .to_ascii_lowercase()
                    .ends_with(r#"\affinity-ui.exe" --minimized"#),
                "Another program already uses the AffinityUI startup entry"
            );
        }
        let value: Vec<_> = command()?.encode_utf16().chain([0]).collect();
        ensure!(
            value.len() <= 260,
            "Startup command exceeds the Windows Run limit"
        );
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                ENTRY,
                REG_SZ,
                value.as_ptr().cast(),
                (value.len() * 2) as u32,
            )
        }
    } else {
        if !startup()? {
            return Ok(());
        }
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, ENTRY) }
    };
    if rc != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(rc as i32)).context("Updating sign-in startup");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Topology {
        Topology {
            model: "Test".into(),
            cpus: (0..=64)
                .map(|i| Cpu {
                    index: i,
                    group: (i / 64) as u16,
                    core: i / 2,
                    l3: i / 32,
                    numa: i / 64,
                    kind: if i < 64 { "P" } else { "E" }.into(),
                    ..Cpu::default()
                })
                .collect(),
        }
    }

    #[test]
    fn union_across_groups() {
        let t = sample();
        for token in ["group:1", "l3:2", "numa:1", "E", "0x10000000000000000"] {
            assert_eq!(parse_cpus(token, &t).unwrap(), vec![64]);
        }
        assert_eq!(
            parse_cpus("e,1-2,0X5,core:1", &t).unwrap(),
            vec![0, 1, 2, 3, 64]
        );
        assert_eq!(
            parse_cpus("physical", &t).unwrap(),
            (0..=64).step_by(2).collect::<Vec<_>>()
        );
        assert_eq!(parse_cpus("p", &t).unwrap().len(), 64);
        assert_eq!(parse_cpus("all", &t).unwrap().len(), 65);
    }

    #[test]
    fn reject_empty_or_partial_matches() {
        let t = sample();
        for token in [
            "",
            "2,",
            "p,group:2",
            "0x0",
            "0x",
            "0xz",
            "0-4294967295",
            "65",
            "1-0",
            "0x20000000000000001",
        ] {
            assert!(parse_cpus(token, &t).is_err(), "{token}");
        }
    }

    #[test]
    fn largest_l3_includes_ties_and_requires_complete_data() {
        let mut t = sample();
        for cpu in &mut t.cpus {
            cpu.l3_mb = if cpu.l3 == 0 { 1 } else { 2 };
        }
        assert_eq!(
            parse_cpus("largest-l3", &t).unwrap(),
            (32..=64).collect::<Vec<_>>()
        );
        t.cpus[0].l3_mb = 0;
        assert!(parse_cpus("largest-l3", &t).is_err());
    }

    #[test]
    fn windows_cpu_sets() {
        let t = topology().unwrap();
        let selection = parse_cpus("largest-l3", &t);

        assert_eq!(selection.is_ok(), t.cpus.iter().all(|c| c.l3_mb > 0));
        assert_eq!(
            t.cpus
                .iter()
                .map(|cpu| cpu.set_id)
                .collect::<BTreeSet<_>>()
                .len(),
            t.cpus.len()
        );
        assert!(!parse_cpus("physical", &t).unwrap().is_empty());
    }
}
