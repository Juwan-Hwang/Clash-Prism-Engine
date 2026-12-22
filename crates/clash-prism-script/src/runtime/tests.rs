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
