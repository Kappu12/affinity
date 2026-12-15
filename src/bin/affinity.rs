use std::process::{Command, ExitCode};

use anyhow::{Context, Result, bail};
use clap::{Args, CommandFactory, Parser, Subcommand, error::ErrorKind};
use serde_json::{Value, json};

#[derive(Parser)]
#[command(
    version,
    about = "Inspect and configure Windows CPU scheduling. No arguments opens the desktop app."
)]
struct Cli {
    /// Indent JSON responses for reading.
    #[arg(long, global = true)]
    pretty: bool,
    /// Request JSON explicitly (already the default).
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Operation,
}

fn argument_schema(arg: &clap::Arg) -> Value {
    let choices = arg
        .get_possible_values()
        .into_iter()
        .map(|v| v.get_name().to_owned())
        .collect::<Vec<_>>();
    json!({
        "name":arg.get_id().as_str(),
        "flag":arg.get_long().map(|name| format!("--{name}")),
        "required":arg.is_required_set(),
        "takes_value":arg.get_action().takes_values(),
        "choices":choices,
        "description":arg.get_help().map(ToString::to_string)
    })
}

fn schema() -> Value {
    let mut cli = Cli::command();
    cli.build();
    let mut commands = Vec::new();
    for cmd in cli.get_subcommands().filter(|cmd| cmd.get_name() != "help") {
        let arguments = cmd
            .get_arguments()
            .filter(|a| !matches!(a.get_id().as_str(), "help" | "version"))
            .map(argument_schema)
            .collect::<Vec<_>>();
        commands.push(json!({
            "command":cmd.get_name(),
            "description":cmd.get_about().map(ToString::to_string),
            "arguments":arguments
        }));
    }
    json!({
        "version":env!("CARGO_PKG_VERSION"),
        "commands":commands,
        "exit_codes":{"0":"success","1":"operation failed","2":"invalid arguments"}
    })
}

fn launch_gui() -> Result<Value> {
    let path = std::env::current_exe()?.with_file_name("affinity-ui.exe");
    let child = Command::new(&path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .with_context(|| format!("Cannot launch {}", path.display()))?;
    Ok(json!({"pid": child.id()}))
}

fn main() -> ExitCode {
    if std::env::args_os().len() == 1 {
        return report(launch_gui(), false);
    }
    match Cli::try_parse() {
        Ok(cli) => report(run(cli.command), cli.pretty),
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => {
            let _ = e.print();
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!(
                "{}",
                json!({"ok":false, "error":{"code":"invalid_arguments","message":e.to_string()}})
            );
            ExitCode::from(2)
        }
    }
}

fn report(result: Result<Value>, pretty: bool) -> ExitCode {
    match result {
        Ok(data) => {
            let response = json!({"ok":true, "data":data});
            if pretty {
                println!("{response:#}");
            } else {
                println!("{response}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            let os_code = e
                .downcast_ref::<std::io::Error>()
                .and_then(|e| e.raw_os_error());
            eprintln!(
                "{}",
                json!({"ok":false,"error":{"code":"operation_failed","message":format!("{e:#}"),"os_code":os_code}})
            );
            ExitCode::FAILURE
        }
    }
}

use affinity::{Settings, backend, platform, presets, rules};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Subcommand)]
enum Operation {
    /// Describe commands, arguments and response codes as JSON.
    #[command(visible_alias = "capabilities")]
    Schema,
    /// Open the desktop app.
    Gui,
    /// List running processes. CPU is sampled over a short interval.
    List {
        /// Match a substring of the executable name or path, ignoring case.
        #[arg(long)]
        filter: Option<String>,
        /// Return only this PID.
        #[arg(long)]
        pid: Option<u32>,
    },
    /// Read current process settings.
    Show(Target),
    /// List logical CPU indices, groups, cores, caches and CPU Set IDs.
    Topology,
    /// Change selected settings only.
    Set {
        #[command(flatten)]
        change: Change,
        #[command(flatten)]
        patch: Patch,
    },
    /// Reapply saved values to the original process instance.
    Restore {
        /// File created by --save-undo.
        file: PathBuf,
        #[command(flatten)]
        preview: Preview,
    },
    /// List threads of a process.
    Threads(Target),
    /// Change one thread's hard affinity or relative priority.
    ThreadSet {
        #[command(flatten)]
        target: Target,
        /// Thread ID from threads.
        #[arg(long)]
        tid: u32,
        /// Require this thread creation time in Windows FILETIME ticks.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        thread_started: Option<u64>,
        /// Logical CPU selector, as for set.
        #[arg(long, visible_alias = "cores")]
        affinity: Option<String>,
        /// Relative Windows priority (-15, -2 through 2, or 15).
        #[arg(long, allow_negative_numbers = true)]
        priority: Option<i32>,
        #[command(flatten)]
        preview: Preview,
    },
    /// End, suspend or resume a process. Requires --confirm unless previewing.
    Action {
        #[command(flatten)]
        target: Target,
        #[arg(value_parser=["end","suspend","resume"])]
        operation: String,
        /// Explicitly authorize this operation. Ending a process loses unsaved work.
        #[arg(long)]
        confirm: bool,
        #[command(flatten)]
        preview: Preview,
    },
    /// List saved settings by name.
    Presets,
    /// Save a named set of explicit settings.
    PresetSave {
        name: String,
        #[command(flatten)]
        patch: Patch,
        #[command(flatten)]
        preview: Preview,
    },
    /// Remove a named preset.
    PresetDelete {
        name: String,
        #[command(flatten)]
        preview: Preview,
    },
    /// Apply a preset once.
    PresetApply {
        name: String,
        #[command(flatten)]
        change: Change,
    },
    /// List persistent rules and worker status, or turn all rules on or off.
    Rules {
        /// Change the global switch. The desktop app must be running to apply rules.
        #[arg(value_parser = ["on","off"])]
        state: Option<String>,
        #[command(flatten)]
        preview: Preview,
    },
    /// Create or replace settings for an exact executable name. Leaves the global switch unchanged.
    RuleSet {
        /// Executable filename including .exe, without a path or wildcards.
        exe: String,
        /// Enable or disable this rule. Defaults to on for new rules and preserves existing state.
        #[arg(long, value_parser = ["on","off"])]
        enabled: Option<String>,
        #[command(flatten)]
        patch: Patch,
        #[command(flatten)]
        preview: Preview,
    },
    /// Enable or disable one saved rule without changing its settings.
    RuleToggle {
        /// Exact executable filename including .exe.
        exe: String,
        #[arg(value_parser = ["on","off"])]
        state: String,
        #[command(flatten)]
        preview: Preview,
    },
    /// Remove a persistent rule by exact executable name.
    RuleDelete {
        /// Exact executable filename including .exe.
        exe: String,
        #[command(flatten)]
        preview: Preview,
    },
    /// Inspect or change desktop app startup at sign-in.
    Startup {
        #[arg(value_parser=["on","off"])]
        state: Option<String>,
        #[command(flatten)]
        preview: Preview,
    },
}

#[derive(Args)]
struct Target {
    /// Windows process ID.
    #[arg(long)]
    pid: u32,
    /// Require this process creation time in Windows FILETIME ticks.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    started: Option<u64>,
}

#[derive(Args)]
struct Preview {
    /// Inspect the target and proposed change without writing anything.
    #[arg(long)]
    dry_run: bool,
}

#[derive(Args)]
struct Change {
    #[command(flatten)]
    target: Target,
    #[command(flatten)]
    preview: Preview,
    /// Write original values to a new file before applying.
    #[arg(long)]
    save_undo: Option<PathBuf>,
}

#[derive(Args)]
struct Patch {
    /// Hard affinity by logical index (0-3,5), mask (0xff), all, physical, p, e, group:N, core:N, largest-l3, l3:N or numa:N.
    #[arg(long, visible_alias = "cores")]
    affinity: Option<String>,
    /// Preferred CPUs by the same selectors, or clear to remove defaults.
    #[arg(long)]
    cpu_sets: Option<String>,
    /// Process priority class.
    #[arg(long,value_parser=["low","below-normal","normal","above-normal","high"])]
    priority: Option<String>,
    /// Dynamic priority boosting.
    #[arg(long,value_parser=["on","off"])]
    boost: Option<String>,
    /// Execution speed power throttling.
    #[arg(long,value_parser=["on","off"])]
    eco: Option<String>,
    /// Memory priority from 1 (very low) to 5 (normal).
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=5))]
    memory_priority: Option<u32>,
    /// I/O priority.
    #[arg(long,value_parser=["very-low","low","normal"])]
    io_priority: Option<String>,
}

impl Patch {
    fn resolve(self) -> Result<Settings> {
        let topology = if self.affinity.is_some() || self.cpu_sets.is_some() {
            platform::topology()?
        } else {
            Default::default()
        };
        let parse = |s: &str| platform::parse_cpus(s, &topology);
        let patch = Settings {
            affinity: self.affinity.as_deref().map(parse).transpose()?,
            cpu_sets: match self.cpu_sets.as_deref() {
                Some(s) if s.eq_ignore_ascii_case("clear") => Some(vec![]),
                selector => selector.map(parse).transpose()?,
            },
            priority: self.priority,
            boost: self.boost.map(|s| s == "on"),
            eco: self.eco.map(|s| s == "on"),
            memory_priority: self.memory_priority,
            io_priority: self.io_priority,
        };
        if patch == Settings::default() {
            bail!("Specify at least one setting")
        }
        Ok(patch)
    }
}

impl Target {
    fn pin(self) -> Result<(u32, u64)> {
        let started = backend::started(self.pid)?;
        if self.started.is_some_and(|expected| expected != started) {
            bail!("PID {} was reused. Refresh the selection.", self.pid);
        }
        Ok((self.pid, started))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Undo {
    pid: u32,
    started: String,
    settings: Settings,
}

fn apply(change: Change, patch: Settings) -> Result<Value> {
    if patch == Settings::default() {
        bail!("No settings to apply")
    }
    let (pid, started) = change.target.pin()?;
    backend::validate(&patch)?;
    let before = backend::get(pid, started)?;
    let dry_run = change.preview.dry_run;
    let undo = before.undo_for(&patch);
    if change.save_undo.is_some() && patch.undo_for(&undo) != patch {
        bail!("Some original values are unavailable. Cannot save undo.");
    }
    let after = if dry_run {
        None
    } else {
        if let Some(path) = &change.save_undo {
            let file = std::fs::File::create_new(path)
                .with_context(|| format!("Cannot create undo file {}", path.display()))?;
            serde_json::to_writer_pretty(
                &file,
                &Undo {
                    pid,
                    started: started.to_string(),
                    settings: undo,
                },
            )?;
            file.sync_all()?;
        }
        Some(backend::apply(pid, started, &patch)?)
    };
    Ok(
        json!({"pid":pid,"started":started.to_string(),"dry_run":dry_run,"before":before,"requested":patch,"after":after,"save_undo":change.save_undo}),
    )
}

fn save_rules(config: &rules::Config, preview: &Preview) -> Result<()> {
    if preview.dry_run {
        rules::validate(config)
    } else {
        rules::save(config)
    }
}

fn update_rule(
    exe: &str,
    preview: Preview,
    edit: impl FnOnce(Option<rules::Rule>) -> Result<Option<rules::Rule>>,
) -> Result<Value> {
    let name = rules::validate_name(exe)?;
    let mut config = rules::load()?;
    let before = config.apps.remove(&name);
    let requested = edit(before.clone())?;
    if let Some(rule) = requested {
        config.apps.insert(name.clone(), rule);
    }
    save_rules(&config, &preview)?;
    Ok(json!({
        "exe":name,
        "global_enabled":config.enabled,
        "before":before,
        "requested":config.apps.get(&name),
        "dry_run":preview.dry_run,
    }))
}

fn run(action: Operation) -> Result<Value> {
    match action {
        Operation::Schema => Ok(schema()),
        Operation::Gui => launch_gui(),
        Operation::List { filter, pid } => {
            let filter = filter.unwrap_or_default().to_lowercase();
            let mut monitor = backend::Monitor::new();
            monitor.list()?;
            std::thread::sleep(std::time::Duration::from_millis(150));
            let mut rows = monitor.list()?;
            rows.retain(|p| {
                pid.is_none_or(|id| id == p.pid)
                    && (filter.is_empty()
                        || p.name.to_lowercase().contains(&filter)
                        || p.path.to_lowercase().contains(&filter))
            });
            rows.sort_by_key(|p| p.pid);
            Ok(Value::Array(
                rows.into_iter()
                    .map(|p| {
                        let mut row = json!(p);
                        row["started"] = json!((p.started != 0).then(|| p.started.to_string()));
                        row
                    })
                    .collect(),
            ))
        }
        Operation::Topology => Ok(json!(platform::topology()?)),
        Operation::Show(target) => {
            let (pid, started) = target.pin()?;
            Ok(
                json!({"pid":pid,"started":started.to_string(),"settings":backend::get(pid,started)?}),
            )
        }
        Operation::Set { change, patch } => apply(change, patch.resolve()?),
        Operation::Restore { file, preview } => {
            let undo: Undo = serde_json::from_reader(
                std::fs::File::open(&file)
                    .with_context(|| format!("Cannot read {}", file.display()))?,
            )?;
            let target = Target {
                pid: undo.pid,
                started: Some(undo.started.parse()?),
            };
            apply(
                Change {
                    target,
                    preview,
                    save_undo: None,
                },
                undo.settings,
            )
        }
        Operation::Threads(target) => {
            let (pid, started) = target.pin()?;
            let threads = backend::threads(pid, started)?
                .into_iter()
                .map(|t| json!({"tid":t.tid,"started":t.started.to_string(),"priority":t.priority}))
                .collect::<Vec<_>>();
            Ok(json!({"pid":pid,"started":started.to_string(),"threads":threads}))
        }
        Operation::ThreadSet {
            target,
            tid,
            thread_started,
            affinity,
            priority,
            preview,
        } => {
            if priority.is_none() && affinity.is_none() {
                bail!("Specify --priority or --affinity")
            }
            let cpus = affinity
                .map(|s| platform::parse_cpus(&s, &platform::topology()?))
                .transpose()?;
            let (pid, started) = target.pin()?;
            backend::validate_thread(cpus.as_deref(), priority)?;
            let thread = backend::threads(pid, started)?
                .into_iter()
                .find(|t| t.tid == tid)
                .context("Thread does not belong to this process or is inaccessible")?;
            if thread.started == 0
                || thread_started.is_some_and(|expected| expected != thread.started)
            {
                bail!("Thread identity changed or unavailable. Refresh the selection.")
            }
            if !preview.dry_run {
                backend::thread_set(pid, started, tid, thread.started, cpus.clone(), priority)?;
            }
            Ok(
                json!({"pid":pid,"started":started.to_string(),"tid":tid,"thread_started":thread.started.to_string(),"affinity":cpus,"priority":priority,"dry_run":preview.dry_run}),
            )
        }
        Operation::Action {
            target,
            operation,
            confirm,
            preview,
        } => {
            if !confirm && !preview.dry_run {
                bail!("Use --confirm to authorize {operation}")
            }
            let (pid, started) = target.pin()?;
            if !preview.dry_run {
                backend::action(pid, started, &operation)?;
            }
            Ok(
                json!({"pid":pid,"started":started.to_string(),"operation":operation,"dry_run":preview.dry_run}),
            )
        }
        Operation::Presets => Ok(json!(presets::list()?)),
        Operation::PresetSave {
            name,
            patch,
            preview,
        } => {
            let settings = patch.resolve()?;
            backend::validate(&settings)?;
            if !preview.dry_run {
                presets::save(&name, &settings)?;
            }
            Ok(json!({"name":name,"settings":settings,"dry_run":preview.dry_run}))
        }
        Operation::PresetDelete { name, preview } => {
            if !presets::list()?.contains_key(&name) {
                bail!("Unknown preset {name}")
            }
            if !preview.dry_run {
                presets::delete(&name)?;
            }
            Ok(json!({"name":name,"dry_run":preview.dry_run}))
        }
        Operation::PresetApply { name, change } => {
            let settings = presets::list()?
                .remove(&name)
                .with_context(|| format!("Unknown preset {name}"))?;
            apply(change, settings)
        }
        Operation::Rules { state, preview } => {
            let mut config = rules::load()?;
            let requested = state.map(|s| s == "on");
            let original = config.enabled;
            if let Some(enabled) = requested {
                config.enabled = enabled;
                save_rules(&config, &preview)?;
            }
            let (status, status_error) = match rules::status() {
                Ok(snapshot) => (snapshot, None),
                Err(e) => (Value::Null, Some(format!("{e:#}"))),
            };
            Ok(json!({
                "enabled":if preview.dry_run {original} else {config.enabled},
                "apps":config.apps,
                "status":status,"status_error":status_error,
                "requested":requested,
                "dry_run":preview.dry_run,
            }))
        }
        Operation::RuleSet {
            exe,
            enabled,
            patch,
            preview,
        } => update_rule(&exe, preview, |old| {
            let settings = patch.resolve()?;
            backend::validate(&settings)?;
            let enabled = enabled.map_or_else(|| old.is_none_or(|r| r.enabled), |s| s == "on");
            Ok(Some(rules::Rule { enabled, settings }))
        }),
        Operation::RuleToggle {
            exe,
            state,
            preview,
        } => update_rule(&exe, preview, |old| {
            let mut rule = old.with_context(|| format!("Unknown rule for {exe}"))?;
            rule.enabled = state == "on";
            Ok(Some(rule))
        }),
        Operation::RuleDelete { exe, preview } => update_rule(&exe, preview, |old| {
            old.with_context(|| format!("Unknown rule for {exe}"))?;
            Ok(None)
        }),
        Operation::Startup { state, preview } => {
            let requested = state.map(|s| s == "on");
            if let Some(enabled) = requested
                && !preview.dry_run
            {
                platform::set_startup(enabled)?;
            }
            Ok(
                json!({"enabled":platform::startup()?,"requested":requested,"dry_run":preview.dry_run}),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    #[test]
    fn schema_lists_commands_and_possible_values() {
        Cli::command().debug_assert();
        let data = schema();
        let commands = data["commands"].as_array().unwrap();
        let set = commands.iter().find(|c| c["command"] == "set").unwrap();
        let args = set["arguments"].as_array().unwrap();
        assert!(
            args.iter()
                .any(|a| a["flag"] == "--dry-run" && a["takes_value"] == false)
        );
        assert!(
            args.iter()
                .any(|a| a["flag"] == "--priority" && a["choices"][0] == "low")
        );
    }

    fn execute(args: &[&str]) -> Result<Value> {
        run(Cli::try_parse_from(std::iter::once("affinity").chain(args.iter().copied()))?.command)
    }

    #[test]
    fn reject_invalid_changes_before_access() {
        assert!(
            execute(&["set", "--pid", "0"])
                .unwrap_err()
                .to_string()
                .contains("setting")
        );
        assert!(
            execute(&["action", "--pid", "0", "end"])
                .unwrap_err()
                .to_string()
                .contains("--confirm")
        );
        assert!(
            Cli::try_parse_from(["affinity", "set", "--pid", "3", "--memory-priority", "6"])
                .is_err()
        );
        assert!(Cli::try_parse_from(["affinity", "set", "--pid", "3", "--started", "0"]).is_err());
        assert!(
            Cli::try_parse_from([
                "affinity",
                "thread-set",
                "--pid",
                "3",
                "--tid",
                "2",
                "--priority",
                "-2"
            ])
            .is_ok()
        );
    }

    #[test]
    fn preview_preserves_unrequested_settings() -> Result<()> {
        let data = execute(&[
            "preset-save",
            "preview",
            "--dry-run",
            "--cpu-sets",
            "clear",
            "--boost",
            "off",
        ])?;
        assert_eq!(data["settings"]["cpu_sets"], json!([]));
        assert_eq!(data["settings"]["boost"], false);
        assert!(data["settings"]["affinity"].is_null());
        Ok(())
    }

    #[test]
    fn rule_lifecycle() -> Result<()> {
        // Isolate configuration in a child test process, avoiding shared environment changes.
        const MARKER: &str = "AFFINITY_RULES_TEST_PID";
        if let Ok(parent) = std::env::var(MARKER) {
            let path = std::env::temp_dir()
                .join(format!("affinity-rules-test-{}", parent.parse::<u32>()?));
            assert_eq!(presets::directory()?, path.join("Affinity"));
            assert!(!presets::directory()?.exists());
            assert!(execute(&["rule-set", "*.exe", "--priority", "normal"]).is_err());
            let mut args = vec!["rule-set", "Demo.EXE", "--priority", "normal", "--dry-run"];
            let preview = execute(&args)?;
            assert_eq!(preview["exe"], "demo.exe");
            assert_eq!(preview["requested"]["enabled"], true);
            assert!(!presets::directory()?.join("rules.json").exists());
            args.pop();
            assert_eq!(execute(&args)?["global_enabled"], false);
            execute(&["rule-toggle", "demo.exe", "off"])?;
            let replaced = execute(&["rule-set", "demo.exe", "--eco", "on"])?;
            assert_eq!(replaced["requested"]["enabled"], false);
            assert!(replaced["requested"]["settings"]["priority"].is_null());
            assert_eq!(execute(&["rules", "on", "--dry-run"])?["enabled"], false);
            assert_eq!(execute(&["rules", "on"])?["enabled"], true);
            execute(&["rule-delete", "demo.exe", "--dry-run"])?;
            assert_eq!(
                execute(&["rules"])?["apps"]["demo.exe"]["settings"]["eco"],
                true
            );
            execute(&["rule-delete", "DEMO.exe"])?;
            assert_eq!(execute(&["rules"])?["apps"], json!({}));
            return Ok(());
        }
        let pid = std::process::id().to_string();
        let path = std::env::temp_dir().join(format!("affinity-rules-test-{pid}"));
        std::fs::create_dir(&path)?;
        let result = Command::new(std::env::current_exe()?)
            .args(["--exact", "tests::rule_lifecycle"])
            .env("LOCALAPPDATA", &path)
            .env(MARKER, pid)
            .output()?;
        std::fs::remove_dir_all(path)?;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
        Ok(())
    }

    #[test]
    fn round_trip_disposable_process() -> Result<()> {
        // With stdin kept open the child waits for input. Dropping it closes the pipe.
        let mut child = Command::new("cmd.exe")
            .args(["/d", "/q"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let pid = child.id().to_string();
        let initial = execute(&["show", "--pid", &pid])?;
        let stamp = initial["started"].as_str().unwrap();
        let path = std::env::temp_dir().join(format!("affinity-test-{pid}-{stamp}.json"));
        let file = path.to_str().context("Non-UTF8 test path")?;
        let next = if initial["settings"]["priority"] == "below-normal" {
            "normal"
        } else {
            "below-normal"
        };
        let args = [
            "set",
            "--pid",
            &pid,
            "--started",
            stamp,
            "--priority",
            next,
            "--save-undo",
            file,
            "--dry-run",
        ];
        let preview = execute(&args)?;
        assert!(preview["after"].is_null());
        assert!(!path.exists());
        assert!(execute(&["show", "--pid", &pid, "--started", "1"]).is_err());
        let applied = execute(&args[..args.len() - 1])?;
        assert_eq!(applied["after"]["priority"], next);
        assert!(execute(&args[..args.len() - 1]).is_err());
        let restored = execute(&["restore", file])?;
        assert_eq!(
            restored["after"]["priority"],
            initial["settings"]["priority"]
        );
        std::fs::remove_file(path)?;
        child.kill()?;
        child.wait()?;
        Ok(())
    }
}
