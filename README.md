# Prism Engine (棱镜引擎)

[![crates.io](https://img.shields.io/crates/v/clash-prism-core.svg)](https://crates.io/crates/clash-prism-core)
[![License: Apache 2.0](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](https://opensource.org/licenses/Apache-2.0)
[![Rust](https://img.shields.io/badge/rust-1.91+-orange.svg)](https://www.rust-lang.org/)
[![CI](https://github.com/Juwan-Hwang/Clash-Prism-Engine/actions/workflows/ci.yml/badge.svg)](https://github.com/Juwan-Hwang/Clash-Prism-Engine/actions/workflows/ci.yml)

简体中文 | [English](README.en.md)

Prism Engine 是一个用 Rust 编写的 mihomo / Clash 配置增强引擎。你用若干个 `.prism.yaml` 文件声明“想对订阅配置做哪些修改”，Prism 把它们编译成统一的 Patch，按固定顺序作用到配置上，并记录每一步改了什么。

它主要作为**库**嵌入 GUI 客户端（例如 [Zephyr](https://github.com/Juwan-Hwang/Zephyr)），同时提供一个命令行工具 `prism-cli` 用于调试和独立使用。

- 声明式：规则、节点、DNS 等按模块拆成多个文件，互不覆盖
- 条件生效：按平台、WiFi、Profile、内核、时间段启用或停用某个文件，或其中某一条规则
- 可追溯：每个 Patch 的增删改数量和来源文件都有记录，规则可以反查是哪个文件加的
- 可扩展：JavaScript 脚本（QuickJS 沙箱）和插件

## 目录

- [安装](#安装)
- [快速上手（命令行）](#快速上手命令行)
- [DSL](#dsl)
- [嵌入 GUI 客户端](#嵌入-gui-客户端)
- [脚本](#脚本)
- [插件](#插件)
- [Smart Selector](#smart-selector)
- [prism-cli 参考](#prism-cli-参考)
- [安全](#安全)
- [Crate 一览](#crate-一览)

## 安装

库（crates.io，所有 crate 同版本发布）：

```toml
[dependencies]
clash-prism-extension = "0.3"                                   # GUI 接入层，通常只需要这一个
# clash-prism-extension = { version = "0.3", features = ["watcher"] }  # 需要文件监听时
```

最低 Rust 版本 1.91。

命令行工具 `prism-cli` 和脚手架 `clash-prism-ext` 不在 crates.io 上（crates.io 上同名的 `prism-cli` 是另一个项目），请从 [GitHub Releases](https://github.com/Juwan-Hwang/Clash-Prism-Engine/releases) 下载，或从源码构建：

```bash
cargo install --git https://github.com/Juwan-Hwang/Clash-Prism-Engine prism-cli
```

## 快速上手（命令行）

假设当前目录有 mihomo 的 `config.yaml`，新建 `prism/10-rules.prism.yaml`：

```yaml
proxies:
  # 只保留 SS 节点
  $filter: "p.type == 'ss'"

rules:
  # 公司域名直连，放在最前面
  $prepend:
    - DOMAIN-SUFFIX,company.com,DIRECT
```

执行：

```bash
prism-cli apply --config ./config.yaml --prism-dir ./prism --validate
```

`apply` 读取 `config.yaml`，依次执行 `prism/` 下所有 `.prism.yaml`（按文件名排序，`__after__` 可调整），写回 `config.yaml`。加上 `--validate` 时，如果结果配置有错误（例如上面的 `$filter` 删掉了某个代理组仍在引用的节点），会报出具体问题并且**不写入**：

```
  [error] [proxy-groups.Proxy] 引用不存在的代理/组: 「US 02」
error: 配置验证未通过
```

多次执行 `apply` 是安全的：`$prepend` / `$append` 不会把同一条目重复插入。

## DSL

### 操作

一个 `.prism.yaml` 的顶层键是 mihomo 配置字段（`proxies`、`rules`、`dns` ……），值里用 `$` 开头的操作描述修改。同一字段下的多个操作按固定顺序执行：

`$filter` → `$remove` → `$transform` → `$default` → `$prepend` → `$append` → 深度合并 → `$override`

| 操作 | 作用于 | 写法 | 说明 |
|------|--------|------|------|
| 深度合并 | 字典 | 普通键 | 递归合并进现有配置，可与 `$default` 写在一起 |
| `$override` | 任意 | `$override: <值>` | 整体替换该字段；不能与其它操作混用 |
| `$default` | 任意 | `$default: <值>` | 仅当该字段**不存在或为 null** 时写入（以整个字段为单位，已存在的字典不会逐项补缺；空数组、空字典不触发） |
| `$prepend` | 数组 | `$prepend: [...]` | 插到最前面；已存在的相同条目会被移到前面，不会重复 |
| `$append` | 数组 | `$append: [...]` | 追加到末尾；已存在的相同条目不再追加 |
| `$filter` | 数组 | `$filter: "表达式"` | 保留表达式为真的元素 |
| `$remove` | 数组 | `$remove: "表达式"` | 删除表达式为真的元素 |
| `$transform` | 数组 | `$transform: "表达式"` | 把每个元素替换为表达式的结果 |

表达式中 `p` 代表当前元素，支持常见 JavaScript 写法：

```yaml
proxies:
  $filter: "p.type === 'ss' && p.name.includes('US')"
  $remove: "p.name.startsWith('过期') || /试用/.test(p.name)"
  $transform: "({...p, name: '[US] ' + p.name})"
```

`$filter` / `$remove` 只能使用节点的静态字段（`name`、`type`、`server`、`port` 等）；`delay` 这类运行时字段在编译期不存在，会直接报错。

以下字段由宿主管理，Patch 不会修改它们：`external-controller`、`secret`、`mixed-port`、`external-ui`、`external-ui-url`、`api-secret`、`authentication`。

### 条件：`__when__`

整个文件只在条件满足时生效（一个文件最多一个 `__when__`）：

```yaml
__when__:
  platform: windows        # windows / macos / linux
  ssid: "Office-WiFi"      # 需要宿主实现 get_ssid()
  profile: "/^work-/"      # Profile 名，/.../ 为正则；需要宿主实现 get_current_profile()
  core: mihomo             # 需要宿主实现 get_core_type()，默认 mihomo
  time: "09:00-18:00"      # 本地时间，支持跨午夜（如 22:00-06:00）
  enabled: true            # false 时整个文件不执行

rules:
  $prepend:
    - DOMAIN-SUFFIX,corp.example,DIRECT
```

单条规则也可以带条件：

```yaml
rules:
  $prepend:
    - __when__: { ssid: "Office-WiFi" }
      __rule__: DOMAIN-SUFFIX,corp.example,DIRECT
    - DOMAIN-SUFFIX,always.example,DIRECT
```

把文件重命名为 `xxx.prism.yaml.disabled` 也能停用它（GUI 的分组开关 `toggle_group` 就是这么做的）。

### 依赖顺序：`__after__`

```yaml
__after__: 10-base     # 在 10-base.prism.yaml 之后执行（可写列表）
```

### 变量：`__vars__`

```yaml
__vars__:
  target: DIRECT
rules:
  $prepend:
    - DOMAIN-SUFFIX,example.com,{{target}}
```

宿主通过 `get_variables()` 提供的同名变量优先于文件里的值。

完整的 JSON Schema 见 [prism-schema.json](prism-schema.json)，可用于编辑器补全。

## 嵌入 GUI 客户端

实现 `PrismHost`（4 个必需方法），交给 `PrismExtension`：

```rust
use clash_prism_extension::{ApplyOptions, ApplyStatus, PrismEvent, PrismExtension, PrismHost};
use std::path::PathBuf;

struct MyHost { /* ... */ }

impl PrismHost for MyHost {
    /// Prism 在此配置的基础上执行 Patch
    fn read_running_config(&self) -> Result<String, String> { todo!() }
    /// 写入编译结果并让内核重载；返回是否保存、是否热重载成功
    fn apply_config(&self, config: &str) -> Result<ApplyStatus, String> { todo!() }
    /// 存放 .prism.yaml 的目录
    fn get_prism_workspace(&self) -> Result<PathBuf, String> { todo!() }
    /// 编译结果、监听状态等事件
    fn notify(&self, event: PrismEvent) {}

    // 以下可选，均有默认实现：
    // fn validate_config(&self, config: &str) -> Result<bool, String>  // Ok(false) 时不写入；Err 表示无法验证（如内核未安装），跳过验证
    // fn get_current_profile(&self) -> Option<String>                  // __when__.profile
    // fn get_ssid(&self) -> Option<String>                             // __when__.ssid
    // fn get_core_type(&self) -> Option<String>                        // __when__.core，默认 "mihomo"
    // fn get_variables(&self) -> HashMap<String, String>               // {{var}}
    // fn read_raw_profile / list_profiles / get_core_info / script_count / plugin_count
}

let ext = PrismExtension::new(MyHost { /* ... */ });
let result = ext.apply(ApplyOptions::default())?;
println!("{}", result.stats);
```

`PrismExtension` 还提供：`list_rules`（每条规则是否由 Prism 添加、来自哪个文件）、`is_prism_rule`、`preview_rules`、`toggle_group`、`get_trace` / `trace_report`、`get_stats`、`insert_rule`，以及启用 `watcher` feature 后的 `start_watching` / `stop_watching` / `is_watching`（只在 `.prism.yaml` 变化时重新编译）。

关于 `read_running_config`：建议返回**未经 Prism 处理的基础配置**（例如订阅原文合并后的结果）。如果返回的是上一次的输出，`$prepend` / `$append` 不会重复插入，但 `$transform` 这类非幂等操作会被再执行一次。

脚手架会生成一份 Tauri 2 适配模板（`PrismHost` 实现 + 15 个 Tauri Command）：

```bash
clash-prism-ext init --output src-tauri/src/prism
```

## 脚本

脚本运行在 QuickJS 沙箱里，没有文件、网络、进程访问能力，有内存、时间、步数和递归深度限制。有两种写法。

**`main(config)` 写法**（GUI 覆写、`ScriptRuntime::execute_with_write`）：直接修改并返回 `config`。

```javascript
function main(config) {
  config.rules.unshift('DOMAIN-SUFFIX,example.com,DIRECT');
  utils.proxies.remove(p => p.name.includes('过期'));
  return config;
}
```

**直接执行写法**（`prism-cli run`、插件、`ScriptRuntime::execute`）：通过下面的 API 修改，结果作为 Patch 返回。

```javascript
utils.rules.prepend('DOMAIN-SUFFIX,example.com,DIRECT');
config.set('log-level', 'info');
```

可用 API：

```javascript
config.get(path?)                  // 读取（不传参数返回整个配置）
config.set(path, value)            // 修改

utils.proxies.filter(pred)         // 返回符合条件的节点（不修改）
utils.proxies.remove(pred)         // 删除 pred 为真的节点
utils.proxies.rename(regex, repl)  // 重命名，代理组里的引用同步更新
utils.proxies.sort(field, order?)  // order: 'asc' | 'desc'
utils.proxies.deduplicate(by?)     // 去重
utils.proxies.groupBy(regex)       // 按正则分组，返回 { 组名: 节点[] }

utils.rules.prepend(...rules)      // 也接受数组
utils.rules.append(...rules)
utils.rules.insertAt(index, ...rules)
utils.rules.remove(pred)           // 删除 pred 为真的规则
utils.rules.deduplicate()

utils.groups.get(name)
utils.groups.create(group)
utils.groups.remove(name)
utils.groups.addProxy(group, ...names)
utils.groups.removeProxy(group, ...names)

utils.match(pattern, str)          // glob 匹配
utils.includes(arr, item)
utils.now(); utils.random(min, max); utils.hash(str)

patch.add({ path, op, value })     // 手动注册 Patch（op: prepend / append / override / default / merge）
store.get(key); store.set(key, value); store.delete(key); store.keys()
log.info(msg); log.warn(msg); log.error(msg)
env.platform; env.coreType; env.coreVersion; env.profileName
```

在 `main(config)` 写法里，`utils.*` 与直接修改 `config` 作用在同一份数据上，可以混用。

沙箱里 `eval`、`Function` 构造器、`Reflect`、`Proxy` 不可用。

## 插件

插件是一个目录，包含 `manifest.json` 和入口脚本：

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

`clash-prism-plugin` 提供 `PluginLoader`（加载、校验、按钩子执行）和 cron 调度。钩子：`OnSubscribeFetch`、`OnSubscribeParsed`、`OnMerged`、`OnBeforeWrite`、`OnBeforeCoreStart`、`OnCoreStopped`、`OnAppReady`、`OnShutdown`，以及 `OnSchedule(cron)`。钩子在什么时候触发由宿主决定。插件必须声明 `config:read` 才能执行；没有 `config:write` 的插件一旦修改配置，结果会被拒绝。`min_engine_version` 高于当前引擎版本的插件会被拒绝加载。

## Smart Selector

`clash-prism-smart` 是独立的节点评分库：EMA 加权（P90 延迟、成功率、稳定性）+ 时间衰减 + 自适应测速间隔。它不发起网络请求，测速由宿主完成后把结果喂给 `NodeHistory`。

```rust
use clash_prism_smart::{SmartConfig, SmartScorer};

let cfg = SmartConfig::from_toml(&std::fs::read_to_string("smart.toml")?)?;
cfg.validate().map_err(|e| e.join("; "))?;

let group = &cfg.proxy_groups["auto"];
let candidates = group.candidates(&proxies)?;          // 按 filter 选出候选节点
let scorer = SmartScorer::new();
let pick = scorer.select_with_tolerance(&histories, Some("当前节点"), group.tolerance);
```

`smart.toml` 示例见 `SmartConfig::example_toml()` 和 [examples/smart-selector](examples/smart-selector)。

## prism-cli 参考

| 命令 | 说明 |
|------|------|
| `apply [--config F] [--prism-dir D] [--validate] [--output human\|json\|ndjson] [--verbose] [--skip-disabled false]` | 编译并写回配置。`--verbose` 输出逐条变更；`--skip-disabled false` 时也编译 `.disabled` 文件 |
| `check <FILE>` | 只检查 DSL 语法 |
| `parse <FILE>` | 输出 Patch IR，并在空配置上试执行 |
| `run <SCRIPT> [CONFIG] [--out F]` | 执行脚本；`--out` 时把修改应用到 CONFIG 并写入 F。脚本失败时退出码非 0 |
| `watch [DIR] [OUTPUT] [--reload-http URL] [--reload-secret S] [--reload-signal PID] [--debounce-ms N]` | 监听 DIR 下的 `.prism.yaml`，任一文件变化时重新编译全部文件写入 OUTPUT（启动时读取 OUTPUT 作为基础配置），可选通知内核重载 |
| `serve [--port 9097] [--bind 127.0.0.1] [--api-key K] [--allowed-origins O] [--no-watch] [--no-auth]` | HTTP API，见下 |
| `plugin check <DIR>` / `plugin list [DIR]` / `plugin execute <ID> [DIR] [--config F] [--out F]` | 校验、列出、执行插件 |
| `status [--prism-dir D]` | 列出 Patch 文件、serve 是否在运行、API 密钥文件位置 |

`--output json` / `ndjson` 时 stdout 只输出 JSON，事件信息写到 stderr。

### HTTP API（`prism-cli serve`）

默认开启认证：没有指定 `--api-key` / `PRISM_API_KEY` 时，启动时随机生成密钥写入 `<prism-dir>/.prism-api-key`。请求需带 `Authorization: Bearer <key>`。

| 方法 | 路径 | 说明 |
|------|------|------|
| GET | `/api/status` | 引擎状态 |
| POST | `/api/apply` | 编译并应用 |
| GET | `/api/rules` | 规则列表及来源 |
| GET | `/api/rules/preview/{patch_id}` | 预览某个 Patch 的规则 |
| GET | `/api/rules/{index}/source` | 某条规则是否由 Prism 添加 |
| POST | `/api/groups/{group_id}/toggle` | 启用 / 停用某个文件 |
| GET | `/api/trace/{patch_id}` | 执行追踪 |
| GET | `/api/stats` | 编译统计 |
| POST | `/api/watch/start`、`/api/watch/stop` | 文件监听开关 |

## 安全

| 方面 | 措施 |
|------|------|
| 脚本沙箱 | 无宿主 I/O；运行时禁用 eval、所有 Function 构造器入口、Reflect、Proxy；内存、超时、步数、递归深度限制 |
| HTTP API | 默认认证（常量时间比较）；默认拒绝跨域，`--allowed-origins` 显式放行；绑定本机时校验 Host 头防 DNS rebinding；按 IP 限流 |
| 文件 | 路径遍历检查；原子写入（临时文件 + sync + rename） |
| 正则 | DFA 大小限制，防 ReDoS |

漏洞报告方式见 [SECURITY.md](SECURITY.md)。

## Crate 一览

| Crate | 内容 |
|-------|------|
| [`clash-prism-core`](https://crates.io/crates/clash-prism-core) | Patch IR、执行器、校验器、目标编译、文件监听 |
| [`clash-prism-dsl`](https://crates.io/crates/clash-prism-dsl) | `.prism.yaml` 解析与 JSON Schema |
| [`clash-prism-script`](https://crates.io/crates/clash-prism-script) | QuickJS 脚本运行时与 API |
| [`clash-prism-plugin`](https://crates.io/crates/clash-prism-plugin) | 插件加载、权限、钩子、cron |
| [`clash-prism-smart`](https://crates.io/crates/clash-prism-smart) | 节点评分与测速调度 |
| [`clash-prism-extension`](https://crates.io/crates/clash-prism-extension) | GUI 接入层：`PrismHost`、`PrismExtension`、规则注解 |
| `prism-cli` | 命令行工具（GitHub Releases） |
| `clash-prism-ext` | Tauri 适配模板脚手架（GitHub Releases） |

设计细节见 [Prism_Engine_Final_Architecture.md](Prism_Engine_Final_Architecture.md)，变更记录见 [CHANGELOG.md](CHANGELOG.md)，参与开发见 [CONTRIBUTING.md](CONTRIBUTING.md)。

## 许可证

Apache License 2.0，见 [LICENSE](LICENSE)。

## 致谢

- [mihomo](https://github.com/MetaCubeX/mihomo)
- [QuickJS-NG](https://github.com/quickjs-ng/quickjs)
- [rquickjs](https://github.com/DelSkayn/rquickjs)
