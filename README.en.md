# Prism Engine

[![crates.io](https://img.shields.io/crates/v/clash-prism-core.svg)](https://crates.io/crates/clash-prism-core)
[![License: Apache 2.0](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](https://opensource.org/licenses/Apache-2.0)
[![Rust](https://img.shields.io/badge/rust-1.91+-orange.svg)](https://www.rust-lang.org/)
[![CI](https://github.com/Juwan-Hwang/Clash-Prism-Engine/actions/workflows/ci.yml/badge.svg)](https://github.com/Juwan-Hwang/Clash-Prism-Engine/actions/workflows/ci.yml)

[简体中文](README.md) | English

Prism Engine is a configuration enhancement engine for mihomo / Clash, written in Rust. You describe the changes you want to make to a subscription config in one or more `.prism.yaml` files; Prism compiles them into a common Patch form, applies them to the config in a fixed order, and records what every step changed.

It is mainly used as a **library** embedded in GUI clients (for example [Zephyr](https://github.com/Juwan-Hwang/Zephyr)). A command-line tool, `prism-cli`, is provided for debugging and standalone use.

- Declarative: split rules, proxies, DNS and so on into separate files that don't overwrite each other
- Conditional: turn a file, or a single rule, on or off by platform, Wi-Fi, profile, core or time of day
- Traceable: every Patch records how many items it added, removed and changed and which file it came from; any rule can be traced back to the file that added it
- Extensible: JavaScript scripts (QuickJS sandbox) and plugins

## Contents

- [Installation](#installation)
- [Quick start (CLI)](#quick-start-cli)
- [DSL](#dsl)
- [Embedding in a GUI client](#embedding-in-a-gui-client)
- [Scripts](#scripts)
- [Plugins](#plugins)
- [Smart Selector](#smart-selector)
- [prism-cli reference](#prism-cli-reference)
- [Security](#security)
- [Crates](#crates)

## Installation

Libraries (crates.io; all crates are released together under one version):

```toml
[dependencies]
clash-prism-extension = "0.3"                                   # GUI integration layer; usually all you need
# clash-prism-extension = { version = "0.3", features = ["watcher"] }  # if you need file watching
```

Minimum supported Rust version: 1.91.

The `prism-cli` command-line tool and the `clash-prism-ext` scaffolding tool are not on crates.io (the `prism-cli` crate there is an unrelated project). Download them from [GitHub Releases](https://github.com/Juwan-Hwang/Clash-Prism-Engine/releases) or build from source:

```bash
cargo install --git https://github.com/Juwan-Hwang/Clash-Prism-Engine prism-cli
```

## Quick start (CLI)

With a mihomo `config.yaml` in the current directory, create `prism/10-rules.prism.yaml`:

```yaml
proxies:
  # keep only SS proxies
  $filter: "p.type == 'ss'"

rules:
  # company domains go direct, at the top
  $prepend:
    - DOMAIN-SUFFIX,company.com,DIRECT
```

Run:

```bash
prism-cli apply --config ./config.yaml --prism-dir ./prism --validate
```

`apply` reads `config.yaml`, runs every `.prism.yaml` under `prism/` (sorted by file name; `__after__` can change the order) and writes `config.yaml` back. With `--validate`, if the result has errors (for example the `$filter` above removed a proxy that a proxy group still references), the problems are printed and **nothing is written**:

```
  [error] [proxy-groups.Proxy] 引用不存在的代理/组: 「US 02」
error: 配置验证未通过
```

Running `apply` repeatedly is safe: `$prepend` / `$append` never insert the same item twice.

## DSL

### Operations

The top-level keys of a `.prism.yaml` are mihomo config fields (`proxies`, `rules`, `dns`, ...). Under each one, operations starting with `$` describe the change. Several operations on one field run in a fixed order:

`$filter` → `$remove` → `$transform` → `$default` → `$prepend` → `$append` → deep merge → `$override`

| Operation | Applies to | Syntax | Meaning |
|-----------|------------|--------|---------|
| deep merge | map | plain keys | merged recursively into the existing config; can be combined with `$default` |
| `$override` | any | `$override: <value>` | replaces the whole field; cannot be combined with other operations |
| `$default` | any | `$default: <value>` | written only if the field is **missing or null** (the whole field is the unit: an existing map is not filled key by key; empty lists and maps don't trigger it) |
| `$prepend` | list | `$prepend: [...]` | inserted at the front; an identical existing item is moved, not duplicated |
| `$append` | list | `$append: [...]` | appended at the end; items already present are not appended again |
| `$filter` | list | `$filter: "expr"` | keeps items for which the expression is true |
| `$remove` | list | `$remove: "expr"` | removes items for which the expression is true |
| `$transform` | list | `$transform: "expr"` | replaces each item with the expression's result |

In expressions `p` is the current item. Common JavaScript syntax works:

```yaml
proxies:
  $filter: "p.type === 'ss' && p.name.includes('US')"
  $remove: "p.name.startsWith('expired') || /trial/.test(p.name)"
  $transform: "({...p, name: '[US] ' + p.name})"
```

`$filter` / `$remove` may only use static proxy fields (`name`, `type`, `server`, `port`, ...). Runtime fields such as `delay` don't exist at compile time and are rejected.

These fields belong to the host and are never changed by a Patch: `external-controller`, `secret`, `mixed-port`, `external-ui`, `external-ui-url`, `api-secret`, `authentication`.

### Conditions: `__when__`

The whole file applies only when every condition holds (at most one `__when__` per file):

```yaml
__when__:
  platform: windows        # windows / macos / linux
  ssid: "Office-WiFi"      # the host must implement get_ssid()
  profile: "/^work-/"      # profile name, /.../ is a regex; the host must implement get_current_profile()
  core: mihomo             # the host must implement get_core_type(); defaults to mihomo
  time: "09:00-18:00"      # local time; ranges across midnight work (22:00-06:00)
  enabled: true            # false skips the whole file

rules:
  $prepend:
    - DOMAIN-SUFFIX,corp.example,DIRECT
```

A single rule can carry its own condition:

```yaml
rules:
  $prepend:
    - __when__: { ssid: "Office-WiFi" }
      __rule__: DOMAIN-SUFFIX,corp.example,DIRECT
    - DOMAIN-SUFFIX,always.example,DIRECT
```

Renaming a file to `xxx.prism.yaml.disabled` also disables it (this is what the GUI group toggle, `toggle_group`, does).

### Ordering: `__after__`

```yaml
__after__: 10-base     # run after 10-base.prism.yaml (a list is allowed)
```

### Variables: `__vars__`

```yaml
__vars__:
  target: DIRECT
rules:
  $prepend:
    - DOMAIN-SUFFIX,example.com,{{target}}
```

A variable with the same name from the host's `get_variables()` takes precedence over the file's value.

The full JSON Schema is in [prism-schema.json](prism-schema.json) and can be used for editor completion.

## Embedding in a GUI client

Implement `PrismHost` (4 required methods) and hand it to `PrismExtension`:

```rust
use clash_prism_extension::{ApplyOptions, ApplyStatus, PrismEvent, PrismExtension, PrismHost};
use std::path::PathBuf;

struct MyHost { /* ... */ }

impl PrismHost for MyHost {
    /// The config Prism applies Patches to
    fn read_running_config(&self) -> Result<String, String> { todo!() }
    /// Write the result and reload the core; report whether it was saved and reloaded
    fn apply_config(&self, config: &str) -> Result<ApplyStatus, String> { todo!() }
    /// The directory holding the .prism.yaml files
    fn get_prism_workspace(&self) -> Result<PathBuf, String> { todo!() }
    /// Compile results, watcher status and other events
    fn notify(&self, event: PrismEvent) {}

    // Optional, all have defaults:
    // fn validate_config(&self, config: &str) -> Result<bool, String>  // Ok(false) blocks the write; Err means validation couldn't run (e.g. no core installed) and is skipped
    // fn get_current_profile(&self) -> Option<String>                  // __when__.profile
    // fn get_ssid(&self) -> Option<String>                             // __when__.ssid
    // fn get_core_type(&self) -> Option<String>                        // __when__.core, default "mihomo"
    // fn get_variables(&self) -> HashMap<String, String>               // {{var}}
    // fn read_raw_profile / list_profiles / get_core_info / script_count / plugin_count
}

let ext = PrismExtension::new(MyHost { /* ... */ });
let result = ext.apply(ApplyOptions::default())?;
println!("{}", result.stats);
```

`PrismExtension` also provides `list_rules` (whether each rule was added by Prism and from which file), `is_prism_rule`, `preview_rules`, `toggle_group`, `get_trace` / `trace_report`, `get_stats`, `insert_rule`, and with the `watcher` feature `start_watching` / `stop_watching` / `is_watching` (recompiles only when a `.prism.yaml` changes).

About `read_running_config`: return the **base config before Prism** (for example the merged subscription) if you can. If you return the previous output instead, `$prepend` / `$append` still won't duplicate anything, but non-idempotent operations such as `$transform` will run again.

The scaffolding tool generates a Tauri 2 adapter template (a `PrismHost` implementation and 15 Tauri commands):

```bash
clash-prism-ext init --output src-tauri/src/prism
```

## Scripts

Scripts run in a QuickJS sandbox with no file, network or process access, and with memory, time, step and recursion-depth limits. There are two styles.

**`main(config)` style** (GUI overrides, `ScriptRuntime::execute_with_write`): modify and return `config`.

```javascript
function main(config) {
  config.rules.unshift('DOMAIN-SUFFIX,example.com,DIRECT');
  utils.proxies.remove(p => p.name.includes('expired'));
  return config;
}
```

**Direct style** (`prism-cli run`, plugins, `ScriptRuntime::execute`): change things through the API below; the result comes back as Patches.

```javascript
utils.rules.prepend('DOMAIN-SUFFIX,example.com,DIRECT');
config.set('log-level', 'info');
```

API:

```javascript
config.get(path?)                  // read (no argument returns the whole config)
config.set(path, value)            // write

utils.proxies.filter(pred)         // returns matching proxies (no change)
utils.proxies.remove(pred)         // removes proxies for which pred is true
utils.proxies.rename(regex, repl)  // renames; references in proxy groups are updated too
utils.proxies.sort(field, order?)  // order: 'asc' | 'desc'
utils.proxies.deduplicate(by?)
utils.proxies.groupBy(regex)       // returns { groupName: proxies[] }

utils.rules.prepend(...rules)      // arrays are accepted too
utils.rules.append(...rules)
utils.rules.insertAt(index, ...rules)
utils.rules.remove(pred)           // removes rules for which pred is true
utils.rules.deduplicate()

utils.groups.get(name)
utils.groups.create(group)
utils.groups.remove(name)
utils.groups.addProxy(group, ...names)
utils.groups.removeProxy(group, ...names)

utils.match(pattern, str)          // glob match
utils.includes(arr, item)
utils.now(); utils.random(min, max); utils.hash(str)

patch.add({ path, op, value })     // register a Patch by hand (op: prepend / append / override / default / merge)
store.get(key); store.set(key, value); store.delete(key); store.keys()
log.info(msg); log.warn(msg); log.error(msg)
env.platform; env.coreType; env.coreVersion; env.profileName
```

In the `main(config)` style, `utils.*` and direct edits to `config` work on the same data and can be mixed.

`eval`, every `Function` constructor, `Reflect` and `Proxy` are unavailable in the sandbox.

## Plugins

A plugin is a directory with a `manifest.json` and an entry script:

```json
{
  "id": "my-plugin",
  "name": "My Plugin",
  "version": "1.0.0",
  "type": "config",
  "permissions": ["config:read", "config:write"],
  "hooks": ["OnMerged"],
  "entry": "main.js",
  "min_engine_version": "0.3.0"
}
```

`clash-prism-plugin` provides `PluginLoader` (load, validate, run by hook) and cron scheduling. Hooks: `OnSubscribeFetch`, `OnSubscribeParsed`, `OnMerged`, `OnBeforeWrite`, `OnBeforeCoreStart`, `OnCoreStopped`, `OnAppReady`, `OnShutdown`, plus `OnSchedule(cron)`. The host decides when each hook fires. A plugin needs `config:read` to run at all; if a plugin without `config:write` changes the config, its result is rejected. A plugin whose `min_engine_version` is newer than the engine is refused.

## Smart Selector

`clash-prism-smart` is a standalone proxy-scoring library: EMA weighting (P90 latency, success rate, stability), time decay and adaptive test intervals. It makes no network requests itself; the host runs the latency tests and feeds the results into `NodeHistory`.

```rust
use clash_prism_smart::{SmartConfig, SmartScorer};

let cfg = SmartConfig::from_toml(&std::fs::read_to_string("smart.toml")?)?;
cfg.validate().map_err(|e| e.join("; "))?;

let group = &cfg.proxy_groups["auto"];
let candidates = group.candidates(&proxies)?;          // proxies selected by the group's filter
let scorer = SmartScorer::new();
let pick = scorer.select_with_tolerance(&histories, Some("current proxy"), group.tolerance);
```

See `SmartConfig::example_toml()` and [examples/smart-selector](examples/smart-selector) for a `smart.toml`.

## prism-cli reference

| Command | Description |
|---------|-------------|
| `apply [--config F] [--prism-dir D] [--validate] [--output human\|json\|ndjson] [--verbose] [--skip-disabled false]` | Compile and write the config back. `--verbose` prints every change; `--skip-disabled false` also compiles `.disabled` files |
| `check <FILE>` | Check DSL syntax only |
| `parse <FILE>` | Print the Patch IR and try it on an empty config |
| `run <SCRIPT> [CONFIG] [--out F]` | Run a script; with `--out`, apply its changes to CONFIG and write F. Exits non-zero if the script fails |
| `watch [DIR] [OUTPUT] [--reload-http URL] [--reload-secret S] [--reload-signal PID] [--debounce-ms N]` | Watch `.prism.yaml` files under DIR; when any changes, recompile all of them into OUTPUT (OUTPUT is read once at startup as the base config) and optionally tell the core to reload |
| `serve [--port 9097] [--bind 127.0.0.1] [--api-key K] [--allowed-origins O] [--no-watch] [--no-auth]` | HTTP API, see below |
| `plugin check <DIR>` / `plugin list [DIR]` / `plugin execute <ID> [DIR] [--config F] [--out F]` | Validate, list and run plugins |
| `status [--prism-dir D]` | List Patch files, whether `serve` is running, and where the API key file is |

With `--output json` / `ndjson`, stdout contains only JSON; event messages go to stderr.

### HTTP API (`prism-cli serve`)

Authentication is on by default: without `--api-key` / `PRISM_API_KEY`, a random key is generated at startup and written to `<prism-dir>/.prism-api-key`. Send `Authorization: Bearer <key>` with every request.

| Method | Path | Description |
|--------|------|-------------|
| GET | `/api/status` | Engine status |
| POST | `/api/apply` | Compile and apply |
| GET | `/api/rules` | Rules and where they came from |
| GET | `/api/rules/preview/{patch_id}` | Preview one Patch's rules |
| GET | `/api/rules/{index}/source` | Whether a rule was added by Prism |
| POST | `/api/groups/{group_id}/toggle` | Enable / disable a file |
| GET | `/api/trace/{patch_id}` | Execution trace |
| GET | `/api/stats` | Compile statistics |
| POST | `/api/watch/start`, `/api/watch/stop` | Turn file watching on or off |

## Security

| Area | Measures |
|------|----------|
| Script sandbox | No host I/O; eval, every Function constructor, Reflect and Proxy disabled at runtime; memory, timeout, step and recursion-depth limits |
| HTTP API | Authentication by default (constant-time comparison); cross-origin requests refused unless allowed with `--allowed-origins`; Host header checked on loopback binds against DNS rebinding; per-IP rate limit |
| Files | Path traversal checks; atomic writes (temp file + sync + rename) |
| Regex | DFA size limit against ReDoS |

See [SECURITY.md](SECURITY.md) for how to report a vulnerability.

## Crates

| Crate | Contents |
|-------|----------|
| [`clash-prism-core`](https://crates.io/crates/clash-prism-core) | Patch IR, executor, validator, target output, file watching |
| [`clash-prism-dsl`](https://crates.io/crates/clash-prism-dsl) | `.prism.yaml` parser and JSON Schema |
| [`clash-prism-script`](https://crates.io/crates/clash-prism-script) | QuickJS script runtime and API |
| [`clash-prism-plugin`](https://crates.io/crates/clash-prism-plugin) | Plugin loading, permissions, hooks, cron |
| [`clash-prism-smart`](https://crates.io/crates/clash-prism-smart) | Proxy scoring and test scheduling |
| [`clash-prism-extension`](https://crates.io/crates/clash-prism-extension) | GUI integration: `PrismHost`, `PrismExtension`, rule annotations |
| `prism-cli` | Command-line tool (GitHub Releases) |
| `clash-prism-ext` | Tauri adapter scaffolding (GitHub Releases) |

Design details: [Prism_Engine_Final_Architecture.md](Prism_Engine_Final_Architecture.md). Changes: [CHANGELOG.md](CHANGELOG.md). Contributing: [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Apache License 2.0, see [LICENSE](LICENSE).

## Acknowledgements

- [mihomo](https://github.com/MetaCubeX/mihomo)
- [QuickJS-NG](https://github.com/quickjs-ng/quickjs)
- [rquickjs](https://github.com/DelSkayn/rquickjs)
