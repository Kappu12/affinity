use crate::Settings;
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, fs, path::PathBuf};
pub type Presets = BTreeMap<String, Settings>;
pub fn directory() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA unavailable")?)
            .join("Affinity"),
    )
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
