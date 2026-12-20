# Affinity command line

Run `affinity.exe schema` for JSON command discovery or `affinity.exe set --help` for text help. No arguments or `gui` opens the sibling `affinity-ui.exe`. Use a subcommand in automation.

## Read first

```powershell
.\affinity.exe topology --pretty
.\affinity.exe list --filter example
.\affinity.exe list --pid 1234
.\affinity.exe show --pid 1234
.\affinity.exe threads --pid 1234
```

Replace the example IDs and timestamps below with values from the same observation. The list filter matches a case-insensitive substring in the name or path. CPU is a short sample in percent of the whole computer. Memory is the working set in bytes. Windows can hide details of protected processes. Treat a null creation time as an unknown identity.

## Preview, apply and restore

```powershell
$target = @('--pid', '1234', '--started', '134123456789012345')
.\affinity.exe set @target --affinity '0-3,5' --priority below-normal --dry-run
.\affinity.exe set @target --affinity '0-3,5' --priority below-normal --save-undo .\before.json
.\affinity.exe show @target
.\affinity.exe restore .\before.json --dry-run
.\affinity.exe restore .\before.json
```

Pass `--started` to protect against PID reuse since selection. It is a Windows creation time in FILETIME ticks, encoded as a decimal string to preserve precision. When omitted, the command targets the instance it finds at execution time. Thread identity works the same way with `--thread-started`.

A preview writes nothing. It cannot guarantee that Windows will grant write access or that a file path will be writable. A process change returns `before`, `requested` and `after`. The latter is null on preview. Windows applies settings individually, so read back the current state after any failure. A new undo file records previous values for the requested fields before changes begin. Existing files are never overwritten. Restore checks process identity and can replace intervening edits to these fields. Only restore trusted files.

## Process settings

| Option | Accepted values |
| --- | --- |
| `--affinity` or `--cores` | Hard CPU selector. Use `all` for every logical processor. |
| `--cpu-sets` | Preferred CPU selector, or `clear` to remove process defaults |
| `--priority` | `low`, `below-normal`, `normal`, `above-normal`, `high` |
| `--boost` | `on` or `off` for dynamic priority boosting |
| `--eco` | `on` or `off` for execution speed throttling |
| `--memory-priority` | 1 (very low) through 5 (normal) |
| `--io-priority` | `very-low`, `low`, `normal` |

Both CPU options use zero-based `topology.cpus[].index` values. Combine selectors with commas. Quote lists in PowerShell. Use individual indices, inclusive ranges, hexadecimal masks (`0xf` selects 0–3), `physical` for one logical CPU per core, `p` or `e` on hybrid CPUs, `largest-l3` for the largest reported L3 caches, or `core:0`, `group:0`, `numa:0` and `l3:0`. Use CPU Sets on computers with multiple processor groups. A thread affinity must fit in one group.

## Persistent rules

The desktop app checks for matching processes about every two seconds, including while minimized. It applies the settings, checks them again after startup, then leaves later manual changes alone. Failed attempts are retried. The CLI writes configuration to `%LOCALAPPDATA%\Affinity\rules.json`. To start the worker at sign-in, run `.\affinity.exe startup on`. Use `.\affinity.exe gui` to open the desktop app now.

```powershell
.\affinity.exe rules --pretty
.\affinity.exe rule-set example.exe --cpu-sets physical --priority below-normal --dry-run
.\affinity.exe rule-set example.exe --cpu-sets physical --priority below-normal
.\affinity.exe rules on
.\affinity.exe rule-toggle example.exe off
.\affinity.exe rule-toggle example.exe on
.\affinity.exe rule-delete example.exe --dry-run
.\affinity.exe rules off --dry-run
```

- Match an exact executable filename including `.exe`, ignoring case. Every matching instance can be affected, even if it runs from another folder. Paths and wildcards are invalid.
- `rule-set` takes the same settings as `set`. It replaces all saved settings for that filename and resolves CPU selectors to indices when saved. New rules default to enabled. Replacing a rule preserves its enabled state unless you supply `--enabled on` or `--enabled off`.
- `rules on` enables all individually enabled rules. The global switch starts off. Saving or toggling an individual rule leaves it unchanged. Disabling or deleting a rule stops future enforcement and leaves existing process settings in place.
- `rules` returns the global `enabled` flag, the `apps` map keyed by lowercase filename, and the worker's latest `status` snapshot. Each row contains `pid`, `started`, `name` and `outcome`. The snapshot can lag configuration changes or outlive the worker. If it cannot be read, `status` is null and `status_error` explains why. Use `show` to verify a live process.
- All rule changes accept `--dry-run`. Per-app commands return `before` and `requested` rule values. A null `requested` means deletion. Use `rules` to read back the saved configuration.

## Other operations

```powershell
.\affinity.exe thread-set @target --tid 5678 --thread-started 134123456789012350 --priority -1 --dry-run
.\affinity.exe action @target suspend --dry-run
.\affinity.exe presets
.\affinity.exe preset-save Background --priority below-normal --eco on
.\affinity.exe preset-apply Background @target --dry-run
.\affinity.exe preset-delete Background --dry-run
.\affinity.exe startup
.\affinity.exe startup on --dry-run
```

- `thread-set` accepts `--affinity` and relative `--priority` values −15, −2 through 2, or 15.
- `action` takes `suspend`, `resume` or `end`. Replace `--dry-run` with `--confirm` to act. Ending a process loses unsaved work.
- Saving a preset replaces any entry with the same name. Selectors resolve to concrete indices at save time. Presets apply once. `preset-apply` also accepts `--save-undo`.
- `startup on` starts the desktop app minimized at sign-in for the current user. Setup enables the elevated scheduled task by default for the installing administrator. Startup changes can trigger a UAC prompt. Portable builds use a regular per-user Run entry. Use `startup off` to disable the current installation�s startup.

## Output contract

Successful operations emit one JSON object on stdout, e.g. `{"ok":true,"data":[]}` for no matches. Use `--pretty` to indent output. `--json` is optional. Help and version are plain text. Exit 0 means success. On failure, read stderr as JSON. Exit 2 indicates argument parsing failed. Exit 1 indicates an unsuccessful operation, including invalid selectors and stale IDs. Inspect `error.code`, `error.message` and the optional Windows `error.os_code`.
