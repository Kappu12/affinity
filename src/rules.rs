//! Per-user launch rules. A hidden tray window keeps the same worker running.
//! No changes are reverted on disable, and no new writes are made for disabled rules.
use crate::{Settings, backend, presets};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs, io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::Once,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE, UNICODE_STRING},
    System::{
        Diagnostics::ToolHelp::*,
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub enabled: bool,
    pub apps: BTreeMap<String, Rule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub enabled: bool,
    pub settings: Settings,
}

const SERVICE_HOST: &str = "svchost.exe";

fn service_group(name: &str) -> Option<&str> {
    let group = name.strip_prefix("svchost.exe (")?.strip_suffix(" -p)")?;
    (!group.is_empty()
        && group.len() <= 128
        && group
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.')))
    .then_some(group)
}

pub fn validate_name(name: &str) -> Result<String> {
    let lower = name.to_lowercase();
    if service_group(&lower).is_some() {
        return Ok(lower);
    }
    ensure!(
        lower != SERVICE_HOST,
        "Generic svchost rules are not supported"
    );
    ensure!(
        lower.ends_with(".exe")
            && !lower[..lower.len() - 4].trim().is_empty()
            && name.trim() == name
            && name.encode_utf16().count() <= 255
            && !name.contains(['*', '?', ':', '/', '\\', '<', '>', '|', '"'])
            && !name.chars().any(char::is_control),
        "Use an exact executable name such as example.exe, without a path or wildcards"
    );
    Ok(lower)
}

fn normalize(mut cfg: Config) -> Result<Config> {
    for (name, mut rule) in std::mem::take(&mut cfg.apps) {
        let key = validate_name(&name)?;
        ensure!(
            !rule.enabled || rule.settings != Settings::default(),
            "Empty rule for {name}"
        );
        for list in [&mut rule.settings.affinity, &mut rule.settings.cpu_sets]
            .into_iter()
            .flatten()
        {
            list.sort_unstable();
            list.dedup();
        }
        ensure!(
            cfg.apps.insert(key, rule).is_none(),
            "Duplicate rule for {name}"
        );
    }
    Ok(cfg)
}

fn read<T: serde::de::DeserializeOwned + Default>(file: &str) -> Result<T> {
    match fs::read(presets::directory()?.join(file)) {
        Ok(data) => serde_json::from_slice(&data).with_context(|| format!("Reading {file}")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.into()),
    }
}

pub fn load() -> Result<Config> {
    normalize(read("rules.json")?)
}

fn validated(config: &Config) -> Result<Config> {
    let config = normalize(config.clone())?;
    for (name, rule) in &config.apps {
        if rule.enabled {
            backend::validate(&rule.settings)
                .with_context(|| format!("Invalid rule for {name}"))?;
        }
    }
    Ok(config)
}

pub fn validate(config: &Config) -> Result<()> {
    validated(config).map(drop)
}

pub fn save(config: &Config) -> Result<()> {
    presets::store(
        "rules.json",
        &serde_json::to_vec_pretty(&validated(config)?)?,
    )
}

impl Config {
    fn active(&self, name: &str) -> Option<&Settings> {
        self.apps
            .get(name)
            .filter(|r| self.enabled && r.enabled)
            .map(|r| &r.settings)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Status {
    pid: u32,
    started: String,
    name: String,
    outcome: String,
}

/// Last worker snapshot, limited to entries still enabled in the current config.
pub fn status() -> Result<Value> {
    let config = load()?;
    if !config.enabled {
        return Ok(Value::Array(Vec::new()));
    }
    let mut rows: Vec<Status> = read("rule-status.json")?;
    rows.retain(|row| config.active(&row.name).is_some());
    Ok(serde_json::to_value(rows)?)
}

// A Toolhelp snapshot lists executable names without opening every process or
// sampling memory, CPU time and paths for unrelated applications.
fn matches(config: &Config) -> Result<BTreeMap<u32, String>> {
    let mut found = BTreeMap::new();
    if !config.enabled || !config.apps.values().any(|r| r.enabled) {
        return Ok(found);
    }
    let scoped: Vec<_> = config
        .apps
        .iter()
        .filter_map(|(name, rule)| {
            rule.enabled
                .then(|| service_group(name))
                .flatten()
                .map(|group| (name, group))
        })
        .collect();
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error().into());
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut item = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut next = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut item) };
    while next != 0 {
        let pid = item.th32ProcessID;
        let name = item.szExeFile.split(|&v| v == 0).next().unwrap_or_default();
        if pid > 4
            && pid != std::process::id()
            && let Ok(name) = String::from_utf16(name)
        {
            let name = name.to_lowercase();
            if name == SERVICE_HOST {
                if let [(key, _)] = scoped.as_slice() {
                    // With a single filter, scan() can cache exclusions by process identity.
                    found.insert(pid, (*key).clone());
                } else if !scoped.is_empty()
                    && let Some(cmd) = command_line(pid)
                    && let Some((key, _)) = scoped
                        .iter()
                        .find(|(_, group)| service_command(&cmd, group))
                {
                    found.insert(pid, (*key).clone());
                }
            } else if config.active(&name).is_some() {
                found.insert(pid, name);
            }
        }
        next = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut item) };
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return Err(error.into());
    }
    Ok(found)
}

// ProcessCommandLineInformation returns a counted UTF-16 string inside the
// caller buffer. A failed, truncated or unreadable query never matches.
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        h: HANDLE,
        class: u32,
        data: *mut u32,
        len: u32,
        written: *mut u32,
    ) -> i32;
}

fn command_line(pid: u32) -> Option<String> {
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return None;
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    // Sufficient for this specific service invocation. No arbitrary command lines.
    let mut buffer = [0usize; 256];
    let capacity = size_of_val(&buffer);
    let mut written = 0;
    let status = unsafe {
        NtQueryInformationProcess(
            handle.as_raw_handle(),
            60,
            buffer.as_mut_ptr().cast(),
            capacity as u32,
            &mut written,
        )
    };
    if status < 0 || !(size_of::<UNICODE_STRING>()..=capacity).contains(&(written as usize)) {
        return None;
    }
    // usize alignment covers UNICODE_STRING. Validate its embedded pointer
    // before deriving the UTF-16 slice from the original allocation.
    let text = unsafe { buffer.as_ptr().cast::<UNICODE_STRING>().read() };
    let offset = text.Buffer.addr().checked_sub(buffer.as_ptr().addr())?;
    let len = usize::from(text.Length);
    if offset < size_of::<UNICODE_STRING>()
        || !offset.is_multiple_of(2)
        || !len.is_multiple_of(2)
        || offset.checked_add(len)? > written as usize
    {
        return None;
    }
    let words = unsafe {
        std::slice::from_raw_parts(buffer.as_ptr().cast::<u16>().add(offset / 2), len / 2)
    };
    String::from_utf16(words).ok()
}

// Deliberately exclude service-specific hosts with a trailing "-s Service".
fn service_command(command: &str, group: &str) -> bool {
    let (path, args) = if let Some(quoted) = command.strip_prefix('"') {
        let Some(pair) = quoted.split_once('"') else {
            return false;
        };
        pair
    } else {
        let Some(split) = command.find([' ', '\t']) else {
            return false;
        };
        command.split_at(split)
    };
    path.rsplit('\\')
        .next()
        .is_some_and(|file| file.eq_ignore_ascii_case("svchost.exe"))
        && args.starts_with([' ', '\t'])
        && args
            .split_ascii_whitespace()
            .map(str::to_ascii_lowercase)
            .eq(["-k", group, "-p"])
}

// A PID can be recycled between Toolhelp enumeration and started(). Check the
// live filename too. Both backend calls then verify the exact FILETIME.
fn verify_image(pid: u32, expected: &str) -> Result<()> {
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut path = vec![0u16; 32768];
    let mut length = path.len() as u32;
    if unsafe {
        QueryFullProcessImageNameW(handle.as_raw_handle(), 0, path.as_mut_ptr(), &mut length)
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let actual = String::from_utf16(&path[..length as usize])?;
    ensure!(
        actual
            .rsplit('\\')
            .next()
            .unwrap_or_default()
            .to_lowercase()
            == expected,
        "Process image changed"
    );
    Ok(())
}

fn apply_if_needed(
    pid: u32,
    started: u64,
    name: &str,
    settings: &Settings,
    reload: impl FnOnce() -> Result<Config>,
) -> Result<bool> {
    ensure!(started != 0, "Process creation time unavailable");
    let group = service_group(name);
    verify_image(pid, if group.is_some() { SERVICE_HOST } else { name })?;
    let delta = settings.changes_from(&backend::get(pid, started)?);
    if delta == Settings::default() {
        return Ok(false);
    }
    ensure!(
        reload()?.active(name) == Some(settings),
        "Rule changed before apply"
    );
    if let Some(group) = group {
        ensure!(
            command_line(pid).is_some_and(|s| service_command(&s, group)),
            "Service command changed or unavailable"
        );
    }
    backend::apply(pid, started, &delta)?;
    Ok(true)
}

struct Attempt {
    row: Status,
    settings: Settings,
    next: Option<Instant>,
    retry_secs: u64,
    checked_once: bool,
}

impl Attempt {
    fn record(&mut self, result: Result<bool>, now: Instant) {
        match result {
            Ok(changed) => {
                if changed {
                    self.row.outcome = "applied".into();
                } else if self.row.outcome != "applied" {
                    self.row.outcome = "already configured".into();
                }
                // Chromium and similar launchers can overwrite affinity during
                // startup. Verify once more, then respect later manual edits.
                self.next = (!self.checked_once).then_some(now + Duration::from_secs(5));
                self.checked_once = true;
                self.retry_secs = 2;
            }
            Err(err) => {
                self.row.outcome = format!("error: {err:#}");
                self.next = Some(now + Duration::from_secs(self.retry_secs));
                self.retry_secs = (self.retry_secs * 2).min(60);
            }
        }
    }
}

fn scan(config: &Config, tracked: &mut BTreeMap<u32, Attempt>) -> Result<Vec<Status>> {
    let found = matches(config)?;
    tracked.retain(|pid, _| found.contains_key(pid));
    for (pid, name) in found {
        let Some(settings) = config.active(&name) else {
            continue;
        };
        let started = backend::started(pid);
        let id = started.as_ref().copied().unwrap_or_default().to_string();
        let now = Instant::now();
        if tracked
            .get(&pid)
            .is_none_or(|a| a.row.name != name || a.row.started != id || a.settings != *settings)
        {
            // Cache skipped hosts by PID + FILETIME so only newly seen
            // service hosts require a read-only command query.
            let eligible = service_group(&name).is_none_or(|group| {
                started.is_ok() && command_line(pid).is_some_and(|s| service_command(&s, group))
            });
            tracked.insert(
                pid,
                Attempt {
                    row: Status {
                        pid,
                        started: id,
                        name: name.clone(),
                        outcome: String::new(),
                    },
                    settings: settings.clone(),
                    next: eligible.then_some(now),
                    retry_secs: 2,
                    checked_once: false,
                },
            );
        }
        let attempt = tracked.get_mut(&pid).expect("tracked PID");
        if attempt.next.is_some_and(|due| now >= due) {
            let result = started.and_then(|time| apply_if_needed(pid, time, &name, settings, load));
            attempt.record(result, now);
        }
    }
    Ok(tracked
        .values()
        .filter(|a| !a.row.outcome.is_empty())
        .map(|a| a.row.clone())
        .collect())
}

/// Start once per desktop process. Re-read the on-disk rules so the CLI can
/// update the worker while the desktop window is hidden.
pub fn start() {
    static START: Once = Once::new();
    START.call_once(|| {
        thread::spawn(|| {
            let mut tracked = BTreeMap::new();
            let mut previous = read::<Vec<Status>>("rule-status.json").ok();
            loop {
                // Invalid configuration must never leave the old rules running.
                let config = load().unwrap_or_default();
                if let Ok(rows) = scan(&config, &mut tracked)
                    && previous.as_ref() != Some(&rows)
                    && let Ok(json) = serde_json::to_vec_pretty(&rows)
                    && presets::store("rule-status.json", &json).is_ok()
                {
                    previous = Some(rows);
                }
                thread::sleep(Duration::from_secs(2));
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    #[test]
    fn scoped_host_only() {
        let key = validate_name("svchost.exe (ExampleGroup -p)").unwrap();
        let group = service_group(&key).unwrap();
        assert_eq!(group, "examplegroup");
        assert!(validate_name(SERVICE_HOST).is_err());
        assert!(validate_name("svchost.exe (* -p)").is_err());
        assert!(service_command("svchost.exe -k ExampleGroup -p", group));
        assert!(service_command(
            r#""svchost.exe" -k examplegroup -p"#,
            group
        ));
        for other in [
            "svchost.exe -k ExampleGroup",
            "svchost.exe -k ExampleGroup -p -s Demo",
            "svchost.exe -k AnotherGroup -p",
            "other.exe -k ExampleGroup -p",
        ] {
            assert!(!service_command(other, group));
        }
    }

    #[test]
    fn exact_names_only() {
        assert_eq!(validate_name("My App.EXE").unwrap(), "my app.exe");
        for bad in [
            "*.exe",
            "?",
            "game?.exe",
            ".exe",
            "game",
            "c:\\game.exe",
            "game.exe --all",
            " *",
        ] {
            assert!(validate_name(bad).is_err());
        }
        let mut cfg = Config::default();
        for name in ["Game.exe", "GAME.EXE"] {
            cfg.apps.insert(
                name.into(),
                Rule {
                    enabled: false,
                    settings: Settings::default(),
                },
            );
        }
        assert!(validate(&cfg).is_err());
        assert!(matches(&cfg).unwrap().is_empty());
    }

    #[test]
    fn bounded_retry_then_one_startup_recheck() {
        let now = Instant::now();
        let mut attempt = Attempt {
            row: Status {
                pid: 1,
                started: "10".into(),
                name: "app.exe".into(),
                outcome: String::new(),
            },
            settings: Settings::default(),
            next: None,
            retry_secs: 2,
            checked_once: false,
        };
        for delay in [2, 4, 8, 16, 32, 60, 60] {
            attempt.record(Err(anyhow::anyhow!("transient")), now);
            assert_eq!(attempt.next, Some(now + Duration::from_secs(delay)));
        }
        attempt.record(Ok(true), now);
        assert_eq!(attempt.next, Some(now + Duration::from_secs(5)));
        attempt.record(Ok(false), now);
        assert!(attempt.next.is_none());
        assert_eq!(attempt.row.outcome, "applied");
    }

    #[test]
    fn changes_only_verified_child_and_observes_disable() -> Result<()> {
        let mut child = Command::new("cmd.exe")
            .args(["/d", "/q"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        let pid = child.id();
        let started = backend::started(pid)?;
        assert!(command_line(pid).is_some_and(|s| s.contains("/q")));
        let name = "cmd.exe";
        let initial = backend::get(pid, started)?;
        let patch = Settings {
            boost: Some(!initial.boost.context("Missing priority boost")?),
            ..Default::default()
        };
        let config = Config {
            enabled: true,
            apps: BTreeMap::from([(
                name.into(),
                Rule {
                    enabled: true,
                    settings: patch.clone(),
                },
            )]),
        };
        let reload = || Ok(config.clone());
        assert_eq!(matches(&config)?.get(&pid).map(String::as_str), Some(name));
        assert!(apply_if_needed(pid, started + 1, name, &patch, reload).is_err());
        assert!(apply_if_needed(pid, started, "unrelated.exe", &patch, reload).is_err());
        assert!(apply_if_needed(pid, started, name, &patch, || Ok(Config::default())).is_err());
        assert_eq!(backend::get(pid, started)?.boost, initial.boost);
        assert!(apply_if_needed(pid, started, name, &patch, reload)?);
        assert!(!apply_if_needed(pid, started, name, &patch, reload)?);
        child.kill()?;
        child.wait()?;
        Ok(())
    }
}
