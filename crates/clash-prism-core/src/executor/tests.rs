use super::*;
use crate::ir::{CompiledPredicate, Patch, PatchOp, SubOp};
use crate::scope::Scope;
use crate::source::{PatchSource, SourceKind};

fn make_set_default_patch(path: &str, value: serde_json::Value) -> Patch {
    Patch::new(
        PatchSource {
            kind: SourceKind::Builtin,
            file: None,
            line: None,
            plugin_id: None,
        },
        Scope::Global,
        path.to_string(),
        PatchOp::SetDefault,
        value,
    )
}

/// §2.7 边界测试：字段不存在时应注入默认值
#[test]
fn test_set_default_field_not_exists() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({});
    let patch = make_set_default_patch("dns", serde_json::json!({"enable": true}));

    let result = executor.execute_owned(config.clone(), &[patch]).unwrap();
    assert!(executor.traces.last().unwrap().condition_matched);
    assert_eq!(result["dns"]["enable"], true);
}

/// §2.7 边界测试：字段为 null 时应注入默认值
#[test]
fn test_set_default_field_is_null() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"dns": null});
    let patch = make_set_default_patch("dns", serde_json::json!({"enable": true}));

    let result = executor.execute_owned(config.clone(), &[patch]).unwrap();
    assert!(executor.traces.last().unwrap().condition_matched);
    assert_eq!(result["dns"]["enable"], true);
}

/// §2.7 边界测试：空数组 [] 不触发默认值注入（核心边界！）
#[test]
fn test_set_default_empty_array_no_trigger() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"rules": []});
    let patch = make_set_default_patch("rules", serde_json::json!(["MATCH,DIRECT"]));

    let _result = executor.execute_owned(config.clone(), &[patch]).unwrap();
    // 空数组是有效值，不应触发注入（modified=0, added=0 表示未触发）
    assert_eq!(executor.traces.last().unwrap().summary.modified, 0);
    assert_eq!(executor.traces.last().unwrap().summary.added, 0);
}

/// §2.7 边界测试：空字典 {} 不触发默认值注入（核心边界！）
#[test]
fn test_set_default_empty_object_no_trigger() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"dns": {}});
    let patch = make_set_default_patch(
        "dns",
        serde_json::json!({"enable": true, "enhanced-mode": "fake-ip"}),
    );

    let _result = executor.execute_owned(config.clone(), &[patch]).unwrap();
    // 空字典是有效值，不应触发注入（modified=0, added=0 表示未触发）
    assert_eq!(executor.traces.last().unwrap().summary.modified, 0);
    assert_eq!(executor.traces.last().unwrap().summary.added, 0);
}

/// §2.7 边界测试：已有非空值时不覆盖
#[test]
fn test_set_default_existing_value_no_override() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"dns": {"enable": false, "enhanced-mode": "redir-host"}});
    let patch = make_set_default_patch(
        "dns",
        serde_json::json!({"enable": true, "enhanced-mode": "fake-ip"}),
    );

    let result = executor.execute_owned(config.clone(), &[patch]).unwrap();
    // 原有值应保留
    assert_eq!(result["dns"]["enable"], false);
    assert_eq!(result["dns"]["enhanced-mode"], "redir-host");
}

// ══════════════════════════════════════════════════════════
// deep_merge_json 测试
// ══════════════════════════════════════════════════════════

#[test]
fn test_deep_merge_basic() {
    let mut base = serde_json::json!({"a": 1, "b": 2});
    let overlay = serde_json::json!({"c": 3, "d": 4});
    deep_merge_json(&mut base, &overlay);
    assert_eq!(base["a"], 1);
    assert_eq!(base["b"], 2);
    assert_eq!(base["c"], 3);
    assert_eq!(base["d"], 4);
}

#[test]
fn test_deep_merge_nested_object() {
    let mut base = serde_json::json!({"dns": {"enable": false, "port": 53}});
    let overlay = serde_json::json!({"dns": {"enable": true, "nameservers": ["8.8.8.8"]}});
    deep_merge_json(&mut base, &overlay);
    assert_eq!(base["dns"]["enable"], true); // overwritten
    assert_eq!(base["dns"]["port"], 53); // preserved
    assert_eq!(base["dns"]["nameservers"][0], "8.8.8.8"); // added
}

#[test]
fn test_deep_merge_array_replacement() {
    // Arrays are replaced, not concatenated
    let mut base = serde_json::json!({"rules": ["a", "b"]});
    let overlay = serde_json::json!({"rules": ["c", "d", "e"]});
    deep_merge_json(&mut base, &overlay);
    assert_eq!(base["rules"].as_array().unwrap().len(), 3);
    assert_eq!(base["rules"][0], "c");
}

#[test]
fn test_deep_merge_null_overwrites_value() {
    // null in overlay replaces the base value (it's a valid JSON value)
    let mut base = serde_json::json!({"key": "value"});
    let overlay = serde_json::json!({"key": serde_json::Value::Null});
    deep_merge_json(&mut base, &overlay);
    assert!(base["key"].is_null());
}

#[test]
fn test_deep_merge_scalar_replaces_object() {
    let mut base = serde_json::json!({"key": {"nested": true}});
    let overlay = serde_json::json!({"key": "now-a-string"});
    deep_merge_json(&mut base, &overlay);
    assert_eq!(base["key"], "now-a-string");
}

#[test]
fn test_deep_merge_object_replaces_scalar() {
    let mut base = serde_json::json!({"key": "a-string"});
    let overlay = serde_json::json!({"key": {"nested": true}});
    deep_merge_json(&mut base, &overlay);
    assert_eq!(base["key"]["nested"], true);
}

#[test]
fn test_deep_merge_empty_overlay_no_change() {
    let mut base = serde_json::json!({"a": 1, "b": 2});
    let overlay = serde_json::json!({});
    deep_merge_json(&mut base, &overlay);
    assert_eq!(base["a"], 1);
    assert_eq!(base["b"], 2);
}

// ══════════════════════════════════════════════════════════
// count_merge_diff 测试
// ══════════════════════════════════════════════════════════

#[test]
fn test_count_merge_diff_no_changes() {
    let base = serde_json::json!({"a": 1, "b": 2, "c": 3});
    let merged = base.clone();
    let (modified, total) = count_merge_diff(&base, &merged);
    assert_eq!(modified, 0);
    assert_eq!(total, 3);
}

#[test]
fn test_count_merge_diff_partial_changes() {
    let base = serde_json::json!({"a": 1, "b": 2, "c": 3});
    let merged = serde_json::json!({"a": 1, "b": 99, "c": 3, "d": 4});
    let (modified, total) = count_merge_diff(&base, &merged);
    assert_eq!(modified, 2); // b changed + d added
    assert_eq!(total, 4);
}

#[test]
fn test_count_merge_diff_all_new_keys() {
    let base = serde_json::json!({});
    let merged = serde_json::json!({"x": 1, "y": 2});
    let (modified, total) = count_merge_diff(&base, &merged);
    assert_eq!(modified, 2);
    assert_eq!(total, 2);
}

#[test]
fn test_count_merge_diff_non_object() {
    let base = serde_json::json!("old");
    let merged = serde_json::json!("new");
    let (modified, total) = count_merge_diff(&base, &merged);
    assert_eq!(modified, 1);
    assert_eq!(total, 1);
}

#[test]
fn test_count_merge_diff_non_object_same() {
    let base = serde_json::json!(42);
    let merged = serde_json::json!(42);
    let (modified, total) = count_merge_diff(&base, &merged);
    assert_eq!(modified, 0);
    assert_eq!(total, 0);
}

// ══════════════════════════════════════════════════════════
// profile_matches 测试 (wildcard / exact / regex)
// ══════════════════════════════════════════════════════════

#[test]
fn test_profile_matches_exact() {
    assert!(PatchExecutor::profile_matches("hello", "hello"));
    assert!(!PatchExecutor::profile_matches("hello", "world"));
}

#[test]
fn test_profile_matches_star_matches_anything() {
    assert!(PatchExecutor::profile_matches("anything", "*"));
    assert!(PatchExecutor::profile_matches("", "*"));
    assert!(PatchExecutor::profile_matches("some.long.domain.name", "*"));
}

#[test]
fn test_profile_matches_domain_prefix() {
    assert!(PatchExecutor::profile_matches("DOMAIN-KEYWORD", "DOMAIN-*"));
    assert!(PatchExecutor::profile_matches("DOMAIN-SUFFIX", "DOMAIN-*"));
    assert!(!PatchExecutor::profile_matches(
        "domain-lowercase",
        "DOMAIN-*"
    )); // case-sensitive
}

#[test]
fn test_profile_matches_subdomain_pattern() {
    assert!(PatchExecutor::profile_matches(
        "www.google.com",
        "*.google.com"
    ));
    assert!(PatchExecutor::profile_matches(
        "mail.google.com",
        "*.google.com"
    ));
    assert!(!PatchExecutor::profile_matches(
        "google.com",
        "*.google.com"
    ));
    assert!(!PatchExecutor::profile_matches(
        "notgoogle.com",
        "*.google.com"
    ));
}

#[test]
fn test_profile_matches_question_mark() {
    assert!(PatchExecutor::profile_matches("abc", "a?c"));
    assert!(PatchExecutor::profile_matches("axc", "a?c"));
    assert!(!PatchExecutor::profile_matches("abbc", "a?c"));
}

#[test]
fn test_profile_matches_multiple_stars() {
    assert!(PatchExecutor::profile_matches("a-b-c", "*-*-*"));
    assert!(PatchExecutor::profile_matches("x-y-z", "*-*-*"));
}

#[test]
fn test_profile_matches_plain_exact_only() {
    // plain mode uses exact match, NOT substring
    assert!(PatchExecutor::profile_matches("mihomo", "mihomo"));
    assert!(!PatchExecutor::profile_matches("mihomo-core", "mihomo")); // no substring
    assert!(!PatchExecutor::profile_matches(
        "prefix-mihomo-suffix",
        "mihomo"
    )); // no substring
    assert!(!PatchExecutor::profile_matches("clash", "mihomo"));
}

#[test]
fn test_profile_matches_full_regex() {
    assert!(PatchExecutor::profile_matches("proxy-123", r"/proxy-\d+/"));
    assert!(!PatchExecutor::profile_matches("proxy-abc", r"/proxy-\d+/"));
}

#[test]
fn test_profile_matches_invalid_regex_returns_false() {
    // invalid regex returns false (no silent fallback to substring)
    assert!(!PatchExecutor::profile_matches("hello[world", "[world"));
}

// ══════════════════════════════════════════════════════════
// validate_transform_results 测试
// ══════════════════════════════════════════════════════════

#[test]
fn test_validate_transform_results_valid_no_warnings() {
    let original =
        vec![serde_json::json!({"name": "p1", "type": "ss", "server": "1.1.1.1", "port": 443})];
    let results = vec![
        serde_json::json!({"name": "p1-mod", "type": "ss", "server": "2.2.2.2", "port": 8080}),
    ];
    let warnings = validate_transform_results(&original, &results);
    assert!(warnings.is_empty());
}

#[test]
fn test_validate_transform_results_missing_name() {
    let original = vec![serde_json::json!({"name": "p1"})];
    let results = vec![serde_json::json!({"type": "ss"})]; // missing name
    let warnings = validate_transform_results(&original, &results);
    assert!(!warnings.is_empty());
    assert!(warnings.iter().any(|w| w.field == "name"));
}

#[test]
fn test_validate_transform_results_missing_type() {
    let original = vec![serde_json::json!({"name": "p1"})];
    let results = vec![serde_json::json!({"name": "p1"})]; // missing type
    let warnings = validate_transform_results(&original, &results);
    assert!(warnings.iter().any(|w| w.field == "type"));
}

#[test]
fn test_validate_transform_results_missing_server_and_port() {
    let original = vec![serde_json::json!({"name": "p1"})];
    let results = vec![serde_json::json!({"name": "p1", "type": "ss"})];
    let warnings = validate_transform_results(&original, &results);
    assert!(warnings.iter().any(|w| w.field == "server"));
    assert!(warnings.iter().any(|w| w.field == "port"));
}

#[test]
fn test_validate_transform_results_empty_no_warnings() {
    let original = vec![];
    let results = vec![];
    let warnings = validate_transform_results(&original, &results);
    assert!(warnings.is_empty());
}

#[test]
fn test_validate_transform_results_hint_contains_spread() {
    let original = vec![serde_json::json!({"name": "p1"})];
    let results = vec![serde_json::json!({"name": "new-name"})];
    let warnings = validate_transform_results(&original, &results);
    assert!(!warnings.is_empty());
    assert!(warnings[0].hint.contains("spread"));
}

// ══════════════════════════════════════════════════════════
// ExecutionContext 测试
// ══════════════════════════════════════════════════════════

#[test]
fn test_execution_context_defaults() {
    let ctx = ExecutionContext::default();
    assert!(ctx.core_type.is_none());
    assert!(ctx.platform.is_none());
    assert!(ctx.profile_name.is_none());
    assert!(ctx.ssid.is_none());
}

#[test]
fn test_execution_context_with_values() {
    let ctx = ExecutionContext {
        core_type: Some("mihomo".into()),
        platform: Some("macos".into()),
        profile_name: Some("work".into()),
        ssid: Some("HomeWiFi".into()),
    };
    assert_eq!(ctx.core_type.as_deref(), Some("mihomo"));
    assert_eq!(ctx.platform.as_deref(), Some("macos"));
    assert_eq!(ctx.profile_name.as_deref(), Some("work"));
    assert_eq!(ctx.ssid.as_deref(), Some("HomeWiFi"));
}

#[test]
fn test_execution_context_clone() {
    let ctx = ExecutionContext {
        core_type: Some("clash".into()),
        platform: None,
        profile_name: Some("home".into()),
        ssid: None,
    };
    let cloned = ctx.clone();
    assert_eq!(cloned.core_type, ctx.core_type);
    assert_eq!(cloned.profile_name, ctx.profile_name);
    assert_eq!(cloned.platform, ctx.platform);
    assert_eq!(cloned.ssid, ctx.ssid);
}

// ══════════════════════════════════════════════════════════
// PatchExecutor 构造器
// ══════════════════════════════════════════════════════════

#[test]
fn test_executor_new_empty_traces() {
    let executor = PatchExecutor::new();
    assert!(executor.traces.is_empty());
    assert!(executor.context.core_type.is_none());
}

#[test]
fn test_executor_with_context() {
    let ctx = ExecutionContext {
        core_type: Some("mihomo".into()),
        platform: Some("linux".into()),
        profile_name: Some("prod".into()),
        ssid: None,
    };
    let executor = PatchExecutor::with_context(ctx);
    assert_eq!(executor.context.core_type.as_deref(), Some("mihomo"));
    assert_eq!(executor.context.platform.as_deref(), Some("linux"));
    assert_eq!(executor.context.profile_name.as_deref(), Some("prod"));
}

#[test]
fn test_executor_default_trait() {
    let executor = PatchExecutor::default();
    assert!(executor.traces.is_empty());
}

// ══════════════════════════════════════════════════════════
// DeepMerge 执行测试
// ══════════════════════════════════════════════════════════

fn make_deep_merge_patch(path: &str, value: serde_json::Value) -> Patch {
    Patch::new(
        PatchSource {
            kind: SourceKind::Builtin,
            file: None,
            line: None,
            plugin_id: None,
        },
        Scope::Global,
        path.to_string(),
        PatchOp::DeepMerge,
        value,
    )
}

#[test]
fn test_execute_deep_merge_creates_new_key() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({});
    let patch = make_deep_merge_patch("dns", serde_json::json!({"enable": true}));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(result["dns"]["enable"], true);
}

#[test]
fn test_execute_deep_merge_merges_nested() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"dns": {"port": 53}});
    let patch = make_deep_merge_patch("dns", serde_json::json!({"enable": true}));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(result["dns"]["port"], 53);
    assert_eq!(result["dns"]["enable"], true);
}

// ══════════════════════════════════════════════════════════
// Append 执行测试
// ══════════════════════════════════════════════════════════

fn make_append_patch(path: &str, value: serde_json::Value) -> Patch {
    Patch::new(
        PatchSource {
            kind: SourceKind::Builtin,
            file: None,
            line: None,
            plugin_id: None,
        },
        Scope::Global,
        path.to_string(),
        PatchOp::Append,
        value,
    )
}

#[test]
fn test_execute_append_to_array() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"rules": ["MATCH,DIRECT"]});
    let patch = make_append_patch("rules", serde_json::json!(["DOMAIN,example.com,DIRECT"]));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(result["rules"].as_array().unwrap().len(), 2);
    assert_eq!(result["rules"][1], "DOMAIN,example.com,DIRECT");
}

#[test]
fn test_execute_append_to_nonexistent_array() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({});
    let patch = make_append_patch("rules", serde_json::json!(["RULE"]));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    // Path doesn't exist → append is a no-op (result 中无 rules 字段)
    assert!(result.get("rules").is_none());
    assert_eq!(
        executor.traces[0].summary.added, 0,
        "路径不存在时 added 应为 0"
    );
}

// ══════════════════════════════════════════════════════════
// Prepend 执行测试
// ══════════════════════════════════════════════════════════

fn make_prepend_patch(path: &str, value: serde_json::Value) -> Patch {
    Patch::new(
        PatchSource {
            kind: SourceKind::Builtin,
            file: None,
            line: None,
            plugin_id: None,
        },
        Scope::Global,
        path.to_string(),
        PatchOp::Prepend,
        value,
    )
}

#[test]
fn test_execute_prepend_to_array() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"rules": ["MATCH,DIRECT"]});
    let patch = make_prepend_patch("rules", serde_json::json!(["DOMAIN,example.com,DIRECT"]));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(result["rules"].as_array().unwrap().len(), 2);
    assert_eq!(result["rules"][0], "DOMAIN,example.com,DIRECT");
    assert_eq!(result["rules"][1], "MATCH,DIRECT");
}

// ══════════════════════════════════════════════════════════
// Override 执行测试
// ══════════════════════════════════════════════════════════

fn make_override_patch(path: &str, value: serde_json::Value) -> Patch {
    Patch::new(
        PatchSource {
            kind: SourceKind::Builtin,
            file: None,
            line: None,
            plugin_id: None,
        },
        Scope::Global,
        path.to_string(),
        PatchOp::Override,
        value,
    )
}

#[test]
fn test_execute_override_replaces_value() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"dns": {"enable": false, "port": 53}});
    let patch = make_override_patch("dns", serde_json::json!({"enable": true}));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(result["dns"]["enable"], true);
    // port should be gone since Override replaces the entire value
    assert!(result["dns"].get("port").is_none());
}

// ══════════════════════════════════════════════════════════
// 条件匹配测试
// ══════════════════════════════════════════════════════════

#[test]
fn test_global_scope_always_matches() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({});
    let patch = make_deep_merge_patch("dns", serde_json::json!({"enable": true}));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(result["dns"]["enable"], true);
    assert!(executor.traces[0].condition_matched);
}

#[test]
fn test_scoped_disabled_never_matches() {
    let ctx = ExecutionContext::default();
    let mut executor = PatchExecutor::with_context(ctx);
    let config = serde_json::json!({});
    let patch = Patch::new(
        PatchSource {
            kind: SourceKind::Builtin,
            file: None,
            line: None,
            plugin_id: None,
        },
        Scope::Scoped {
            profile: None,
            platform: None,
            core: None,
            time_range: None,
            enabled: Some(false),
            ssid: None,
        },
        "dns",
        PatchOp::DeepMerge,
        serde_json::json!({"enable": true}),
    );
    let result = executor.execute_owned(config, &[patch]).unwrap();
    // Patch should be skipped
    assert!(result.get("dns").is_none());
    assert!(!executor.traces[0].condition_matched);
}

// ══════════════════════════════════════════════════════════
// 多 Patch 顺序执行测试
// ══════════════════════════════════════════════════════════

#[test]
fn test_multiple_patches_execute_in_order() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"dns": {"port": 53}});
    let patches = vec![
        make_deep_merge_patch("dns", serde_json::json!({"enable": true})),
        make_deep_merge_patch("dns", serde_json::json!({"enhanced-mode": "fake-ip"})),
    ];
    let result = executor.execute_owned(config, &patches).unwrap();
    assert_eq!(result["dns"]["port"], 53);
    assert_eq!(result["dns"]["enable"], true);
    assert_eq!(result["dns"]["enhanced-mode"], "fake-ip");
    assert_eq!(executor.traces.len(), 2);
}

#[test]
fn test_execute_clears_previous_traces() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({});
    let patch = make_deep_merge_patch("a", serde_json::json!(1));
    executor
        .execute_owned(config.clone(), std::slice::from_ref(&patch))
        .unwrap();
    assert_eq!(executor.traces.len(), 1);

    // Second execution should clear previous traces
    executor.execute_owned(config.clone(), &[patch]).unwrap();
    assert_eq!(executor.traces.len(), 1);
}

// ══════════════════════════════════════════════════════════
// 边界测试 — 刁难、临界、对抗性情况
// ══════════════════════════════════════════════════════════

fn make_filter_patch(path: &str, expr: &str) -> Patch {
    Patch::new(
        PatchSource {
            kind: SourceKind::Builtin,
            file: None,
            line: None,
            plugin_id: None,
        },
        Scope::Global,
        path.to_string(),
        PatchOp::Filter {
            expr: CompiledPredicate::new(expr, vec![]),
        },
        serde_json::Value::Null,
    )
}

fn make_transform_patch(path: &str, expr: &str) -> Patch {
    Patch::new(
        PatchSource {
            kind: SourceKind::Builtin,
            file: None,
            line: None,
            plugin_id: None,
        },
        Scope::Global,
        path.to_string(),
        PatchOp::Transform {
            expr: CompiledPredicate::new(expr, vec![]),
        },
        serde_json::Value::Null,
    )
}

fn make_remove_patch(path: &str, expr: &str) -> Patch {
    Patch::new(
        PatchSource {
            kind: SourceKind::Builtin,
            file: None,
            line: None,
            plugin_id: None,
        },
        Scope::Global,
        path.to_string(),
        PatchOp::Remove {
            expr: CompiledPredicate::new(expr, vec![]),
        },
        serde_json::Value::Null,
    )
}

fn make_composite_patch(path: &str, sub_ops: Vec<SubOp>) -> Patch {
    let primary_op = sub_ops
        .first()
        .map(|s| s.op.clone())
        .unwrap_or(PatchOp::DeepMerge);
    let primary_val = sub_ops
        .first()
        .map(|s| s.value.clone())
        .unwrap_or(serde_json::Value::Null);
    Patch::new(
        PatchSource {
            kind: SourceKind::Builtin,
            file: None,
            line: None,
            plugin_id: None,
        },
        Scope::Global,
        path.to_string(),
        primary_op,
        primary_val,
    )
    .with_sub_ops(sub_ops)
    .unwrap()
}

/// 1. 空 patches 列表执行，验证配置不变
#[test]
fn test_empty_patches_execution() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"dns": {"enable": true}, "rules": ["MATCH,DIRECT"]});
    let original = config.clone();
    let result = executor.execute_owned(config, &[]).unwrap();
    assert_eq!(result, original, "空 patches 列表不应修改配置");
    assert!(executor.traces.is_empty(), "空 patches 应产生 0 条 trace");
}

/// 2. 嵌套路径的深度合并（如 "dns.nameserver"）
#[test]
fn test_nested_path_deep_merge() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({
        "dns": {
            "enable": true,
            "port": 53
        }
    });
    let patch = make_deep_merge_patch("dns.nameserver", serde_json::json!(["8.8.8.8", "1.1.1.1"]));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(result["dns"]["enable"], true, "原有字段应保留");
    assert_eq!(result["dns"]["port"], 53, "原有字段应保留");
    assert_eq!(result["dns"]["nameserver"].as_array().unwrap().len(), 2);
    assert_eq!(result["dns"]["nameserver"][0], "8.8.8.8");
    assert_eq!(result["dns"]["nameserver"][1], "1.1.1.1");
}

/// 3. 对不存在的路径执行 override，验证创建该路径
#[test]
fn test_override_on_nonexistent_path() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"dns": {"enable": true}});
    let patch = make_override_patch("tun.stack", serde_json::json!("mixed"));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(result["tun"]["stack"], "mixed", "不存在的嵌套路径应被创建");
    assert_eq!(result["dns"]["enable"], true, "无关字段不受影响");
}

/// 4. 过滤器匹配所有元素，验证无删除
#[test]
fn test_filter_all_match() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({
        "proxies": [
            {"name": "a", "type": "ss"},
            {"name": "b", "type": "ss"},
            {"name": "c", "type": "ss"}
        ]
    });
    let patch = make_filter_patch("proxies", "p.type == 'ss'");
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(
        result["proxies"].as_array().unwrap().len(),
        3,
        "所有元素都匹配，不应删除"
    );
    let trace = &executor.traces[0];
    assert_eq!(trace.summary.removed, 0, "removed 应为 0");
    assert_eq!(trace.summary.total_after, 3);
}

/// 5. 过滤器不匹配任何元素，验证全部删除
#[test]
fn test_filter_none_match() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({
        "proxies": [
            {"name": "a", "type": "ss"},
            {"name": "b", "type": "vmess"}
        ]
    });
    let patch = make_filter_patch("proxies", "p.type == 'trojan'");
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(
        result["proxies"].as_array().unwrap().len(),
        0,
        "无匹配应全部删除"
    );
    let trace = &executor.traces[0];
    assert_eq!(trace.summary.removed, 2, "removed 应为 2");
}

/// 6. 对空数组执行 filter，验证无 panic
#[test]
fn test_filter_empty_array() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"proxies": []});
    let patch = make_filter_patch("proxies", "p.type == 'ss'");
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(result["proxies"].as_array().unwrap().len(), 0);
    let trace = &executor.traces[0];
    assert!(trace.condition_matched);
    assert_eq!(trace.summary.removed, 0, "空数组 filter 不应有删除");
}

/// 7. 对空数组执行 transform，验证无 panic
#[test]
fn test_transform_empty_array() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"proxies": []});
    let patch = make_transform_patch("proxies", "{...p, tagged: true}");
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(result["proxies"].as_array().unwrap().len(), 0);
    let trace = &executor.traces[0];
    assert!(trace.condition_matched);
    assert_eq!(trace.summary.modified, 0, "空数组 transform 不应有修改");
}

/// 8. 对不存在的数组执行 prepend，验证跳过
#[test]
fn test_prepend_to_nonexistent_array() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({});
    let patch = make_prepend_patch("rules", serde_json::json!(["RULE-A"]));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert!(result.get("rules").is_none(), "不存在的路径不应被创建");
    assert_eq!(
        executor.traces[0].summary.added, 0,
        "路径不存在时 added 应为 0"
    );
}

/// 9. 对不存在的数组执行 append，验证跳过
#[test]
fn test_append_to_nonexistent_array() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({});
    let patch = make_append_patch("rules", serde_json::json!(["RULE-A"]));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert!(result.get("rules").is_none(), "不存在的路径不应被创建");
}

/// 10. 验证 guarded field 的 prepend 被阻止
#[test]
fn test_guarded_field_prepend_blocked() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"external-controller": "127.0.0.1:9090"});
    let patch = make_prepend_patch("external-controller", serde_json::json!(["0.0.0.0:9090"]));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    // Guarded field — prepend should be skipped (not an array, so no-op anyway)
    assert_eq!(
        result["external-controller"], "127.0.0.1:9090",
        "guarded field 不应被修改"
    );
    // Guarded field 的非 DeepMerge/Override 操作被跳过，
    // trace 的 condition_matched 仍为 true（表示 patch 被处理了，但操作被拦截）
    let trace = &executor.traces[0];
    assert_eq!(trace.summary.added, 0, "不应添加任何元素");
    assert_eq!(trace.summary.removed, 0, "不应删除任何元素");
}

/// 11. 验证 guarded field 的 filter 被阻止
#[test]
fn test_guarded_field_filter_blocked() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"secret": "my-secret"});
    let patch = make_filter_patch("secret", "true");
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(result["secret"], "my-secret", "guarded field 不应被修改");
    let trace = &executor.traces[0];
    assert_eq!(trace.summary.removed, 0, "不应删除任何元素");
}

/// 12. null 值触发 default 注入
#[test]
fn test_set_default_null_triggers() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"mode": null});
    let patch = make_set_default_patch("mode", serde_json::json!("rule"));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(result["mode"], "rule", "null 值应触发 default 注入");
    let trace = &executor.traces[0];
    assert_eq!(trace.summary.modified, 1, "应记录 1 次修改");
}

/// 13. 空数组不触发 default
#[test]
fn test_set_default_empty_array_no_trigger_boundary() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"proxies": []});
    let patch = make_set_default_patch("proxies", serde_json::json!([{"name": "default-proxy"}]));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(
        result["proxies"].as_array().unwrap().len(),
        0,
        "空数组不应触发 default"
    );
    let trace = &executor.traces[0];
    assert_eq!(trace.summary.modified, 0);
}

/// 14. 空对象不触发 default
#[test]
fn test_set_default_empty_object_no_trigger_boundary() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"dns": {}});
    let patch = make_set_default_patch("dns", serde_json::json!({"enable": true}));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(
        result["dns"].as_object().unwrap().len(),
        0,
        "空对象不应触发 default"
    );
    let trace = &executor.traces[0];
    assert_eq!(trace.summary.modified, 0);
}

/// 15. 已有值时不覆盖
#[test]
fn test_set_default_existing_value_no_override_boundary() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"log-level": "warning"});
    let patch = make_set_default_patch("log-level", serde_json::json!("info"));
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(result["log-level"], "warning", "已有值不应被覆盖");
    let trace = &executor.traces[0];
    assert_eq!(trace.summary.modified, 0);
}

/// 16. remove 删除所有元素
#[test]
fn test_remove_all_elements() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({
        "proxies": [
            {"name": "a", "type": "ss"},
            {"name": "b", "type": "ss"},
            {"name": "c", "type": "ss"}
        ]
    });
    let patch = make_remove_patch("proxies", "p.type == 'ss'");
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(
        result["proxies"].as_array().unwrap().len(),
        0,
        "所有元素应被删除"
    );
    let trace = &executor.traces[0];
    assert_eq!(trace.summary.removed, 3);
    assert_eq!(trace.summary.total_after, 0);
}

/// 17. 复合操作 filter + prepend
#[test]
fn test_composite_filter_prepend() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({
        "proxies": [
            {"name": "hk-1", "type": "ss"},
            {"name": "us-old", "type": "vmess"},
            {"name": "hk-2", "type": "ss"}
        ]
    });
    let sub_ops = vec![
        SubOp {
            op: PatchOp::Filter {
                expr: CompiledPredicate::new("p.type == 'ss'", vec![]),
            },
            value: serde_json::Value::Null,
        },
        SubOp {
            op: PatchOp::Prepend,
            value: serde_json::json!([{"name": "manual", "type": "ss", "server": "1.2.3.4", "port": 443}]),
        },
    ];
    let patch = make_composite_patch("proxies", sub_ops);
    let result = executor.execute_owned(config, &[patch]).unwrap();
    let proxies = result["proxies"].as_array().unwrap();
    // filter 保留 2 个 ss 节点 + prepend 添加 1 个 = 3
    assert_eq!(proxies.len(), 3, "filter 保留 2 个 + prepend 添加 1 个 = 3");
    assert_eq!(proxies[0]["name"], "manual", "prepend 的元素应在头部");
    assert_eq!(proxies[1]["name"], "hk-1");
    assert_eq!(proxies[2]["name"], "hk-2");
    // filter 和 prepend 各产生一条 trace
    assert_eq!(executor.traces.len(), 2);
}

/// 18. 复合操作 filter + remove + transform
#[test]
fn test_composite_filter_remove_transform() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({
        "proxies": [
            {"name": "hk-1", "type": "ss"},
            {"name": "us-1", "type": "vmess"},
            {"name": "hk-2", "type": "ss"},
            {"name": "jp-old", "type": "ss"},
            {"name": "us-2", "type": "vmess"}
        ]
    });
    let sub_ops = vec![
        SubOp {
            op: PatchOp::Filter {
                expr: CompiledPredicate::new("p.type == 'ss'", vec![]),
            },
            value: serde_json::Value::Null,
        },
        SubOp {
            op: PatchOp::Remove {
                expr: CompiledPredicate::new("p.name.includes('old')", vec![]),
            },
            value: serde_json::Value::Null,
        },
        SubOp {
            op: PatchOp::Transform {
                expr: CompiledPredicate::new("{...p, name: '[HK] ' + p.name}", vec![]),
            },
            value: serde_json::Value::Null,
        },
    ];
    let patch = make_composite_patch("proxies", sub_ops);
    let result = executor.execute_owned(config, &[patch]).unwrap();
    let proxies = result["proxies"].as_array().unwrap();
    // filter: 保留 3 个 ss → remove: 移除 jp-old → 剩 2 个 → transform
    assert_eq!(proxies.len(), 2);
    assert!(proxies[0]["name"].as_str().unwrap().starts_with("[HK]"));
    assert!(proxies[1]["name"].as_str().unwrap().starts_with("[HK]"));
    // 3 sub-operations → 3 traces
    assert_eq!(executor.traces.len(), 3);
}

/// 19. 条件不匹配时跳过 patch
#[test]
fn test_condition_mismatch_skip() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({"dns": {"enable": false}});
    // Profile scope without matching profile_name in context → skip
    let patch = Patch::new(
        PatchSource {
            kind: SourceKind::Builtin,
            file: None,
            line: None,
            plugin_id: None,
        },
        Scope::profile("nonexistent-profile"),
        "dns".to_string(),
        PatchOp::DeepMerge,
        serde_json::json!({"enable": true}),
    );
    let result = executor.execute_owned(config, &[patch]).unwrap();
    assert_eq!(
        result["dns"]["enable"], false,
        "条件不匹配时 patch 应被跳过"
    );
    assert!(!executor.traces[0].condition_matched);
}

/// 20. 验证 trace 数量和统计正确性
#[test]
fn test_execution_trace_counts() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({
        "rules": ["A", "B", "C"],
        "proxies": [
            {"name": "p1", "type": "ss"},
            {"name": "p2", "type": "vmess"},
            {"name": "p3", "type": "ss"}
        ]
    });
    let patches = vec![
        make_append_patch("rules", serde_json::json!(["D"])),
        make_filter_patch("proxies", "p.type == 'ss'"),
        make_deep_merge_patch("dns", serde_json::json!({"enable": true})),
    ];
    let result = executor.execute_owned(config, &patches).unwrap();

    // 3 个 patch → 3 条 trace
    assert_eq!(executor.traces.len(), 3, "应有 3 条 trace");

    // Trace 0: Append — 添加 1 个元素
    assert_eq!(executor.traces[0].summary.added, 1);
    assert_eq!(executor.traces[0].summary.total_after, 4);
    assert!(result["rules"].as_array().unwrap().len() == 4);

    // Trace 1: Filter — 保留 2 个，移除 1 个
    assert_eq!(executor.traces[1].summary.removed, 1);
    assert_eq!(executor.traces[1].summary.total_after, 2);
    assert!(result["proxies"].as_array().unwrap().len() == 2);

    // Trace 2: DeepMerge — 新增 1 个键
    assert_eq!(executor.traces[2].summary.modified, 1);
    assert_eq!(result["dns"]["enable"], true);
}

/// test_filter_affected_items_content -- 验证 $filter 的 affected_items 记录了正确的被移除元素
///
/// retain 模式下，被移除元素的 before 字段应包含原始值。
#[test]
fn test_filter_affected_items_content() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({
        "proxies": [
            {"name": "a", "type": "ss", "server": "1.1.1.1"},
            {"name": "b", "type": "vmess", "server": "2.2.2.2"},
            {"name": "c", "type": "ss", "server": "3.3.3.3"},
            {"name": "d", "type": "trojan", "server": "4.4.4.4"},
        ]
    });
    let patch = make_filter_patch("proxies", "type == 'ss'");
    let result = executor.execute_owned(config, &[patch]).unwrap();

    // 应保留 2 个 ss 节点，移除 2 个
    let proxies = result["proxies"].as_array().unwrap();
    assert_eq!(proxies.len(), 2);

    // trace 应记录 2 个 removed items
    let trace = &executor.traces[0];
    assert_eq!(trace.summary.removed, 2);
    assert_eq!(trace.affected_items.len(), 2);

    // 验证被移除元素的 before 内容（before 存储元素的 name 字段值）
    let removed_names: Vec<&str> = trace
        .affected_items
        .iter()
        .filter_map(|item| item.before.as_deref())
        .collect();
    assert_eq!(
        removed_names,
        vec!["b", "d"],
        "affected_items 应精确记录被移除节点的 name"
    );
}

/// test_remove_affected_items_content -- 验证 $remove 的 affected_items 记录了正确的被移除元素
#[test]
fn test_remove_affected_items_content() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({
        "proxies": [
            {"name": "alpha", "type": "ss", "server": "1.1.1.1"},
            {"name": "beta", "type": "vmess", "server": "2.2.2.2"},
            {"name": "gamma", "type": "trojan", "server": "3.3.3.3"},
            {"name": "delta", "type": "ss", "server": "4.4.4.4"},
        ]
    });
    let patch = make_remove_patch("proxies", "p.type == 'ss'");
    let result = executor.execute_owned(config, &[patch]).unwrap();

    let proxies = result["proxies"].as_array().unwrap();
    assert_eq!(proxies.len(), 2, "应移除 2 个 ss 节点，保留 2 个");

    let trace = &executor.traces[0];
    assert_eq!(trace.summary.removed, 2);
    assert_eq!(trace.affected_items.len(), 2);

    // 验证被移除节点的 name 精确匹配
    let removed_names: Vec<&str> = trace
        .affected_items
        .iter()
        .filter_map(|item| item.before.as_deref())
        .collect();
    assert_eq!(
        removed_names,
        vec!["alpha", "delta"],
        "affected_items 应精确记录被移除节点的 name"
    );
}

/// test_remove_partial_match -- $remove 部分匹配场景
#[test]
fn test_remove_partial_match() {
    let mut executor = PatchExecutor::new();
    let config = serde_json::json!({
        "proxies": [
            {"name": "keep-a", "type": "ss"},
            {"name": "remove-b", "type": "vmess"},
            {"name": "keep-c", "type": "trojan"},
        ]
    });
    let patch = make_remove_patch("proxies", "p.type == 'vmess'");
    let result = executor.execute_owned(config, &[patch]).unwrap();

    let proxies = result["proxies"].as_array().unwrap();
    assert_eq!(proxies.len(), 2, "应移除 1 条，保留 2 条");

    let trace = &executor.traces[0];
    assert_eq!(trace.summary.removed, 1);
    assert_eq!(trace.affected_items.len(), 1);

    // 验证被移除的是 remove-b（before 存储元素描述，非完整 JSON）
    let removed = &trace.affected_items[0];
    assert_eq!(removed.before.as_deref(), Some("remove-b"));
}

/// 架构文档示例：`$transform: "({...p, name: ...})"` 带括号的写法；`/re/.test(p.name)` 与 `/re/i`。
#[test]
fn test_transform_parenthesized_and_regex_literal_test() {
    use crate::executor::expr::{evaluate_predicate, evaluate_transform_expr};
    let item = serde_json::json!({"name": "Trial HK 01", "type": "ss"});
    let t = evaluate_transform_expr("({...p, name: '[HK] ' + p.name})", &item).unwrap();
    assert_eq!(t["name"], "[HK] Trial HK 01");
    assert!(evaluate_predicate("/Trial/.test(p.name)", &item).unwrap());
    assert!(evaluate_predicate("/trial/i.test(p.name) && p.type === 'ss'", &item).unwrap());
    assert!(!evaluate_predicate("/^US/.test(p.name)", &item).unwrap());
}

/// 缺失字段按 undefined 处理：`p.tls === true` 过滤掉没有 tls 字段的节点。
#[test]
fn test_missing_field_compares_as_undefined() {
    use crate::executor::expr::evaluate_predicate;
    let with = serde_json::json!({"name": "a", "tls": true});
    let without = serde_json::json!({"name": "b"});
    assert!(evaluate_predicate("p.tls === true", &with).unwrap());
    assert!(!evaluate_predicate("p.tls === true", &without).unwrap());
    assert!(evaluate_predicate("p.tls != true", &without).unwrap());
}
