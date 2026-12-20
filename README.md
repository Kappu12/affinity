# Affinity

Affinity is a lightweight Windows utility for manually setting CPU affinity, CPU Sets, and process priority. **A free, open-source alternative to Process Lasso.**

[Download the installer](https://github.com/Kappu12/affinity/releases/latest/download/Affinity-Setup.exe) · [Portable ZIP](https://github.com/Kappu12/affinity/releases/latest/download/Affinity-Portable.zip) · [Release notes](https://github.com/Kappu12/affinity/releases/latest)

Windows 11 x64 · Rust and GPUI · Apache 2.0

| Feature | What you can do |
| --- | --- |
| Process list | Search by name or PID, sort by CPU or memory use, and select multiple processes. |
| CPU affinity and CPU Sets | Limit where a process can run or tell Windows which cores to prefer. |
| CPU topology | See live per-core usage, SMT siblings, performance and efficiency cores, and shared cache groups. |
| Priorities and efficiency | Set CPU, memory and I/O priorities, dynamic boosting, and EcoQoS. |
| Threads and process actions | Adjust a thread’s affinity or priority, open a file location, suspend, resume, or end a process. |
| Presets and undo | Save settings for reuse, preview edits, and undo the last batch of process changes. |
| Launch rules | Apply saved settings when matching apps start. Turn rules on or off individually or together. |
| Desktop preferences | Start in the tray at sign-in, choose a light or dark theme, and adjust the refresh interval. |
| [CLI for scripts and agents](CLI.md) | Discover commands, read JSON results, preview changes, and restore settings from a saved file. |

## Install or run portable

- **Setup EXE** � Run Setup from your Windows administrator account. It installs both executables under %ProgramFiles%\Affinity and offers a desktop shortcut. Elevated sign-in startup is selected by default. If upgrading from a per-user installation, remove the old version through Windows Settings first. Your presets and rules are retained.
- **Portable ZIP** — Extract the folder and open `affinity-ui.exe`. Keep `affinity.exe` next to it for command-line access. Choose a stable location before enabling startup. Disable startup before moving or deleting a portable copy.

Both packages contain the compiled application. You do not need Cargo, Rust, an account, a model, or a network connection to run it. These local builds are unsigned.

## Use the desktop

1. Filter by process name or PID. Ctrl-click to select several instances. Right-click a row to open its actions.
2. Choose **Affinity** for a hard limit or **CPU Sets** for a scheduler preference. Select individual processors, one thread per physical core, a cache group, or a supported hybrid core class. Hard limits take precedence over CPU Sets.
3. Review priority and click **Apply changes**. **Undo last** restores the last successful batch of process settings while those instances are still running. **Reload** reads the latest settings from Windows and discards pending edits.
4. Save a named preset to reuse the edited fields. When there are no edits, the preset captures affinity, CPU Sets and priority. Loading a preset lets you review it before applying it.

**CPU topology** groups logical processors by physical core and last-level cache. Cache sizes are shown when Windows reports them. **Advanced** includes EcoQoS, priority boost, memory and I/O priority, and individual thread controls when available. Thread changes and actions such as terminating a process cannot be undone through the process settings button.

## Startup and storage

Setup registers a Task Scheduler job for the installing account. It opens Affinity minimized with administrator rights at sign-in without a timer. Windows can retry a failed launch three times at one-minute intervals. Exiting from the tray stops the worker until you open it again or sign in. Windows can still deny access to protected processes.

Use **Settings** or the CLI to toggle startup. Windows may ask for administrator approval. Portable copies use the current user's Run entry with standard permissions. Left-click the blue infinity tray icon to show the window. Right-click it to exit. **Close to system tray** controls what the window close button does.

Startup opens Affinity and runs any enabled launch rules. Presets remain manual. No service is installed. Closing Affinity leaves the current process settings in place until another change or process exit. Presets and preferences are stored in `%LOCALAPPDATA%\Affinity` and retained on uninstall. Uninstall removes startup if it still points to this installation.

## Launch rules

Select a process, edit the settings, and choose **Save launch rule**. The Rules page has a global switch and per-app switches. When enabled, the worker checks for new instances every two seconds, even in the tray. It checks settings again after launch and retries failures. Pause stops the live table refresh only. Disabling rules stops future changes and leaves applied settings in place.

Rules are stored in %LOCALAPPDATA%\Affinity\rules.json. They match exact executable names across folders. Shared Windows service hosts require an explicit service group. A bare host name is rejected. Affinity skips inaccessible or critical targets when Windows prevents the requested change. The Rules page shows the latest worker results. Keep the desktop app running for future launches.

## CLI and agents

Open PowerShell in the installation or extracted folder. Agents can use the full path to `affinity.exe` from any working directory.

```powershell
.\affinity.exe schema
.\affinity.exe list --filter example
.\affinity.exe topology --pretty
.\affinity.exe startup
```

[CLI.md](CLI.md) documents the JSON contract, process creation timestamps, preview mode, saved undo files, selectors, presets and startup commands. The CLI works even when the desktop app is closed. It uses the caller's Windows permissions.

## Limits

- Protected processes may reject inspection or changes. Multi-group machines support CPU Sets for process-wide placement. Hard process affinity is only enabled on a single processor group.
- Windows applies settings individually. If a batch fails, reload to check which changes took effect. Process-wide undo does not reconstruct individual thread overrides.
- High priority can affect system responsiveness. Ending a process can lose unsaved work. EcoQoS off explicitly disables execution-speed throttling.

## Build from source

Use Windows x64, rustup, Visual Studio C++ Build Tools, and a Windows SDK. The repo pins the Rust toolchain. The installer uses Inno Setup. The release script downloads its build tools into `target` and checks their SHA-256 hash.

```powershell
cargo build --locked --release
cargo run --locked --release --bin affinity-ui
cargo test --locked --release --all-targets
cargo build --locked --release --no-default-features --bin affinity
pwsh -File packaging/release.ps1
```

The two EXEs are under `target\release`. Setup, the portable ZIP and checksums are generated under `target\package`. CLI-only builds omit GPUI and require the sibling UI executable for GUI launch and startup registration.

## Publishing a release

Push a new tag like `v0.2.0` that matches the version in `Cargo.toml`. A Linux job validates the version before the Windows runner starts. The Windows job checks out that exact commit, reuses cached Rust dependencies, runs tests and Clippy, and publishes two downloads directly to GitHub Releases. SHA-256 checksums appear in the release notes. Ordinary pushes and pull requests do not start a build.

## License

Copyright 2026 Affinity Contributors.

Affinity is licensed under the [Apache License, Version 2.0](LICENSE).
