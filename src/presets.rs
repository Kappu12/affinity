use crate::Settings;
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, fs, path::PathBuf};
pub type Presets = BTreeMap<String, Settings>;
pub fn directory() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("LOCALAPPDATA").filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(path).join("Affinity"));
    }
    // A scheduled task may start with a minimal environment at sign-in.
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Shell::{CSIDL_LOCAL_APPDATA, SHGetFolderPathW};
    let mut buffer = [0u16; 260];
    let hr = unsafe {
        SHGetFolderPathW(
            std::ptr::null_mut(),
            CSIDL_LOCAL_APPDATA as i32,
            std::ptr::null_mut(),
            0,
            buffer.as_mut_ptr(),
        )
    };
    ensure!(
        hr == 0 && buffer[0] != 0,
        "Local AppData unavailable ({hr:#x})"
    );
    let end = buffer
        .iter()
        .position(|&n| n == 0)
        .context("Invalid Local AppData path")?;
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer[..end])).join("Affinity"))
}
pub fn list() -> Result<Presets> {
    match fs::read(directory()?.join("presets.json")) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Presets::new()),
        Err(e) => Err(e.into()),
    }
}
pub fn store(file: &str, bytes: &[u8]) -> Result<()> {
    ensure!(
        matches!(
            file,
            "presets.json" | "preferences.json" | "rules.json" | "rule-status.json"
        ),
        "Invalid file"
    );
    let dir = directory()?;
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!("{file}.{}.tmp", std::process::id()));
    fs::write(&tmp, bytes)?;
    fs::rename(tmp, dir.join(file))?;
    Ok(())
}
pub fn save(name: &str, settings: &Settings) -> Result<()> {
    ensure!(
        !name.trim().is_empty() && name.len() <= 128 && !name.chars().any(char::is_control),
        "Enter a preset name (1–128 bytes)"
    );
    ensure!(settings != &Settings::default(), "No settings selected");
    let mut p = list()?;
    p.insert(name.into(), settings.clone());
    store("presets.json", &serde_json::to_vec_pretty(&p)?)
}
pub fn delete(name: &str) -> Result<()> {
    let mut p = list()?;
    p.remove(name).context("Preset not found")?;
    store("presets.json", &serde_json::to_vec_pretty(&p)?)
}
