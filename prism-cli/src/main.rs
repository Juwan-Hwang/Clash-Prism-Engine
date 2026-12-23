//! # Prism CLI — Prism Engine 命令行工具
//!
//! 用法：
//!
//! ```bash
//! # 执行 Prism 编译管道
//! prism-cli apply --config ./config.yaml --prism-dir ./prism
//!
//! # 查看引擎状态
//! prism-cli status --prism-dir ./prism
//!
//! # 启动 HTTP Server
//! prism-cli serve --port 9097 --config ./config.yaml --prism-dir ./prism
//!
//! # 解析 DSL 文件
//! prism-cli parse config.prism.yaml
//!
//! # 验证 DSL 语法
//! prism-cli check config.prism.yaml
//! ```

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

mod ndjson;
mod pid_lock;

/// Prism Engine CLI — 配置变换引擎命令行工具
#[derive(Parser, Debug)]
#[command(name = "prism-cli", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Subcommand, Debug)]
enum Command {
    /// 执行 Prism 编译管道（读取配置 → 编译 → 写回）
    Apply {
        /// 运行中的配置文件路径（YAML）
        #[arg(long, default_value = "./config.yaml")]
        config: PathBuf,
        /// Prism 工作目录（存放 .prism.yaml 文件）
        #[arg(long, default_value = "./prism")]
        prism_dir: PathBuf,
        /// 跳过已禁用的文件（`*.prism.yaml.disabled`，由分组开关产生）。`--skip-disabled false` 时也编译它们。
        /// `__when__.enabled: false` 的文件始终跳过
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        skip_disabled: bool,
        /// 编译后验证配置
        #[arg(long, default_value_t = false)]
        validate: bool,
        /// 输出格式：human（默认）、ndjson、json
        #[arg(long, default_value = "human")]
        output: String,
        /// 输出完整执行追踪报告（逐条变更详情）
        #[arg(long, default_value_t = false)]
        verbose: bool,
    },

    /// 查看 Prism Engine 运行状态
    Status {
        /// Prism 工作目录
        #[arg(long, default_value = "./prism")]
        prism_dir: PathBuf,
    },

    /// 启动 HTTP Server，暴露 REST API
    Serve {
        /// 监听端口
        #[arg(long, default_value_t = 9097)]
        port: u16,
        /// 监听地址
        #[arg(long, default_value = "127.0.0.1")]
        bind: String,
        /// 配置文件路径
        #[arg(long, default_value = "./config.yaml")]
        config: PathBuf,
        /// Prism 工作目录
        #[arg(long, default_value = "./prism")]
        prism_dir: PathBuf,
        /// 文件监听防抖时间（毫秒）
        #[arg(long, default_value_t = 500)]
        debounce_ms: u64,
        /// API 认证密钥（Bearer Token），也可用环境变量 PRISM_API_KEY。
        /// 均未指定时启动时随机生成一个，并写入 <prism-dir>/.prism-api-key（权限 0600）
        #[arg(long, env = "PRISM_API_KEY", hide_env_values = true)]
        api_key: Option<String>,
        /// 关闭 API 认证。仅允许在 localhost 绑定时使用，且 Host 头校验仍然生效
        #[arg(long, default_value_t = false, conflicts_with = "api_key")]
        no_auth: bool,
        /// 禁用文件监听（不自动启动 watcher）
        #[arg(long, default_value_t = false)]
        no_watch: bool,
        /// 允许跨域访问的来源列表（逗号分隔，如 tauri://localhost,http://localhost:1420）。
        /// 未指定时不允许任何跨域请求
        #[arg(long)]
        allowed_origins: Option<String>,
        /// 强制获取 PID 锁（覆盖已运行的实例）
        #[arg(long, default_value_t = false)]
        force: bool,
    },

    /// 解析 .prism.yaml DSL 文件并输出 Patch IR
    Parse {
        /// DSL 文件路径
        file: PathBuf,
    },

    /// 验证 DSL 语法（不执行）
    Check {
        /// DSL 文件路径
        file: PathBuf,
    },

    /// 执行 JS 脚本
    Run {
        /// 脚本文件路径
        script: PathBuf,
        /// 配置文件路径（YAML 或 JSON，可选；不给时对空配置执行）
        config: Option<PathBuf>,
        /// 把脚本产生的修改应用到配置后写入此文件（YAML）
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// 插件管理
    Plugin {
        #[command(subcommand)]
        action: PluginAction,
    },

    /// 监听文件变化并自动编译（热重载）
    Watch {
        /// 监听目录
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// 输出配置文件路径
        #[arg(default_value = "./config.yaml")]
        output: PathBuf,
        /// 热重载：向指定 PID 发送 SIGHUP（仅 Unix）
        #[arg(long, conflicts_with = "reload_http")]
        reload_signal: Option<u32>,
        /// 热重载：内核 external-controller 地址，如 http://127.0.0.1:9090
        #[arg(long, conflicts_with = "reload_signal")]
        reload_http: Option<String>,
        /// 内核 external-controller 的 secret（也可用环境变量 PRISM_CLASH_SECRET）
        #[arg(
            long,
            requires = "reload_http",
            env = "PRISM_CLASH_SECRET",
            hide_env_values = true
        )]
        reload_secret: Option<String>,
        /// 文件变化防抖时间（毫秒）
        #[arg(long, default_value_t = 300)]
        debounce_ms: u64,
    },
}

#[derive(clap::Subcommand, Debug)]
enum PluginAction {
    /// 校验插件目录中的 manifest.json（不执行）
    #[command(alias = "load")]
    Check { dir: PathBuf },
    /// 列出目录下的插件（每个子目录一个插件，含 manifest.json）
    List {
        #[arg(default_value = "./plugins")]
        dir: PathBuf,
    },
    /// 对一份配置执行插件，输出它产生的修改
    Execute {
        /// 插件 ID
        id: String,
        /// 插件搜索目录
        #[arg(default_value = "./plugins")]
        dir: PathBuf,
        /// 输入配置（YAML 或 JSON）；不给时对空配置执行
        #[arg(long)]
        config: Option<PathBuf>,
        /// 把修改应用到配置后写入此文件（YAML）
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// CliHost — PrismHost 的文件系统实现
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// CLI 模式下的 Host 实现，直接操作文件系统
struct CliHost {
    config_path: PathBuf,
    prism_dir: PathBuf,
}

impl clash_prism_extension::PrismHost for CliHost {
    fn read_running_config(&self) -> Result<String, String> {
        std::fs::read_to_string(&self.config_path)
            .map_err(|e| format!("读取配置失败 [{}]: {}", self.config_path.display(), e))
    }

    fn apply_config(&self, config: &str) -> Result<clash_prism_extension::ApplyStatus, String> {
        use std::io::Write;
        // 原子写入：先写临时文件（UUID 后缀避免冲突），sync_all 确保落盘，再 rename
        let tmp = self
            .config_path
            .with_extension(format!("yaml.tmp.{}", uuid::Uuid::new_v4()));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| format!("创建临时文件失败: {}", e))?;
        file.write_all(config.as_bytes())
            .map_err(|e| format!("写入临时文件失败: {}", e))?;
        file.sync_all()
            .map_err(|e| format!("sync 临时文件失败: {}", e))?;
        drop(file);
        if let Err(e) = std::fs::rename(&tmp, &self.config_path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("重命名失败: {}", e));
        }
        Ok(clash_prism_extension::ApplyStatus {
            files_saved: true,
            hot_reload_success: true,
            message: "配置已写入".into(),
            restarted: false,
        })
    }

    fn get_prism_workspace(&self) -> Result<PathBuf, String> {
        let dir = &self.prism_dir;
        std::fs::create_dir_all(dir).map_err(|e| format!("创建 Prism 目录失败: {}", e))?;
        Ok(dir.clone())
    }

    /// `apply --validate`: run the built-in static validator (dangling proxy /
    /// group references, duplicate names, missing fields) on the compiled
    /// config. Errors block the write; warnings are only printed.
    fn validate_config(&self, config: &str) -> Result<bool, String> {
        let value: serde_json::Value =
            serde_yaml_ng::from_str(config).map_err(|e| format!("解析编译结果失败: {}", e))?;
        let result = clash_prism_core::validator::Validator::validate(&value);
        for w in &result.warnings {
            eprintln!("  [warn] {}", w);
        }
        for e in &result.errors {
            eprintln!("  [error] {}", e);
        }
        Ok(result.is_valid)
    }

    // 事件写到 stderr，stdout 只留给命令的输出（--output json / ndjson 可直接被解析）。
    fn notify(&self, event: clash_prism_extension::PrismEvent) {
        match &event {
            clash_prism_extension::PrismEvent::PatchApplied { patch_id, stats } => {
                eprintln!(
                    "  [ok] Patch [{}] applied: +{} -{} ~{} ({}μs)",
                    patch_id, stats.added, stats.removed, stats.modified, stats.duration_us
                );
            }
            clash_prism_extension::PrismEvent::PatchFailed { patch_id, error } => {
                eprintln!("  [failed] Patch [{}] failed: {}", patch_id, error);
            }
            clash_prism_extension::PrismEvent::ConfigReloaded { success, message } => {
                if *success {
                    eprintln!("  [ok] Config reloaded: {}", message);
                } else {
                    eprintln!("  [failed] Config reload failed: {}", message);
                }
            }
            clash_prism_extension::PrismEvent::RulesChanged {
                added,
                removed,
                modified,
            } => {
                eprintln!("  Rules changed: +{} -{} ~{}", added, removed, modified);
            }
            clash_prism_extension::PrismEvent::WatcherEvent { file, change_type } => {
                eprintln!("  File changed [{}]: {}", change_type, file);
            }
            clash_prism_extension::PrismEvent::WatcherStatus {
                running,
                watching_count,
            } => {
                if *running {
                    eprintln!("  ◉ Watcher started ({} dir)", watching_count);
                } else {
                    eprintln!("  ◉ Watcher stopped");
                }
            }
        }
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// 子命令实现
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

fn cmd_apply(
    config: PathBuf,
    prism_dir: PathBuf,
    skip_disabled: bool,
    validate: bool,
    output_format: &str,
    verbose: bool,
) -> Result<(), String> {
    let fmt: ndjson::OutputFormat = output_format.parse().map_err(|e: String| e)?;

    let host = CliHost {
        config_path: config,
        prism_dir,
    };
    let ext = clash_prism_extension::PrismExtension::new(host);

    let opts = clash_prism_extension::ApplyOptions {
        skip_disabled_patches: skip_disabled,
        validate_output: validate,
    };

    let result = ext.apply(opts)?;

    match fmt {
        ndjson::OutputFormat::Human => {
            if verbose {
                let report = ext
                    .trace_report()
                    .unwrap_or_else(|e| format!("追踪报告生成失败: {}", e));
                println!("{}", report);
            } else {
                println!("编译统计:");
                println!("  总 Patch 数: {}", result.stats.total_patches);
                println!("  成功: {}", result.stats.succeeded);
                println!("  跳过: {}", result.stats.skipped);
                println!("  新增条目: {}", result.stats.total_added);
                println!("  删除条目: {}", result.stats.total_removed);
                println!("  修改条目: {}", result.stats.total_modified);
                println!(
                    "  总耗时: {}μs (平均 {}μs/patch)",
                    result.stats.total_duration_us, result.stats.avg_duration_us
                );

                if !result.rule_annotations.is_empty() {
                    println!(
                        "\n规则注解 ({} 条 Prism 管理的规则):",
                        result.rule_annotations.len()
                    );
                }

                println!("\nPowered by Prism Engine");
            }
        }
        ndjson::OutputFormat::Ndjson => {
            let mut writer = ndjson::NdjsonWriter::new(std::io::stdout());
            let result_value =
                serde_json::to_value(&result).map_err(|e| format!("序列化结果失败: {}", e))?;
            writer
                .write_event("apply_result", &result_value)
                .map_err(|e| format!("写入 NDJSON 输出失败: {}", e))?;
        }
        ndjson::OutputFormat::Json => {
            let json_output = serde_json::to_string_pretty(&result)
                .map_err(|e| format!("序列化结果失败: {}", e))?;
            println!("{}", json_output);
        }
    }

    Ok(())
}

fn cmd_status(prism_dir: PathBuf) -> Result<(), String> {
    println!("Prism Engine Status\n");
    println!("  工作目录: {}", prism_dir.display());
    if !prism_dir.is_dir() {
        println!("  (目录不存在)");
        return Ok(());
    }

    let mut files = Vec::new();
    let mut stack = vec![prism_dir.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if name.ends_with(".prism.yaml") || name.ends_with(".prism.yml") {
                files.push(p);
            }
        }
    }
    files.sort();
    println!("  Patch 文件: {} 个", files.len());
    for f in &files {
        let shown = f.strip_prefix(&prism_dir).unwrap_or(f);
        match std::fs::read_to_string(f)
            .map_err(|e| e.to_string())
            .and_then(|c| {
                clash_prism_dsl::DslParser::parse_str(&c, Some(f.clone()))
                    .map_err(|e| e.to_string())
            }) {
            Ok(patches) => println!("    - {} ({} 个 Patch)", shown.display(), patches.len()),
            Err(e) => println!("    - {} [解析失败] {}", shown.display(), e),
        }
    }

    match pid_lock::holder(&prism_dir) {
        Some(pid) => println!("  serve: 运行中 (PID {})", pid),
        None => println!("  serve: 未运行"),
    }
    let key = prism_dir.join(".prism-api-key");
    println!(
        "  API 密钥文件: {}",
        if key.is_file() {
            key.display().to_string()
        } else {
            "无".to_string()
        }
    );
    Ok(())
}

fn cmd_parse(file: PathBuf) -> Result<(), String> {
    println!("解析文件: {}\n", file.display());

    let content = std::fs::read_to_string(&file).map_err(|e| format!("读取文件失败: {}", e))?;

    let patches = clash_prism_dsl::DslParser::parse_str(&content, Some(file.clone()))
        .map_err(|e| format!("DSL 解析失败: {}", e))?;

    println!("成功解析 {} 个 Patch:\n", patches.len());
    for (i, patch) in patches.iter().enumerate() {
        println!(
            "  {}. {:20} → {:10} [scope: {}]",
            i + 1,
            patch.path,
            patch.op.display_name(),
            patch.scope,
        );
    }

    if !patches.is_empty() {
        println!("\n尝试执行（基于空配置）...");
        let mut executor = clash_prism_core::executor::PatchExecutor::new();
        match executor.execute_owned(serde_json::json!({}), &patches) {
            Ok(cfg) => {
                println!(
                    "\n输出:\n{}",
                    serde_json::to_string_pretty(&cfg).unwrap_or_default()
                );
                if !executor.traces.is_empty() {
                    println!("\n追踪:");
                    for (i, t) in executor.traces.iter().enumerate() {
                        println!(
                            "  [{}] {} — {}μs",
                            i + 1,
                            t.describe_change(),
                            t.duration_us
                        );
                    }
                }
            }
            Err(e) => println!("\n警告: 执行失败: {}", e),
        }
    }

    println!("\nPowered by Prism Engine");

    Ok(())
}

fn cmd_check(file: PathBuf) -> Result<(), String> {
    println!("验证: {}\n", file.display());

    let content = std::fs::read_to_string(&file).map_err(|e| format!("读取失败: {}", e))?;

    match clash_prism_dsl::DslParser::parse_str(&content, Some(file.clone())) {
        Ok(patches) => {
            println!("语法正确，{} 个 Patch", patches.len());
            for (i, p) in patches.iter().enumerate() {
                println!("  [{}] {} → {}", i + 1, p.path, p.op.display_name());
            }
            Ok(())
        }
        Err(e) => Err(format!("error: 语法错误: {}", e)),
    }
}

/// 读取 YAML 或 JSON 配置；不给路径时返回空对象。
fn read_config_file(path: Option<&PathBuf>) -> Result<serde_json::Value, String> {
    let Some(p) = path else {
        return Ok(serde_json::json!({}));
    };
    let s =
        std::fs::read_to_string(p).map_err(|e| format!("读取配置失败 [{}]: {}", p.display(), e))?;
    if p.extension().is_some_and(|e| e == "json") {
        serde_json::from_str(&s).map_err(|e| format!("JSON 解析失败: {}", e))
    } else {
        serde_yaml_ng::from_str(&s).map_err(|e| format!("YAML 解析失败: {}", e))
    }
}

/// 打印脚本/插件的执行结果；成功且给了 `out` 时把产生的 Patch 应用到配置并写出。
fn report_script_result(
    result: &clash_prism_script::ScriptResult,
    config: serde_json::Value,
    out: Option<PathBuf>,
) -> Result<(), String> {
    println!("  状态: {}", if result.success { "成功" } else { "失败" });
    println!("  耗时: {}μs", result.duration_us);
    for log in &result.logs {
        println!("  [{}] {}", log.level, log.message);
    }
    if let Some(e) = &result.error {
        return Err(format!("执行失败: {}", e));
    }
    println!("  产生修改: {} 个 Patch", result.patches.len());
    let output = clash_prism_core::executor::PatchExecutor::new()
        .execute_owned(config, &result.patches)
        .map_err(|e| format!("应用修改失败: {}", e))?;
    match out {
        Some(path) => {
            let yaml =
                serde_yaml_ng::to_string(&output).map_err(|e| format!("序列化失败: {}", e))?;
            std::fs::write(&path, yaml)
                .map_err(|e| format!("写入失败 [{}]: {}", path.display(), e))?;
            println!("  已写入: {}", path.display());
        }
        None => {
            for p in &result.patches {
                println!("  - {:?} {}", p.op, p.path);
            }
        }
    }
    Ok(())
}

fn cmd_run(
    script: PathBuf,
    config_file: Option<PathBuf>,
    out: Option<PathBuf>,
) -> Result<(), String> {
    println!("执行脚本: {}\n", script.display());

    let script_content =
        std::fs::read_to_string(&script).map_err(|e| format!("读取脚本失败: {}", e))?;
    let config = read_config_file(config_file.as_ref())?;

    let rt = clash_prism_script::ScriptRuntime::new();
    rt.validate(&script_content)?;
    let result = rt.execute(&script_content, script.to_string_lossy().as_ref(), &config);
    report_script_result(&result, config, out)
}

fn read_manifest(dir: &std::path::Path) -> Result<clash_prism_plugin::PluginManifest, String> {
    let manifest_path = dir.join("manifest.json");
    let content = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("读取 {} 失败: {}", manifest_path.display(), e))?;
    clash_prism_plugin::PluginManifest::from_json(&content).map_err(|e| format!("解析失败: {}", e))
}

fn cmd_plugin(action: PluginAction) -> Result<(), String> {
    match action {
        PluginAction::Check { dir } => {
            let manifest = read_manifest(&dir)?;
            if let Err(errs) = manifest.validate() {
                return Err(format!("验证失败:\n  - {}", errs.join("\n  - ")));
            }
            println!(
                "插件有效: {} v{} ({})",
                manifest.name, manifest.version, manifest.id
            );
            Ok(())
        }
        PluginAction::List { dir } => {
            let entries = std::fs::read_dir(&dir)
                .map_err(|e| format!("读取目录失败 [{}]: {}", dir.display(), e))?;
            let mut dirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.join("manifest.json").is_file())
                .collect();
            dirs.sort();
            if dirs.is_empty() {
                println!("{} 下没有插件", dir.display());
                return Ok(());
            }
            println!("{} 下的插件 ({} 个):", dir.display(), dirs.len());
            for d in &dirs {
                match read_manifest(d) {
                    Ok(m) => {
                        let state = match m.validate() {
                            Ok(()) => "有效".to_string(),
                            Err(errs) => format!("无效: {}", errs.join("; ")),
                        };
                        println!(
                            "  - {} v{} [{}] {} ({})",
                            m.name,
                            m.version,
                            m.id,
                            state,
                            d.display()
                        );
                    }
                    Err(e) => println!("  - {} 无效: {}", d.display(), e),
                }
            }
            Ok(())
        }
        PluginAction::Execute {
            id,
            dir,
            config,
            out,
        } => {
            let config = read_config_file(config.as_ref())?;
            let mut loader = clash_prism_plugin::PluginLoader::new();
            loader.add_search_path(&dir);
            loader.load(&id).map_err(|e| e.to_string())?;
            println!("执行插件: {}\n", id);
            let result = loader
                .execute_plugin(&id, &config)
                .map_err(|e| e.to_string())?;
            report_script_result(&result, config, out)
        }
    }
}

fn cmd_watch(
    dir: PathBuf,
    output: PathBuf,
    reload_signal: Option<u32>,
    reload_http: Option<String>,
    reload_secret: Option<String>,
    debounce_ms: u64,
) -> Result<(), String> {
    use clash_prism_core::target::HotReloadStrategy;
    use clash_prism_core::watcher::{FileWatcher, WatchConfig};

    // 防抖时间上限校验（60 秒）
    let debounce_ms = if debounce_ms > 60_000 {
        eprintln!(
            "warning: --debounce-ms {} 超过上限 60000，已自动调整为 60000",
            debounce_ms
        );
        60_000
    } else {
        debounce_ms
    };

    let hot_reload = match (reload_signal, reload_http) {
        (Some(pid), _) => HotReloadStrategy::Signal { pid },
        (_, Some(url)) => HotReloadStrategy::HttpApi {
            url,
            secret: reload_secret,
        },
        _ => HotReloadStrategy::None,
    };

    let config = WatchConfig {
        watch_dir: dir.clone(),
        output_path: output.clone(),
        hot_reload,
        debounce_ms,
        compile_on_start: true,
        skip_dirs: vec!["node_modules".to_string(), "target".to_string()],
    };

    println!("Watch Mode");
    println!("   目录: {}", dir.display());
    println!("   输出: {}", output.display());
    println!("   按 Ctrl+C 退出\n");

    let watcher = FileWatcher::new(config)?;
    watcher.run(|content, path| {
        clash_prism_dsl::DslParser::parse_str(content, path).map_err(|e| e.to_string())
    })?;

    Ok(())
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// HTTP Server
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

mod server;

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
/// 恒定时间字符串比较，防止时序攻击
///
/// 对两个完整字节序列进行恒定时间比较，不截断、不设上限。
/// 长度不同的两个密钥始终返回 false（通过将差异编码到结果中，
/// 避免通过长度信息泄露时序侧信道）。
fn constant_time_eq(a: &str, b: &str) -> bool {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();

    // 长度不同时，将差异编码到比较结果中。
    let len_diff = if a_bytes.len() == b_bytes.len() {
        0u8
    } else {
        // 非零值，确保长度不同时结果一定为 false
        1u8
    };

    // 固定迭代长度为 max(a.len(), b.len())，对超出较短长度的部分使用 0xFF 填充。
    // 这确保无论输入长度如何，迭代次数相同，消除基于长度的时序侧信道。
    let max_len = a_bytes.len().max(b_bytes.len());
    let byte_diff: u8 = (0..max_len).fold(0u8, |acc, i| {
        let a_byte = a_bytes.get(i).copied().unwrap_or(0xFF);
        let b_byte = b_bytes.get(i).copied().unwrap_or(0xFF);
        std::hint::black_box(acc | (a_byte ^ b_byte))
    });

    // 长度不同或内容不同均返回 false
    byte_diff == 0 && len_diff == 0
}

// Main
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

fn init_logging() {
    use std::io::IsTerminal;
    // 日志写 stderr（stdout 留给命令输出），非终端时不输出 ANSI 颜色码
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                "prism_cli=info,clash_prism_core=info,clash_prism_extension=info".into()
            }),
        )
        .init();
}

#[tokio::main(flavor = "multi_thread")]
async fn main() -> ExitCode {
    init_logging();

    let cli = Cli::parse();

    let result = match cli.command {
        Command::Apply {
            config,
            prism_dir,
            skip_disabled,
            validate,
            output,
            verbose,
        } => cmd_apply(config, prism_dir, skip_disabled, validate, &output, verbose),
        Command::Status { prism_dir } => cmd_status(prism_dir).map_err(|e| e.to_string()),
        Command::Serve {
            port,
            bind,
            config,
            prism_dir,
            debounce_ms,
            api_key,
            no_auth,
            no_watch,
            allowed_origins,
            force,
        } => {
            let origins = allowed_origins.as_ref().map(|s| {
                s.split(',')
                    .map(|o| o.trim().to_string())
                    .filter(|o| !o.is_empty())
                    .collect()
            });

            server::run(server::ServeConfig {
                bind,
                port,
                config,
                prism_dir,
                debounce_ms,
                api_key: api_key.filter(|k| !k.is_empty()),
                no_auth,
                no_watch,
                allowed_origins: origins,
                force,
            })
            .await
        }
        Command::Parse { file } => cmd_parse(file),
        Command::Check { file } => cmd_check(file),
        Command::Run {
            script,
            config,
            out,
        } => cmd_run(script, config, out),
        Command::Plugin { action } => cmd_plugin(action),
        Command::Watch {
            dir,
            output,
            reload_signal,
            reload_http,
            reload_secret,
            debounce_ms,
        } => cmd_watch(
            dir,
            output,
            reload_signal,
            reload_http,
            reload_secret,
            debounce_ms,
        ),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {}", e);
            ExitCode::FAILURE
        }
    }
}
