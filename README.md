# Affinity

Affinity is a Windows 11 x64 process manager built in Rust with GPUI. Choose which logical processors an application may use, set scheduling preferences, and inspect live CPU and memory usage. Everything can be controlled from the desktop app or a local JSON command line.

## Install or run portable

- **Setup EXE** — Run the installer for the current Windows user. It creates a Start menu shortcut and installs both executables under `%LOCALAPPDATA%\Programs\Affinity` by default. The desktop shortcut and startup at sign-in are optional. Remove it through Windows Settings → Apps → Installed apps.
- **Portable ZIP** — Extract the folder and open `affinity-ui.exe`. Keep `affinity.exe` next to it for command-line access. Choose a stable location before enabling startup. Disable startup before moving or deleting a portable copy.

Both packages contain the compiled application. You do not need Cargo, Rust, an account, a model, or a network connection to run it. These local builds are unsigned.

## Use the desktop

1. Filter by process name or PID. Ctrl-click to select several instances. Right-click a row to open its actions.
2. Choose **Affinity** for a hard limit or **CPU Sets** for a scheduler preference. Select individual processors, one thread per physical core, a cache group, or a supported hybrid core class. Hard limits take precedence over CPU Sets.
3. Review priority and click **Apply changes**. **Undo last** restores the last successful batch of process settings while those instances are still running. **Reload** reads the latest settings from Windows and discards pending edits.
4. Save a named preset to reuse the edited fields. When there are no edits, the preset captures affinity, CPU Sets and priority. Loading a preset lets you review it before applying it.

**CPU topology** groups logical processors by physical core and last-level cache. Cache sizes are shown when Windows reports them. **Advanced** includes EcoQoS, priority boost, memory and I/O priority, and individual thread controls when available. Thread changes and actions such as terminating a process cannot be undone through the process settings button.

## Startup and storage

Turn on **Settings → Start in the tray when I sign in**, or select the same option in Setup. The current user's Windows Run entry named `AffinityUI` launches `"…\affinity-ui.exe" --minimized` after sign-in. Left-click the blue infinity tray icon to show the window. Right-click it to exit. **Close to system tray** controls what the window close button does.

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

## License

Copyright 2026 Affinity Contributors.

Affinity is licensed under the [Apache License, Version 2.0](LICENSE).
