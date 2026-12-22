//! 脚本运行时 — 基于 rquickjs 的安全沙箱
//!
//! ## 架构
//!
//! ```text
//! 用户脚本 (.js)
//!     |
//!     v
//! rquickjs Runtime + Context (sandbox)
//!     |
//!     v
//! Prism API (structured utility functions — §5.2 完整 PrismContext)
//!     |
//!     v
//! clash-prism-core (Patch IR generation)
//! ```

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};

use crate::api::{KvStore, PatchCollector, ScriptContext};
use crate::limits::ScriptLimits;
use crate::sandbox::SandboxConfig;

/// 脚本执行结果
#[derive(Debug)]
pub struct ScriptResult {
    /// 日志输出
    pub logs: Vec<LogEntry>,

    /// 执行耗时（微秒）
    pub duration_us: u64,

    /// 是否成功
    pub success: bool,

    /// 错误信息（如果失败）
    pub error: Option<String>,

    /// 脚本生成的 Patch 列表（通过 ctx.patch.add() 注册）
    pub patches: Vec<clash_prism_core::ir::Patch>,
}

/// 带配置写回的脚本执行结果
///
/// 用于 `execute_with_write()` 方法，允许脚本修改配置并返回修改后的配置。
#[derive(Debug)]
pub struct WriteScriptResult {
    /// 日志输出
    pub logs: Vec<LogEntry>,

    /// 执行耗时（微秒）
    pub duration_us: u64,

    /// 是否成功
    pub success: bool,

    /// 错误信息（如果失败）
    pub error: Option<String>,

    /// 脚本生成的 Patch 列表
    pub patches: Vec<clash_prism_core::ir::Patch>,

    /// 修改后的配置（如果脚本返回了配置对象）
    pub modified_config: Option<serde_json::Value>,

    /// 配置是否被实际修改
    pub config_modified: bool,
}

/// 日志条目
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub level: LogLevel,
    pub message: String,
    pub timestamp: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl std::fmt::Display for LogLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LogLevel::Debug => write!(f, "DEBUG"),
            LogLevel::Info => write!(f, "INFO"),
            LogLevel::Warn => write!(f, "WARN"),
            LogLevel::Error => write!(f, "ERROR"),
        }
    }
}

// ══════════════════════════════════════════════════════════
// 沙箱加固 JS 常量（execute / execute_with_write 共用）
// ══════════════════════════════════════════════════════════

/// 沙箱加固脚本 — 在用户脚本执行前注入，删除危险全局属性并锁定原型链。
///
/// ## 做了什么
///
/// 1. 保存 `Function.prototype.call/apply` 引用，供包装脚本统计调用嵌套深度。
/// 2. **锁死所有 Function 构造器入口**：普通函数、async 函数、generator、
///    async generator 的原型上的 `constructor` 都替换为一个只会抛错的函数，
///    并设为不可写、不可配置。否则 `(()=>{}).constructor('...')()` 或
///    `Object.getPrototypeOf(async function(){}).constructor` 都能拿回
///    动态执行代码的能力（拼接属性名即可绕过任何词法检查）。
/// 3. 删除 `eval` / `Function` / `require`，并把一组危险全局名定义为
///    （`Symbol` 不在其中：它不能执行代码，禁用会让 `obj[Symbol.iterator]` 等常见写法报错）
///    不可配置的访问器（读写都抛错），防止被重新引入。
/// 4. 内置构造器的 `prototype.constructor` 改为只读、不可配置（保持原值，
///    否则 `Array.prototype.concat/map` 等依赖 species 的方法会出错）。
/// 5. 冻结 `JSON`（`execute_with_write` 依赖 `JSON.stringify` 提取结果）。
///
/// 注意：不使用 `Object.freeze(globalThis)`，否则顶层 `var` 声明会失败。
const SANDBOX_HARDENING_JS: &str = r#"
(function() {
    'use strict';
    var FnProto = Function.prototype;
    globalThis.__prism_FnProto = FnProto;
    globalThis.__prism_origCall = FnProto.call;
    globalThis.__prism_origApply = FnProto.apply;

    var deniedCtor = function() {
        throw new TypeError('Sandbox: dynamic code construction is disabled');
    };
    var fnProtos = [FnProto];
    try { fnProtos.push(Object.getPrototypeOf(async function() {})); } catch (e) {}
    try { fnProtos.push(Object.getPrototypeOf(function*() {})); } catch (e) {}
    try { fnProtos.push(Object.getPrototypeOf(async function*() {})); } catch (e) {}
    for (var f = 0; f < fnProtos.length; f++) {
        Object.defineProperty(fnProtos[f], 'constructor', {
            value: deniedCtor, writable: false, enumerable: false, configurable: false
        });
    }

    delete globalThis.eval;
    delete globalThis.Function;
    delete globalThis.require;

    Object.defineProperty(globalThis, 'constructor', {
        value: undefined, writable: false, enumerable: false, configurable: false
    });

    var builtins = ['Object','Array','String','Number','Boolean','RegExp','Date','Error','TypeError','RangeError','SyntaxError','Map','Set','WeakMap','WeakSet','Promise','Symbol','ArrayBuffer','DataView','Float32Array','Float64Array','Int8Array','Int16Array','Int32Array','Uint8Array','Uint16Array','Uint32Array','Uint8ClampedArray','BigInt','BigInt64Array','BigUint64Array'];
    for (var i = 0; i < builtins.length; i++) {
        var ctor = globalThis[builtins[i]];
        if (typeof ctor === 'function' && ctor.prototype) {
            try {
                Object.defineProperty(ctor.prototype, 'constructor', {
                    value: ctor, writable: false, configurable: false
                });
            } catch (e) {}
        }
    }

    var dangerous = [
        'eval','Function','require','process','module','exports',
        '__dirname','__filename','global','Buffer',
        'child_process','fs','net','http','https','dlopen',
        'WebAssembly','Proxy','Reflect'
    ];
    dangerous.forEach(function(name) {
        Object.defineProperty(globalThis, name, {
            get: function() { throw new Error('Sandbox: ' + name + ' is disabled'); },
            set: function() { throw new Error('Sandbox: ' + name + ' is disabled'); },
            enumerable: false,
            configurable: false
        });
    });

    Object.freeze(JSON);
})()
"#;

/// 清理沙箱加固阶段保存的临时全局变量
const SANDBOX_CLEANUP_JS: &str = r#"delete globalThis.__prism_FnProto; delete globalThis.__prism_origCall; delete globalThis.__prism_origApply;"#;

// ══════════════════════════════════════════════════════════
// SandboxedRuntime — 封装 rquickjs 运行时创建与生命周期管理
// ══════════════════════════════════════════════════════════

/// 封装带中断处理器的 rquickjs 运行时实例。
///
/// 将 `Runtime::new()`、内存限制、中断处理器（步数/递归/超时）、
/// `Context::full()` 创建、以及超时线程的启停统一管理，
/// 消除 `execute()` 和 `execute_with_write()` 之间的重复代码。
struct SandboxedRuntime {
    ctx: rquickjs::Context,
    timed_out: Arc<AtomicBool>,
    timeout_handle: Option<std::thread::JoinHandle<()>>,
    step_counter: Arc<AtomicU64>,
    max_steps: u64,
    max_recursion: u32,
    timeout_ms: u64,
    start: std::time::Instant,
}

impl SandboxedRuntime {
    /// 创建带完整安全中断机制的沙箱运行时。
    ///
    /// 包含：
    /// - rquickjs Runtime + Context 创建
    /// - 内存限制设置
    /// - 步数计数器 / 递归深度 / 超时 中断处理器
    /// - 超时计时线程（park_timeout + unpark 模式）
    fn new(runtime: &ScriptRuntime) -> Result<Self, String> {
        let start = std::time::Instant::now();

        // 1. 创建 rquickjs 运行时
        let rt = rquickjs::Runtime::new().map_err(|e| format!("无法创建 JS 运行时: {}", e))?;

        // 设置内存限制（架构文档要求 50MB）
        rt.set_memory_limit(runtime.limits.max_memory_bytes);

        // 2. 设置执行超时中断机制
        // 使用 AtomicBool 作为中断标志，rquickjs 引擎会在执行循环中定期检查
        let timed_out = Arc::new(AtomicBool::new(false));
        let timeout_flag = Arc::clone(&timed_out);
        let timeout_ms = runtime.limits.max_execution_time_ms;

        // rquickjs 在每个操作码（opcode）执行后调用中断处理器，
        // 因此通过计数器可以精确控制循环迭代和递归深度。
        // 使用 AtomicU64 计数执行步数，超过 max_loop_iterations 时中断。
        let step_counter: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));
        let max_steps = runtime.limits.max_loop_iterations;
        let step_counter_clone = Arc::clone(&step_counter);
        let max_recursion = runtime.limits.max_recursion_depth;
        let recursion_depth_clone = Arc::clone(&runtime.recursion_depth);
        let step_limit_flag = Arc::clone(&runtime.step_limit_hit);
        let recursion_limit_flag = Arc::clone(&runtime.recursion_limit_hit);

        // QuickJS 大约每执行 1 万条字节码（JS_INTERRUPT_COUNTER_INIT）才调用一次
        // 中断处理器，所以 step 计数的是"中断检查次数"而不是 opcode 数。
        let handler: Box<dyn FnMut() -> bool + Send> = Box::new(move || {
            // 检查是否已超时
            if timeout_flag.load(Ordering::Acquire) {
                return true; // 中断执行
            }
            let steps = step_counter_clone.fetch_add(1, Ordering::Relaxed);
            if steps > max_steps {
                step_limit_flag.store(true, Ordering::Release);
                return true; // 超过最大循环迭代次数，中断执行
            }
            if recursion_depth_clone.load(Ordering::Relaxed) > max_recursion {
                recursion_limit_flag.store(true, Ordering::Release);
                return true; // 超过最大递归深度，中断执行
            }
            false
        });
        rt.set_interrupt_handler(Some(handler));

        // 启动超时计时线程：使用 park_timeout + unpark 模式
        // 主线程完成时调用 unpark() 唤醒超时线程，避免 join 阻塞到 sleep 结束
        //
        // 取决于操作系统的调度精度（通常为 1-15ms，Linux 上约 1ms）。
        // 这意味着实际超时时间可能略长于配置值，但在安全方向上（不会提前中断）。
        // 对于需要精确超时的场景，rquickjs 的中断处理器会在每个 opcode 后检查
        // timed_out 标志，提供更精确的执行中断。
        let timeout_handle = {
            let flag = Arc::clone(&timed_out);
            std::thread::spawn(move || {
                let deadline =
                    std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
                loop {
                    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    std::thread::park_timeout(remaining);
                    // spurious wakeup 或 unpark() 唤醒后检查是否已到超时
                    if std::time::Instant::now() >= deadline {
                        break;
                    }
                    // 若被 unpark() 唤醒（主线程完成），flag 已被设为 true，
                    // 此时 remaining > 0 但无需继续 sleep，直接退出
                    if flag.load(Ordering::Acquire) {
                        return;
                    }
                }
                flag.store(true, Ordering::Release);
            })
        };

        // 3. 创建 JS 上下文
        let ctx = match rquickjs::Context::full(&rt) {
            Ok(ctx) => ctx,
            Err(e) => {
                // 确保停止超时线程
                timed_out.store(true, Ordering::Release);
                timeout_handle.thread().unpark();
                let _ = timeout_handle.join();
                return Err(format!("无法创建 JS 上下文: {}", e));
            }
        };

        Ok(Self {
            ctx,
            timed_out,
            timeout_handle: Some(timeout_handle),
            step_counter,
            max_steps,
            max_recursion,
            timeout_ms,
            start,
        })
    }

    /// 检查中断标志，返回错误信息（如果有）。
    ///
    /// 优先检查步数和递归标志（由 interrupt handler 精确设置），
    /// 再检查超时标志，避免超时与步数/递归超限同时发生时错误消息不精确。
    fn check_interrupts(&self, runtime: &ScriptRuntime) -> Result<(), String> {
        if runtime.step_limit_hit.load(Ordering::Acquire) {
            let steps = self.step_counter.load(Ordering::Relaxed);
            return Err(format!(
                "脚本执行超过最大循环迭代限制 ({} > {} 步)",
                steps, self.max_steps
            ));
        }
        if runtime.recursion_limit_hit.load(Ordering::Acquire) {
            let depth = runtime.recursion_depth.load(Ordering::Relaxed);
            return Err(format!(
                "脚本执行超过最大递归深度限制 ({} > {})",
                depth, self.max_recursion
            ));
        }
        if self.timed_out.load(Ordering::Acquire) {
            return Err(format!(
                "脚本执行超时 ({}ms > {}ms 限制)",
                self.start.elapsed().as_millis().min(u64::MAX as u128) as u64,
                self.timeout_ms
            ));
        }
        Ok(())
    }

    /// 停止超时线程并返回执行耗时（微秒）。
    ///
    /// 先 unpark 唤醒（使其立即退出 park_timeout），
    /// 再 join 等待线程结束（此时 join 几乎立即返回）。
    fn shutdown(mut self) -> u64 {
        self.timed_out.store(true, Ordering::Release);
        if let Some(handle) = self.timeout_handle.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
        self.start.elapsed().as_micros().min(u64::MAX as u128) as u64
    }
}

/// 安全网：如果 SandboxedRuntime 因 panic 等原因未被显式 shutdown，
/// Drop 仍会确保超时线程被正确回收，避免线程泄漏。
impl Drop for SandboxedRuntime {
    fn drop(&mut self) {
        self.timed_out.store(true, Ordering::Release);
        if let Some(handle) = self.timeout_handle.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

// ══════════════════════════════════════════════════════════
// Wrapper 脚本构建（递归深度追踪 + 用户代码注入）
// ══════════════════════════════════════════════════════════

/// 构建带递归深度追踪的包装脚本。
///
/// ## quickjs-ng 兼容性说明
///
/// 在 quickjs-ng (rquickjs 0.9+) 中，`delete globalThis.Function` 会导致
/// `Function.prototype` 不可访问（Function 变为 undefined）。
/// 因此包装脚本不能直接引用 `Function.prototype.call/apply`。
///
/// 解决方案：在沙箱加固阶段（Function 被删除之前），将
/// `Function.prototype.call/apply` 保存到全局变量 `__prism_origCall/Apply` 中，
/// 包装脚本通过这些全局变量访问原始方法。
/// 执行完毕后清理这些全局变量。
///
/// Rust 层的 recursion_depth（AtomicU32）+ 中断处理器仍作为后备机制保留。
///
/// ## 参数
/// * `max_depth` - 最大递归深度
/// * `user_body` - 注入到 try 块中的用户代码（不含外层 try/catch/finally）
fn build_wrapper_script(max_depth: u32, user_body: &str) -> String {
    // 使用字符串替换而非 format! 注入 user_body，
    // 因为 user_body 中的 JS 大括号 { } 会与 format! 占位符冲突。
    const TEMPLATE: &str = r#"(function() {
    'use strict';
    var __maxDepth = __MAX_DEPTH__;
    var __currentDepth = 0;
    var __FnProto = globalThis.__prism_FnProto;
    var __origCall = globalThis.__prism_origCall;
    var __origApply = globalThis.__prism_origApply;
    if (typeof __FnProto !== 'undefined' && typeof __origCall === 'function' && typeof __origApply === 'function') {
        __FnProto.call = function() {
            __currentDepth++;
            if (__currentDepth > __maxDepth) throw new Error('Maximum recursion depth exceeded (' + __maxDepth + ')');
            try { return __origCall.apply(this, arguments); }
            finally { __currentDepth--; }
        };
        __FnProto.apply = function(thisArg, args) {
            __currentDepth++;
            if (__currentDepth > __maxDepth) throw new Error('Maximum recursion depth exceeded (' + __maxDepth + ')');
            try { return __origApply.call(this, thisArg, args); }
            finally { __currentDepth--; }
        };
    }
    try {
        __USER_BODY__
    } catch (e) {
        // QuickJS 的 e.stack 只有调用栈、不含错误消息，两者都要带上
        var __msg = (e && e.name && e.message !== undefined) ? (e.name + ': ' + e.message) : String(e);
        return { success: false, error: (e && e.stack) ? (__msg + '\n' + e.stack) : __msg };
    } finally {
        if (typeof __FnProto !== 'undefined' && typeof __origCall === 'function' && typeof __origApply === 'function') {
            __FnProto.call = __origCall;
            __FnProto.apply = __origApply;
        }
    }
})()"#;
    TEMPLATE
        .replace("__MAX_DEPTH__", &max_depth.to_string())
        .replace("__USER_BODY__", user_body)
}

// ══════════════════════════════════════════════════════════
// 脚本运行时
// ══════════════════════════════════════════════════════════

/// 脚本运行时
pub struct ScriptRuntime {
    limits: ScriptLimits,
    /// 脚本执行上下文信息
    context: ScriptContext,
    /// KV 存储实例
    kv_store: Arc<KvStore>,
    /// 沙箱安全配置
    sandbox: SandboxConfig,
    /// 递归深度计数器（用于中断处理器中检查递归限制）
    recursion_depth: Arc<AtomicU32>,
    /// 标记步数限制是否已被触发（与 timed_out 独立，用于精确错误消息）
    step_limit_hit: Arc<AtomicBool>,
    /// 标记递归深度限制是否已被触发（与 timed_out 独立，用于精确错误消息）
    recursion_limit_hit: Arc<AtomicBool>,
}

impl ScriptRuntime {
    /// 创建新的脚本运行时（使用默认上下文）
    pub fn new() -> Self {
        Self {
            limits: ScriptLimits::default(),
            context: ScriptContext::default(),
            kv_store: Arc::new(KvStore::new()),
            sandbox: SandboxConfig::strict(),
            recursion_depth: Arc::new(AtomicU32::new(0)),
            step_limit_hit: Arc::new(AtomicBool::new(false)),
            recursion_limit_hit: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 使用自定义限制创建运行时
    pub fn with_limits(limits: ScriptLimits) -> Self {
        Self {
            limits,
            context: ScriptContext::default(),
            kv_store: Arc::new(KvStore::new()),
            sandbox: SandboxConfig::strict(),
            recursion_depth: Arc::new(AtomicU32::new(0)),
            step_limit_hit: Arc::new(AtomicBool::new(false)),
            recursion_limit_hit: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 使用自定义上下文创建运行时
    pub fn with_context(context: ScriptContext) -> Self {
        Self {
            limits: ScriptLimits::default(),
            context,
            kv_store: Arc::new(KvStore::new()),
            sandbox: SandboxConfig::strict(),
            recursion_depth: Arc::new(AtomicU32::new(0)),
            step_limit_hit: Arc::new(AtomicBool::new(false)),
            recursion_limit_hit: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 完全自定义构建
    pub fn with_config(
        limits: ScriptLimits,
        context: ScriptContext,
        kv_store: Arc<KvStore>,
    ) -> Self {
        Self {
            limits,
            context,
            kv_store,
            sandbox: SandboxConfig::strict(),
            recursion_depth: Arc::new(AtomicU32::new(0)),
            step_limit_hit: Arc::new(AtomicBool::new(false)),
            recursion_limit_hit: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 使用自定义沙箱配置构建运行时
    pub fn with_sandbox(
        limits: ScriptLimits,
        context: ScriptContext,
        kv_store: Arc<KvStore>,
        sandbox: SandboxConfig,
    ) -> Self {
        Self {
            limits,
            context,
            kv_store,
            sandbox,
            recursion_depth: Arc::new(AtomicU32::new(0)),
            step_limit_hit: Arc::new(AtomicBool::new(false)),
            recursion_limit_hit: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Builder 方法：设置沙箱配置（支持链式调用）
    pub fn sandbox(mut self, config: SandboxConfig) -> Self {
        self.sandbox = config;
        self
    }

    /// 获取 KV 存储的共享引用（供外部读写）
    pub fn kv_store(&self) -> Arc<KvStore> {
        Arc::clone(&self.kv_store)
    }

    // ─────────────────────────────────────────────────────
    // 公共前置检查（execute / execute_with_write 共用）
    // ─────────────────────────────────────────────────────

    /// 执行所有前置安全检查，失败时返回错误信息。
    ///
    /// 包含：
    /// - debug_assert 沙箱安全检查
    /// - tracing::trace 沙箱配置日志
    /// - validate() 词法级安全检查
    /// - 配置大小检查（防内存炸弹）
    /// - 沙箱感知安全检查（fetch/XHR/fs 等模式检测）
    fn validate_and_check_sandbox(
        &self,
        script: &str,
        config: &serde_json::Value,
        script_name: &str,
    ) -> Result<(), String> {
        // 注意：allow_* 标志不会给脚本任何新能力（QuickJS 运行时本身没有
        // 网络/文件/进程 API），只决定是否额外拦截对应的 API 名称。
        // 这里不能用 debug_assert：宿主（如 GUI）允许用户切换这些开关，
        // 在 debug 构建里断言失败会直接让宿主 panic。
        // 记录沙箱配置（trace 级别）
        tracing::trace!(
            script_name = script_name,
            allow_network = self.sandbox.allow_network,
            allow_filesystem = self.sandbox.allow_filesystem,
            allow_child_process = self.sandbox.allow_child_process,
            allow_workers = self.sandbox.allow_workers,
            permitted_plugins_count = self.sandbox.permitted_plugins.len(),
            "SandboxConfig applied for script execution"
        );

        // 先进行安全验证（词法级安全检查）
        if let Err(e) = self.validate(script) {
            return Err(format!("脚本安全验证失败: {}", e));
        }

        // 配置大小检查（防内存炸弹）
        let config_str = config.to_string();
        if config_str.len() > self.limits.max_config_bytes {
            return Err(format!(
                "配置大小 ({} 字节) 超过限制 ({} 字节)",
                config_str.len(),
                self.limits.max_config_bytes
            ));
        }

        // 沙箱感知安全检查：根据沙箱配置动态检测危险模式
        // 使用经过 Unicode 预处理后的脚本，与 validate() 保持一致的预处理管线
        let preprocessed = preprocess_unicode_escapes(script);
        let cleaned_for_sandbox = strip_code_strings_and_comments(&preprocessed);
        if !self.sandbox.allow_network {
            let network_patterns = [
                ("fetch(", "网络访问被沙箱禁止: fetch"),
                ("XMLHttpRequest", "网络访问被沙箱禁止: XMLHttpRequest"),
                ("WebSocket", "网络访问被沙箱禁止: WebSocket"),
                ("EventSource(", "网络访问被沙箱禁止: EventSource"),
                ("navigator.sendBeacon", "网络访问被沙箱禁止: sendBeacon"),
            ];
            for (pattern, hint) in &network_patterns {
                if cleaned_for_sandbox.contains(pattern) {
                    return Err(format!("沙箱安全检查失败: {}", hint));
                }
            }
        }

        // 如果文件系统被禁止，检测文件系统相关 API 调用
        if !self.sandbox.allow_filesystem {
            let fs_patterns = [
                ("require('fs')", "文件系统访问被沙箱禁止: require('fs')"),
                ("require(\"fs\")", "文件系统访问被沙箱禁止: require(\"fs\")"),
                ("import('fs')", "文件系统访问被沙箱禁止: import('fs')"),
            ];
            for (pattern, hint) in &fs_patterns {
                if cleaned_for_sandbox.contains(pattern) {
                    return Err(format!("沙箱安全检查失败: {}", hint));
                }
            }
        }

        Ok(())
    }

    /// 重置限制标志，避免前一次执行的状态影响本次执行。
    fn reset_limit_flags(&self) {
        self.step_limit_hit.store(false, Ordering::Release);
        self.recursion_limit_hit.store(false, Ordering::Release);
    }

    // ─────────────────────────────────────────────────────
    // API 注册（execute / execute_with_write 共用）
    // ─────────────────────────────────────────────────────

    /// 在 JS 上下文中注册完整的 PrismContext API。
    ///
    /// 必须克隆 config：execute() 接收 &serde_json::Value 引用，
    /// 但 shared_config 需要跨线程（通过 Arc<Mutex<>>）共享给 JS 回调闭包。
    /// serde_json::Value 的 clone 是深拷贝，对于大型配置有一定开销，
    /// 但这是 &Value → Arc<Mutex<Value>> 所必需的所有权转移。
    fn register_api(
        &self,
        ctx: &rquickjs::Ctx<'_>,
        config: &serde_json::Value,
        collector: &Arc<PatchCollector>,
        logs: &Arc<Mutex<Vec<LogEntry>>>,
        script_name: &str,
    ) -> Result<(), String> {
        crate::api::PrismApi::register(
            ctx,
            crate::api::RegisterConfig {
                config: Arc::new(Mutex::new(config.clone())),
                script_ctx: self.context.clone(),
                kv_store: Arc::clone(&self.kv_store),
                patch_collector: Arc::clone(collector),
                log_collector: Arc::clone(logs),
                max_log_entries: self.limits.max_log_entries,
                script_name: script_name.to_string(),
            },
        )
        .map_err(|e| format!("API 注册失败: {}", e))
    }

    // ─────────────────────────────────────────────────────
    // 日志收集辅助
    // ─────────────────────────────────────────────────────

    /// 从 Mutex<Vec<LogEntry>> 中安全地取出日志，处理中毒情况。
    /// 使用 std::mem::take 直接移动数据，避免不必要的克隆。
    fn drain_logs(&self, script_logs: &Arc<Mutex<Vec<LogEntry>>>) -> Vec<LogEntry> {
        let mut guard = script_logs.lock().unwrap_or_else(|poisoned| {
            tracing::warn!(
                target = "clash_prism_script",
                "script_logs Mutex 已中毒，正在恢复中毒数据"
            );
            poisoned.into_inner()
        });

        std::mem::take(&mut *guard)
    }

    // ─────────────────────────────────────────────────────
    // execute() — 标准脚本执行
    // ─────────────────────────────────────────────────────

    /// 执行脚本字符串
    ///
    /// # Arguments
    /// * `script` - JavaScript 源代码
    /// * `script_name` - 脚本名称（用于来源追踪）
    /// * `config` - 当前配置（JSON）
    ///
    /// # Returns
    /// 执行结果，包含日志、状态和脚本生成的 Patch
    pub fn execute(
        &self,
        script: &str,
        script_name: &str,
        config: &serde_json::Value,
    ) -> ScriptResult {
        let start = std::time::Instant::now();

        // 公共前置检查（debug_assert + validate + config size + sandbox patterns）
        if let Err(e) = self.validate_and_check_sandbox(script, config, script_name) {
            return self.error_result(start, e);
        }

        // 重置限制标志
        self.reset_limit_flags();

        // 创建 Patch 收集器
        let collector = Arc::new(PatchCollector::new());

        // 创建沙箱运行时
        let sandboxed = match SandboxedRuntime::new(self) {
            Ok(s) => s,
            Err(e) => return self.error_result(start, e),
        };

        let script_logs: Arc<Mutex<Vec<LogEntry>>> = Arc::new(Mutex::new(Vec::with_capacity(64)));
        let logs_for_api = Arc::clone(&script_logs);

        // 在上下文中执行脚本，注册完整 API 并运行
        let result = sandboxed.ctx.with(|ctx| {
            // 注册完整的 PrismContext API（§5.2）
            self.register_api(&ctx, config, &collector, &logs_for_api, script_name)?;

            // 沙箱加固（即使词法验证被 Unicode/间接调用绕过，运行时也能阻止对危险 API 的访问）
            let harden_result: std::result::Result<(), rquickjs::Error> =
                ctx.eval(SANDBOX_HARDENING_JS);
            if let Err(e) = harden_result {
                // 加固失败时拒绝执行（fail closed），绝不在未加固的环境里跑用户脚本
                return Err(format!("沙箱初始化失败: {}", e));
            }

            // 包装用户脚本为带递归深度追踪的形式
            let user_body = format!("{}\nreturn {{ success: true }};", script);
            let wrapped_script = build_wrapper_script(self.limits.max_recursion_depth, &user_body);

            // 使用 Ctx::eval 直接编译并执行字符串
            self.recursion_depth.fetch_add(1, Ordering::Relaxed);
            let eval_result: std::result::Result<rquickjs::Value<'_>, rquickjs::Error> =
                ctx.eval(wrapped_script.as_str());
            self.recursion_depth.fetch_sub(1, Ordering::Relaxed);

            // 检查是否因超时、循环限制或递归深度被中断
            sandboxed.check_interrupts(self)?;

            // 清理沙箱加固阶段保存的临时全局变量
            let _: std::result::Result<(), rquickjs::Error> = ctx.eval(SANDBOX_CLEANUP_JS);

            // 解析 eval_result：execute 只检查 success
            match eval_result {
                Ok(val) => {
                    if let Some(obj) = val.as_object() {
                        let success = obj.get::<_, bool>("success").unwrap_or(false);
                        if !success {
                            let error = obj.get::<_, String>("error").unwrap_or_default();
                            return Err(error);
                        }
                    }
                    Ok(())
                }
                Err(e) => Err(format!("JS 执行错误: {}", e)),
            }
        });

        // 停止超时线程
        let duration_us = sandboxed.shutdown();

        // 收集脚本生成的 Patch
        let patches = collector.drain_patches();

        match result {
            Ok(()) => {
                let mut logs = self.drain_logs(&script_logs);

                logs.push(LogEntry {
                    level: LogLevel::Info,
                    message: format!("Script '{}' executed successfully", script_name),
                    timestamp: Utc::now(),
                });

                let output_size: usize = logs
                    .iter()
                    .map(|entry| entry.level.to_string().len() + entry.message.len())
                    .sum::<usize>()
                    + patches
                        .iter()
                        .map(|p| serde_json::to_string(p).map(|s| s.len()).unwrap_or(0))
                        .sum::<usize>();

                if output_size > self.limits.max_output_size_bytes {
                    // 截断日志，保留最后一条说明截断的信息
                    let truncated_msg = format!(
                        "输出大小 {} bytes 超过限制 {} bytes，已截断",
                        output_size, self.limits.max_output_size_bytes
                    );
                    logs.truncate(self.limits.max_log_entries.saturating_sub(1));
                    logs.push(LogEntry {
                        level: LogLevel::Warn,
                        message: truncated_msg,
                        timestamp: Utc::now(),
                    });
                }

                ScriptResult {
                    logs,
                    duration_us,
                    success: true,
                    error: None,
                    patches,
                }
            }
            Err(msg) => {
                tracing::error!("Script '{}' failed: {}", script_name, msg);
                ScriptResult {
                    logs: vec![LogEntry {
                        level: LogLevel::Error,
                        message: msg.clone(),
                        timestamp: Utc::now(),
                    }],
                    duration_us,
                    success: false,
                    error: Some(msg),
                    patches,
                }
            }
        }
    }

    // ─────────────────────────────────────────────────────
    // execute_with_write() — 带配置写回的脚本执行
    // ─────────────────────────────────────────────────────

    /// 执行脚本并允许返回修改后的配置
    ///
    /// 这是一个高权限操作，脚本必须定义 `main(config)` 函数并返回修改后的配置对象。
    ///
    /// ## 安全机制
    ///
    /// 1. **脚本格式要求**：脚本必须定义 `main(config)` 函数
    /// 2. **沙箱执行**：继承 `execute()` 的所有安全限制
    /// 3. **输出验证**：验证返回的配置是有效的 JSON 对象
    /// 4. **大小限制**：修改后的配置不能超过 `max_config_bytes`
    ///
    /// ## Arguments
    /// * `script` - JavaScript 源代码（必须定义 `main(config)` 函数）
    /// * `script_name` - 脚本名称（用于来源追踪）
    /// * `config` - 当前配置（JSON，将被传递给 `main()` 函数）
    ///
    /// ## Returns
    /// `WriteScriptResult` 包含执行结果和修改后的配置
    ///
    /// ## Example
    ///
    /// ```javascript
    /// // 脚本必须定义 main 函数
    /// function main(config) {
    ///     // 修改配置
    ///     config['mixed-port'] = 7890;
    ///     // 必须返回配置对象
    ///     return config;
    /// }
    /// ```
    pub fn execute_with_write(
        &self,
        script: &str,
        script_name: &str,
        config: &serde_json::Value,
    ) -> WriteScriptResult {
        let start = std::time::Instant::now();

        // 公共前置检查（debug_assert + validate + config size + sandbox patterns）
        if let Err(e) = self.validate_and_check_sandbox(script, config, script_name) {
            return WriteScriptResult {
                logs: vec![LogEntry {
                    level: LogLevel::Error,
                    message: e.clone(),
                    timestamp: Utc::now(),
                }],
                duration_us: start.elapsed().as_micros().min(u64::MAX as u128) as u64,
                success: false,
                error: Some(e),
                patches: vec![],
                modified_config: None,
                config_modified: false,
            };
        }

        // 重置限制标志
        self.reset_limit_flags();

        // 创建沙箱运行时
        let sandboxed = match SandboxedRuntime::new(self) {
            Ok(s) => s,
            Err(e) => {
                return WriteScriptResult {
                    logs: vec![LogEntry {
                        level: LogLevel::Error,
                        message: e.clone(),
                        timestamp: Utc::now(),
                    }],
                    duration_us: start.elapsed().as_micros().min(u64::MAX as u128) as u64,
                    success: false,
                    error: Some(e),
                    patches: vec![],
                    modified_config: None,
                    config_modified: false,
                };
            }
        };

        let script_logs: Arc<Mutex<Vec<LogEntry>>> = Arc::new(Mutex::new(Vec::with_capacity(64)));
        let logs_for_api = Arc::clone(&script_logs);
        let collector = Arc::new(PatchCollector::new());

        let result = sandboxed.ctx.with(|ctx| {
            // 注册 API
            self.register_api(&ctx, config, &collector, &logs_for_api, script_name)?;

            // 沙箱加固
            let harden_result: std::result::Result<(), rquickjs::Error> =
                ctx.eval(SANDBOX_HARDENING_JS);
            if let Err(e) = harden_result {
                // 加固失败时拒绝执行（fail closed），绝不在未加固的环境里跑用户脚本
                return Err(format!("沙箱初始化失败: {}", e));
            }

            // 包装脚本：返回 { success, error, config }
            // user_body = 用户脚本 + write-back 模式的 main 调用逻辑
            let user_body = format!(
                r#"{}
// write-back 模式：调用 main 函数并返回配置
if (typeof main !== 'function') {{
    log.error('Script must define a main(config) function for write-back mode');
    return {{ success: false, error: 'Script must define a main(config) function' }};
}}
var __config_obj = config.get('');
var __result = main(__config_obj);
// 拒绝 null、非对象、数组、Promise、以及带有 toJSON 方法的对象（防止序列化为非对象）
if (__result === null || typeof __result !== 'object' || Array.isArray(__result)
    || typeof __result.then === 'function' || typeof __result.toJSON === 'function') {{
    var __type = Array.isArray(__result) ? 'array'
        : (__result && typeof __result.then === 'function') ? 'promise'
        : (__result && typeof __result.toJSON === 'function') ? 'object-with-toJSON'
        : typeof __result;
    log.error('main() must return a plain config object, got: ' + __type);
    return {{ success: false, error: 'main() must return a plain config object (not Promise, Date, or custom toJSON)' }};
}}
return {{ success: true, config: __result }};"#,
                script
            );
            let wrapped_script = build_wrapper_script(self.limits.max_recursion_depth, &user_body);

            self.recursion_depth.fetch_add(1, Ordering::Relaxed);
            let eval_result: std::result::Result<rquickjs::Value<'_>, rquickjs::Error> =
                ctx.eval(wrapped_script.as_str());
            self.recursion_depth.fetch_sub(1, Ordering::Relaxed);

            // 检查中断
            sandboxed.check_interrupts(self)?;

            // 清理沙箱加固阶段保存的临时全局变量
            let _: std::result::Result<(), rquickjs::Error> = ctx.eval(SANDBOX_CLEANUP_JS);

            // 解析 eval_result：execute_with_write 还提取 config
            match eval_result {
                Ok(val) => {
                    if let Some(obj) = val.as_object() {
                        let success = obj.get::<_, bool>("success").unwrap_or(false);
                        if !success {
                            let error = obj.get::<_, String>("error").unwrap_or_default();
                            return Err(error);
                        }
                        // 读取配置：直接将 JS 对象转换为 JSON 字符串
                        let config_val = obj.get::<_, rquickjs::Value>("config");
                        if let Ok(cv) = config_val
                            && cv.is_object()
                        {
                            // 使用 QuickJS API 直接调用 JSON.stringify，不污染全局命名空间
                            let json_obj: rquickjs::Object = ctx
                                .globals()
                                .get("JSON")
                                .map_err(|e| format!("无法获取 JSON 对象: {}", e))?;
                            let stringify: rquickjs::Function = json_obj
                                .get("stringify")
                                .map_err(|e| format!("无法获取 JSON.stringify 函数: {}", e))?;
                            let json_str: String = stringify
                                .call((cv,))
                                .map_err(|e| format!("配置对象序列化失败: {}", e))?;
                            if json_str.len() > self.limits.max_config_bytes {
                                return Err(format!(
                                    "修改后的配置大小 ({} 字节) 超过限制 ({} 字节)",
                                    json_str.len(),
                                    self.limits.max_config_bytes
                                ));
                            }
                            let parsed = serde_json::from_str(&json_str)
                                .map_err(|e| format!("配置 JSON 解析失败: {}", e))?;
                            return Ok(Some(parsed));
                        }
                        return Ok(None);
                    }
                    Ok(None)
                }
                Err(e) => Err(format!("JS 执行错误: {}", e)),
            }
        });

        // 停止超时线程
        let duration_us = sandboxed.shutdown();
        let patches = collector.drain_patches();

        match result {
            Ok(modified_config) => {
                let mut script_logs = self.drain_logs(&script_logs);

                // 成功时追加日志
                script_logs.push(LogEntry {
                    level: LogLevel::Info,
                    message: format!("Script '{}' executed successfully", script_name),
                    timestamp: Utc::now(),
                });

                // 比较实际内容判断是否真正修改了配置
                let config_modified = modified_config
                    .as_ref()
                    .map(|modified| modified != config)
                    .unwrap_or(false);

                WriteScriptResult {
                    logs: script_logs,
                    duration_us,
                    success: true,
                    error: None,
                    patches,
                    modified_config,
                    config_modified,
                }
            }
            Err(msg) => {
                tracing::error!("Script '{}' failed: {}", script_name, msg);
                let mut script_logs = self.drain_logs(&script_logs);
                script_logs.push(LogEntry {
                    level: LogLevel::Error,
                    message: msg.clone(),
                    timestamp: Utc::now(),
                });
                WriteScriptResult {
                    logs: script_logs,
                    duration_us,
                    success: false,
                    error: Some(msg),
                    patches,
                    modified_config: None,
                    config_modified: false,
                }
            }
        }
    }

    /// 静态检查脚本（不执行）。
    ///
    /// 这一层只负责**提前给出清晰的错误**，不是安全边界。安全边界是：
    /// 1. QuickJS 本身不提供文件、网络、进程等宿主能力；
    /// 2. 运行前注入的加固脚本（`SANDBOX_HARDENING_JS`）移除并锁死
    ///    `eval`、各类 Function 构造器、`Reflect`、`Proxy` 等；
    /// 3. 内存、执行时间、调用栈限制。
    ///
    /// 检测项：
    /// - 纯代码（已去掉字符串和注释）中出现被禁止的标识符；
    /// - 以字面量方括号访问被禁止的属性（`this['eval']`）；
    /// - 用字符串拼接拼出被禁止的名字（`'ev' + 'al'`）；
    /// - 括号是否平衡、单行长度、明显的超大 `.repeat()` / `Array()`。
    ///
    /// 动态拼出的属性名（如 `[...].join('')`）无法静态识别，由运行时加固兜底。
    pub fn validate(&self, script: &str) -> std::result::Result<(), String> {
        // Size check
        if script.len() > self.limits.max_script_size_bytes {
            return Err(format!(
                "脚本大小超限: {} bytes > {} bytes",
                script.len(),
                self.limits.max_script_size_bytes
            ));
        }

        // 将 \uXXXX / \xXX 转义还原为实际字符后再检测，防止转义混淆。
        let script: Box<str> = preprocess_unicode_escapes(script).into_boxed_str();
        let script: &str = &script;

        // 去掉字符串字面量与注释后的"纯代码"。
        // 所有标识符级检测都只在纯代码上做：注释和普通字符串里出现
        // `process`、`import`、`exec` 等单词不再导致误拦截。
        let cleaned = strip_code_strings_and_comments(script);

        // ═══ Layer 1: 危险标识符（纯代码，整词匹配） ═══
        //
        // 只保留在 QuickJS 中真实存在、或能用于动态执行代码的名字。
        // `exec` / `spawn` / `fs.` / `path.` / `process` 等 Node.js 名称在本运行时
        // 并不存在，拦截它们只会误伤正常脚本（如 `re.exec(s)`、`p.path`），因此移除。
        // 真正的隔离由运行时加固（SANDBOX_HARDENING_JS）保证，本层仅为提前报错。
        const FORBIDDEN_TOKENS: &[(&str, &str)] = &[
            ("eval", "不允许使用 eval"),
            ("Function", "不允许使用 Function 构造器"),
            ("require", "不允许加载模块"),
            ("import", "不允许加载模块"),
            ("__proto__", "不允许访问 __proto__"),
            ("WebAssembly", "不允许使用 WebAssembly"),
            ("Reflect", "不允许使用 Reflect"),
        ];
        for &(token, hint) in FORBIDDEN_TOKENS {
            if contains_token_as_word(&cleaned, token) {
                return Err(format!("检测到被禁止的标识符 '{}': {}", token, hint));
            }
        }

        // ═══ Bracket balance check ═══
        {
            let mut parens: i32 = 0;
            let mut brackets: i32 = 0;
            let mut braces: i32 = 0;
            for (idx, ch) in cleaned.char_indices() {
                match ch {
                    '(' => parens += 1,
                    ')' => {
                        parens -= 1;
                        if parens < 0 {
                            return Err(format!("不平衡的圆括号: 在位置 {} 发现多余的 ')'", idx));
                        }
                    }
                    '[' => brackets += 1,
                    ']' => {
                        brackets -= 1;
                        if brackets < 0 {
                            return Err(format!("不平衡的方括号: 在位置 {} 发现多余的 ']'", idx));
                        }
                    }
                    '{' => braces += 1,
                    '}' => {
                        braces -= 1;
                        if braces < 0 {
                            return Err(format!("不平衡的花括号: 在位置 {} 发现多余的 '}}'", idx));
                        }
                    }
                    _ => {}
                }
            }
            if parens > 0 {
                return Err(format!("不平衡的圆括号: 缺少 {} 个 ')'", parens));
            }
            if brackets > 0 {
                return Err(format!("不平衡的方括号: 缺少 {} 个 ']'", brackets));
            }
            if braces > 0 {
                return Err(format!("不平衡的花括号: 缺少 {} 个 '}}'", braces));
            }
        }

        // ═══ Layer 2: 方括号字面量属性访问 ═══
        // 例如 this['eval']、obj["constructor"]。这里必须看原始脚本（含字符串）。
        static BRACKET_ACCESS: OnceLock<regex::Regex> = OnceLock::new();
        let bracket_access = BRACKET_ACCESS.get_or_init(|| {
            regex::Regex::new(
                r#"\[\s*(?:"|'|`)(?:eval|Function|require|import|__proto__|constructor|WebAssembly|Reflect)(?:"|'|`)\s*\]"#,
            )
            .expect("BRACKET_ACCESS regex compilation must succeed")
        });
        if bracket_access.is_match(script) {
            return Err("检测到以方括号访问被禁止的属性（如 this['eval']）".into());
        }

        // ═══ Layer 3: 字符串拼接构造被禁止的名字 ═══
        // 例如 'ev' + 'al'、`con` + `structor`。只检查拼接产生的结果本身，
        // 不再对整份脚本做整词扫描（那会把注释和普通字符串一并误拦）。
        static TEMPLATE_CONCAT: OnceLock<regex::Regex> = OnceLock::new();
        let template_concat = TEMPLATE_CONCAT.get_or_init(|| {
            regex::Regex::new(
                r#"(?:`[^`]{1,20}`|'[^']{1,20}'|"[^"]{1,20}")\s*\+\s*(?:`[^`]{1,20}`|'[^']{1,20}'|"[^"]{1,20}")"#
            ).expect("TEMPLATE_CONCAT regex compilation must succeed")
        });
        const CONCAT_TARGETS: &[&str] = &[
            "eval",
            "Function",
            "require",
            "import",
            "__proto__",
            "constructor",
            "WebAssembly",
            "Reflect",
        ];
        let mut merged_script = script.to_string();
        for _ in 0..10 {
            let Some(m) = template_concat.find(&merged_script) else {
                break;
            };
            let full_match = m.as_str().to_string();
            let concatenated: String = full_match
                .split('+')
                .map(|p| p.trim().trim_matches(|c| c == '`' || c == '\'' || c == '"'))
                .collect();
            if CONCAT_TARGETS
                .iter()
                .any(|t| contains_token_as_word(&concatenated, t))
            {
                return Err(format!(
                    "检测到通过字符串拼接构造被禁止的名字 '{}'",
                    concatenated
                ));
            }
            merged_script =
                merged_script.replacen(&full_match, &format!("\"{}\"", concatenated), 1);
        }

        // Single-line length check (prevent memory bombs)
        for line in script.lines() {
            if line.len() > self.limits.max_string_length {
                return Err(format!(
                    "单行超长: {} chars > {} chars",
                    line.len(),
                    self.limits.max_string_length
                ));
            }
        }

        // 预估拼接结果长度是否超过 max_string_length
        static REPEAT_PATTERN: OnceLock<regex::Regex> = OnceLock::new();
        let repeat_re = REPEAT_PATTERN.get_or_init(|| {
            regex::Regex::new(r#"\.repeat\(\s*(\d+)\s*\)"#)
                .expect("REPEAT_PATTERN regex compilation must succeed")
        });
        for cap in repeat_re.captures_iter(&cleaned) {
            if let Some(m) = cap.get(1)
                && let Ok(count) = m.as_str().parse::<usize>()
            {
                // .repeat(N) 的结果长度 = 基础字符串长度 × N
                // 保守估计：假设基础字符串至少 1 字符
                if count > self.limits.max_string_length {
                    return Err(format!(
                        "字符串 .repeat({}) 将产生超长结果 (> {} chars)",
                        count, self.limits.max_string_length
                    ));
                }
            }
        }

        static ARRAY_FILL_PATTERN: OnceLock<regex::Regex> = OnceLock::new();
        let array_fill_re = ARRAY_FILL_PATTERN.get_or_init(|| {
            regex::Regex::new(r#"Array\(\s*(\d+)\s*\)"#)
                .expect("ARRAY_FILL_PATTERN regex compilation must succeed")
        });
        for cap in array_fill_re.captures_iter(&cleaned) {
            if let Some(m) = cap.get(1)
                && let Ok(size) = m.as_str().parse::<usize>()
                && size > self.limits.max_string_length
            {
                return Err(format!(
                    "Array({}) 将分配超大数组 (> {} 元素)",
                    size, self.limits.max_string_length
                ));
            }
        }

        Ok(())
    }

    /// 获取当前限制配置
    pub fn limits(&self) -> &ScriptLimits {
        &self.limits
    }

    /// 获取当前执行上下文
    pub fn context(&self) -> &ScriptContext {
        &self.context
    }

    /// 获取当前沙箱配置
    pub fn sandbox_config(&self) -> &SandboxConfig {
        &self.sandbox
    }

    /// 构建一个错误结果的快捷方法
    fn error_result(&self, start: std::time::Instant, message: String) -> ScriptResult {
        ScriptResult {
            logs: vec![LogEntry {
                level: LogLevel::Error,
                message: message.clone(),
                timestamp: Utc::now(),
            }],
            duration_us: start.elapsed().as_micros().min(u64::MAX as u128) as u64,
            success: false,
            error: Some(message),
            patches: vec![],
        }
    }
}

impl Default for ScriptRuntime {
    fn default() -> Self {
        Self::new()
    }
}

// ══════════════════════════════════════════════════════════
// ══════════════════════════════════════════════════════════

/// 将 JavaScript 源代码中的 `\uXXXX` 和 `\xXX` 转义序列转换为实际 Unicode 字符。
///
/// 此预处理步骤防止攻击者通过 Unicode 转义绕过安全检查，例如：
/// - `\u0065val` → `eval`
/// - `\x65val` → `eval`
///
/// 注意：此函数仅处理字符串字面量和注释之外的转义序列。
/// 在字符串字面量内部的转义序列不应被转换（它们是合法的字符串内容）。
/// 但为了安全起见，我们对整个脚本进行转换——如果转换后的代码包含危险标识符，
/// 说明攻击者试图通过转义绕过检测。
fn preprocess_unicode_escapes(script: &str) -> String {
    let mut result = String::with_capacity(script.len());
    let chars: Vec<char> = script.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            // 双反斜杠 `\\` → 输出单个 `\`，跳过两个字符。
            // 这防止 `\\u0065val` 被错误转换为 `\eval`（应为 `\` + `u0065val`）。
            if chars[i + 1] == '\\' {
                result.push('\\');
                i += 2;
                continue;
            }
            if chars[i + 1] == 'u' && i + 5 < chars.len() {
                // \uXXXX 格式
                let hex: String = chars[i + 2..i + 6].iter().collect();
                if let Ok(code_point) = u32::from_str_radix(&hex, 16)
                    && let Some(c) = char::from_u32(code_point)
                {
                    result.push(c);
                    i += 6;
                    continue;
                }
            } else if chars[i + 1] == 'u' && i + 5 < chars.len() && chars[i + 2] == '{' {
                // \u{XXXXX} 格式（ES6 extended）
                let end_brace = chars[i + 3..].iter().position(|&c| c == '}');
                if let Some(pos) = end_brace {
                    let hex: String = chars[i + 3..i + 3 + pos].iter().collect();
                    if let Ok(code_point) = u32::from_str_radix(&hex, 16)
                        && let Some(c) = char::from_u32(code_point)
                    {
                        result.push(c);
                        i += 3 + pos + 1;
                        continue;
                    }
                }
            } else if chars[i + 1] == 'x' && i + 3 < chars.len() {
                // \xXX 格式
                let hex: String = chars[i + 2..i + 4].iter().collect();
                if let Ok(byte_val) = u8::from_str_radix(&hex, 16) {
                    result.push(byte_val as char);
                    i += 4;
                    continue;
                }
            }
        }
        result.push(chars[i]);
        i += 1;
    }

    result
}

// ══════════════════════════════════════════════════════════
// Lexical Security Helpers
// ══════════════════════════════════════════════════════════

/// Strip string literals and comments from JavaScript source code,
/// returning the "pure code" that contains only executable tokens.
///
/// This defeats obfuscation like:
/// ```javascript
/// const e = 'eval';   // 'eval' is inside a string → stripped
/// this[e]('...');      // e is a variable, but eval won't appear in cleaned output
/// // however: if someone writes `eval(...)` directly, it survives
/// ```
///
/// The key insight: after stripping strings/comments, any remaining
/// occurrence of `eval`/`Function` etc. means it's **actual code**, not
/// a string value.
/// Strip string literals, comments, template literals, and regex literals from JS source code.
///
/// Returns "pure code" with all string/comment content replaced by spaces.
/// This is the core of Layer 2 lexical analysis — after stripping,
/// any remaining occurrence of `eval`/`Function` etc. is **actual code**, not a string value.
///
/// ## Note on duplication
///
/// A similar function exists in `clash-prism-dsl/src/parser.rs` (`strip_strings_and_comments`).
/// The two implementations have intentional differences:
/// - **This version** (runtime.rs): Handles **regex literals** (`/pattern/flags`) because
///   script validation needs to detect dangerous content inside regex patterns too.
/// - **DSL version** (parser.rs): Uses `match` instead of `if` chains, no regex literal
///   handling (DSL expressions don't contain regex literals).
///
/// 未来可考虑将两套实现统一为一个共享模块中的函数，
/// 通过参数控制是否处理 regex literal，避免重复维护。
fn strip_code_strings_and_comments(code: &str) -> String {
    let mut result = String::with_capacity(code.len());
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        // Single-line comment
        if i + 1 < chars.len() && chars[i] == '/' && chars[i + 1] == '/' {
            // Skip until end of line
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }

        // Multi-line comment
        if i + 1 < chars.len() && chars[i] == '/' && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i += 2; // skip */
            continue;
        }

        // String literal (single-quote)
        if chars[i] == '\'' || chars[i] == '"' {
            let quote = chars[i];
            i += 1;
            // Replace string content with spaces (preserve length for position accuracy)
            result.push(' ');
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    result.push(' '); // escaped char
                    i += 2;
                    continue;
                }
                if chars[i] == quote {
                    i += 1; // closing quote
                    break;
                }
                result.push(' ');
                i += 1;
            }
            result.push(' ');
            continue;
        }

        // Template literal (backtick)
        if chars[i] == '`' {
            i += 1;
            result.push(' ');
            let mut template_depth: u32 = 0;
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    result.push(' ');
                    i += 2;
                    continue;
                }
                // 进入 ${ 时增加深度
                if chars[i] == '$' && i + 1 < chars.len() && chars[i + 1] == '{' {
                    template_depth += 1;
                    result.push(' ');
                    result.push(' ');
                    i += 2;
                    continue;
                }
                // } 减少深度，仅当 depth > 0 时（避免匹配普通对象字面量）
                if chars[i] == '}' && template_depth > 0 {
                    template_depth -= 1;
                    result.push(' ');
                    i += 1;
                    continue;
                }
                // 仅当不在 ${} 内时，反引号才结束模板字面量
                if chars[i] == '`' && template_depth == 0 {
                    i += 1;
                    break;
                }
                result.push(' ');
                i += 1;
            }
            result.push(' ');
            continue;
        }

        // Regular expression literal
        if chars[i] == '/'
            && !result.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == ')')
        {
            i += 1;
            result.push(' ');
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    result.push(' ');
                    i += 2;
                    continue;
                }
                if chars[i] == '/' {
                    i += 1;
                    // Check for flags (g, i, m, s, u, y)
                    while i < chars.len() && matches!(chars[i], 'g' | 'i' | 'm' | 's' | 'u' | 'y') {
                        result.push(' ');
                        i += 1;
                    }
                    break;
                }
                result.push(' ');
                i += 1;
            }
            result.push(' ');
            continue;
        }

        result.push(chars[i]);
        i += 1;
    }

    result
}

/// Check whether `token` appears as a whole word (identifier boundary)
/// in the given text.
///
/// A "word" is defined as being preceded/followed by non-identifier characters.
/// JavaScript identifier characters: `[a-zA-Z0-9_$]`.
///
/// Uses byte-level operations throughout to avoid byte-offset vs char-index
/// confusion with non-ASCII text (e.g. Chinese characters are multi-byte).
fn contains_token_as_word(text: &str, token: &str) -> bool {
    let text_bytes = text.as_bytes();
    let token_bytes = token.as_bytes();
    let mut search_start = 0;

    while search_start <= text_bytes.len().saturating_sub(token_bytes.len()) {
        if let Some(pos) = text_bytes[search_start..]
            .windows(token_bytes.len())
            .position(|w| w == token_bytes)
        {
            let abs_pos = search_start + pos;
            let end_pos = abs_pos + token_bytes.len();

            // Check character boundary before token
            let valid_before = if abs_pos == 0 {
                true
            } else {
                let before = text_bytes[abs_pos - 1];
                !is_id_byte(before)
            };

            // Check character boundary after token
            let valid_after = if end_pos >= text_bytes.len() {
                true
            } else {
                let after = text_bytes[end_pos];
                !is_id_byte(after)
            };

            if valid_before && valid_after {
                return true;
            }

            search_start = abs_pos + 1;
        } else {
            break;
        }
    }
    false
}

/// Check if a byte is an identifier character (ASCII only).
/// Used by `contains_token_as_word` for byte-level word-boundary detection,
/// avoiding byte-offset vs char-index confusion with non-ASCII text.
fn is_id_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::ScriptLimits;

    // ═══ Layer 1: Raw substring check ═══

    #[test]
    fn validate_rejects_eval() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("eval('x')").is_err());
    }

    #[test]
    fn validate_rejects_require() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("require('fs')").is_err());
    }

    #[test]
    fn validate_rejects_new_function() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("new Function('return 1')").is_err());
    }

    #[test]
    fn validate_rejects_import_with_space() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("import('fs')").is_err());
    }

    // ═══ Layer 2: Lexical token analysis ═══

    #[test]
    fn process_is_not_reachable_at_runtime() {
        // `process` 不存在于 QuickJS；静态检查不再拦截这个常见单词，
        // 但运行时访问会直接抛错。
        let rt = ScriptRuntime::new();
        assert!(rt.validate("process.exit()").is_ok());
        let r = rt.execute("process.exit()", "t", &serde_json::json!({}));
        assert!(!r.success);
    }

    #[test]
    fn validate_rejects_globalthis() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("globalThis.eval").is_err());
    }

    #[test]
    fn validate_rejects_tab_after_import() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("import\t('fs')").is_err());
    }

    #[test]
    fn validate_rejects_require_in_assignment() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("const fs = require('fs')").is_err());
    }

    #[test]
    fn validate_rejects_eval_after_comment() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("// comment\neval('x')").is_err());
    }

    #[test]
    fn validate_allows_eval_inside_string_data() {
        let rt = ScriptRuntime::new();
        // 字符串里出现 eval 只是数据，不是代码；静态检查放行，
        // 运行时 globalThis[e] 也拿不到任何东西。
        let result = rt.validate("const e = 'eval'; e");
        assert!(
            result.is_ok(),
            "a string containing 'eval' is data, not code"
        );
    }

    // ═══ Layer 3: Bracket-access property detection ═══

    #[test]
    fn validate_rejects_bracket_access_eval() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("this[\"eval\"]").is_err());
    }

    // ═══ Layer 4: Template literal construction ═══

    #[test]
    fn validate_rejects_template_literal_construction() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("`ev` + `al`").is_err());
    }

    // ═══ Safe code should pass ═══

    #[test]
    fn validate_allows_safe_math() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("1 + 2").is_ok());
    }

    #[test]
    fn validate_allows_safe_string() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("'hello'.toUpperCase()").is_ok());
    }

    #[test]
    fn validate_allows_variable_declaration() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("let x = 42").is_ok());
    }

    // ═══ Construction & limits ═══

    #[test]
    fn new_runtime_has_default_limits() {
        let rt = ScriptRuntime::new();
        let limits = rt.limits();
        assert_eq!(limits.max_execution_time_ms, 5_000);
        assert_eq!(limits.max_memory_bytes, 50 * 1024 * 1024);
    }

    #[test]
    fn with_limits_custom_limits() {
        let custom = ScriptLimits {
            max_execution_time_ms: 1_000,
            max_memory_bytes: 1024,
            max_output_size_bytes: 512,
            max_log_entries: 10,
            max_script_size_bytes: 2048,
            max_config_bytes: 5 * 1024 * 1024,
            max_string_length: 256,
            max_loop_iterations: 50_000,
            max_recursion_depth: 16,
        };
        let rt = ScriptRuntime::with_limits(custom.clone());
        assert_eq!(rt.limits().max_execution_time_ms, 1_000);
        assert_eq!(rt.limits().max_memory_bytes, 1024);
        assert_eq!(rt.limits().max_loop_iterations, 50_000);
        assert_eq!(rt.limits().max_recursion_depth, 16);
    }

    #[test]
    fn script_limits_default_all_8_fields() {
        let limits = ScriptLimits::default();
        assert_eq!(limits.max_execution_time_ms, 5_000);
        assert_eq!(limits.max_memory_bytes, 50 * 1024 * 1024);
        assert_eq!(limits.max_output_size_bytes, 1024 * 1024);
        assert_eq!(limits.max_log_entries, 500);
        assert_eq!(limits.max_script_size_bytes, 10 * 1024 * 1024);
        assert_eq!(limits.max_string_length, 1024 * 1024);
        assert_eq!(limits.max_loop_iterations, 100_000);
        assert_eq!(limits.max_recursion_depth, 32);
    }

    // ═══ Adversarial edge cases ═══

    #[test]
    fn validate_rejects_script_too_large() {
        let custom = ScriptLimits {
            max_script_size_bytes: 10,
            ..ScriptLimits::default()
        };
        let rt = ScriptRuntime::with_limits(custom);
        let big_script = "12345678901"; // 11 bytes > 10
        let err = rt.validate(big_script).unwrap_err();
        assert!(err.contains("脚本大小超限"));
    }

    #[test]
    fn validate_rejects_line_too_long() {
        let custom = ScriptLimits {
            max_string_length: 5,
            ..ScriptLimits::default()
        };
        let rt = ScriptRuntime::with_limits(custom);
        let long_line = "123456"; // 6 chars > 5
        let err = rt.validate(long_line).unwrap_err();
        assert!(err.contains("单行超长"));
    }

    #[test]
    fn validate_rejects_constructor_bracket() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("constructor['eval']").is_err());
    }

    #[test]
    fn validate_rejects_proto() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("__proto__").is_err());
    }

    #[test]
    fn spawn_fails_at_runtime() {
        let rt = ScriptRuntime::new();
        let r = rt.execute("spawn('ls')", "t", &serde_json::json!({}));
        assert!(!r.success);
    }

    #[test]
    fn exec_fails_at_runtime() {
        let rt = ScriptRuntime::new();
        let r = rt.execute("exec('whoami')", "t", &serde_json::json!({}));
        assert!(!r.success);
    }

    #[test]
    fn validate_rejects_webassembly() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("WebAssembly.compile(bytes)").is_err());
    }

    #[test]
    fn dlopen_fails_at_runtime() {
        let rt = ScriptRuntime::new();
        let r = rt.execute("process.dlopen(module)", "t", &serde_json::json!({}));
        assert!(!r.success);
    }

    #[test]
    fn validate_allows_safe_computation() {
        let rt = ScriptRuntime::new();
        let safe = r#"
            let sum = 0;
            for (let i = 0; i < 10; i++) {
                sum += i;
            }
            let result = sum * 2;
        "#;
        assert!(rt.validate(safe).is_ok());
    }

    #[test]
    fn validate_allows_array_operations() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("[1, 2, 3].map(x => x * 2)").is_ok());
    }

    #[test]
    fn validate_rejects_multiline_comment_obfuscated_eval() {
        let rt = ScriptRuntime::new();
        // eval hidden inside a multi-line comment should be stripped
        // but eval after the comment should be caught
        assert!(rt.validate("/* eval is safe here */\neval('x')").is_err());
    }

    #[test]
    fn validate_rejects_double_quote_bracket_access() {
        let rt = ScriptRuntime::new();
        assert!(rt.validate("this['Function']").is_err());
    }

    #[test]
    fn default_runtime_uses_strict_sandbox() {
        let rt = ScriptRuntime::new();
        let sb = rt.sandbox_config();
        assert!(!sb.allow_network);
        assert!(!sb.allow_filesystem);
        assert!(!sb.allow_child_process);
        assert!(!sb.allow_workers);
    }
}
