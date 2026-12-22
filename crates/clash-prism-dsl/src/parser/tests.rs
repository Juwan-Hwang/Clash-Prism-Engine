use super::*;

#[test]
fn test_parse_deep_merge() {
    let yaml = r#"
dns:
  enable: true
  ipv6: false
  nameserver:
    - https://dns.alidns.com/dns-query
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].path, "dns");
    assert!(matches!(patches[0].op, PatchOp::DeepMerge));
    assert_eq!(patches[0].value["enable"], true);
    assert_eq!(patches[0].value["ipv6"], false);
}

#[test]
fn test_parse_prepend_and_append() {
    let yaml = r#"
rules:
  $prepend:
    - RULE-SET,my-direct,DIRECT
  $append:
    - GEOIP,CN,DIRECT
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].path, "rules");
    // $prepend 在固定顺序中优先于 $append，但两者都存在时以 $prepend 为主表示
    assert!(matches!(patches[0].op, PatchOp::Prepend));
}

#[test]
fn test_parse_override() {
    let yaml = r#"
tun:
  $override:
    enable: true
    stack: mixed
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);
    assert!(matches!(patches[0].op, PatchOp::Override));
    assert_eq!(patches[0].value["enable"], true);
    assert_eq!(patches[0].value["stack"], "mixed");
}

#[test]
fn test_parse_when_scope() {
    let yaml = r#"
__when__:
  core: mihomo
  platform: macos
rules:
  $prepend:
    - PROCESS-NAME,Telegram,PROXY
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);
    match &patches[0].scope {
        Scope::Scoped { core, platform, .. } => {
            assert_eq!(core.as_deref(), Some("mihomo"));
            assert!(platform.is_some());
        }
        other => panic!("Expected Scoped, got: {:?}", other),
    }
}

#[test]
fn test_parse_after_dependency() {
    let yaml = r#"
__after__: ["base-dns"]
dns:
  enable: true
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].after.len(), 1);
    match &patches[0].after[0] {
        DependencyRef::FileName(name) => assert_eq!(name, "base-dns"),
        _ => panic!("Expected FileName dependency"),
    }
}

#[test]
fn test_filter_runtime_field_rejected() {
    let yaml = r#"
proxies:
  $filter: "p.delay < 200"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err());
    let err = result.err().unwrap();
    let err_str = err.to_string();
    assert!(err_str.contains("delay"));
    assert!(err_str.contains("runtime field"));
}

#[test]
fn test_override_conflict_detection() {
    let yaml = r#"
tun:
  $override:
    enable: true
  enable: false
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err());
    let err_str = result.err().unwrap().to_string();
    assert!(err_str.contains("override") || err_str.contains("conflict"));
}

#[test]
fn test_default_injection() {
    let yaml = r#"
dns:
  $default:
    enhanced-mode: fake-ip
    fake-ip-filter:
      - "+.lan"
      - "+.local"
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);
    assert!(matches!(patches[0].op, PatchOp::SetDefault));
    assert_eq!(patches[0].value["enhanced-mode"], "fake-ip");
}

// ──────────────────────────────────────────────────────
// AST 级别静态字段校验测试
// ──────────────────────────────────────────────────────

#[test]
fn test_ast_level_field_extraction() {
    // 真正引用运行时字段 → 应报错
    let expr = "p.delay < 200";
    let fields = extract_member_access_fields(expr);
    assert!(fields.contains(&"delay".to_string()));

    // 字符串中的 delay 不应被提取 → 不应误报
    let expr = "p.name.includes('delayed')";
    let fields = extract_member_access_fields(expr);
    assert!(!fields.contains(&"delay".to_string()));
    assert!(fields.contains(&"name".to_string()));
}

#[test]
fn test_ast_level_no_false_positive() {
    // p.type === 'latency_test' — 'latency' 在字符串中，不应触发
    let expr = "p.type === 'latency_test'";
    let fields = extract_member_access_fields(expr);
    assert!(!fields.contains(&"latency".to_string()));
    assert!(fields.contains(&"type".to_string()));
}

#[test]
fn test_ast_level_complex_expression() {
    // 复合表达式：只提取 p.xxx 中的标识符
    let expr = "p.name.includes('HK') && p.type === 'ss' || p.delay > 100";
    let fields = extract_member_access_fields(expr);
    assert!(fields.contains(&"name".to_string()));
    assert!(fields.contains(&"type".to_string()));
    assert!(fields.contains(&"delay".to_string()));
    // 不应包含字符串字面量内容
    assert!(!fields.contains(&"HK".to_string()));
    assert!(!fields.contains(&"ss".to_string()));
}

#[test]
fn test_ast_level_transform_expr() {
    // $transform 表达式中的字段提取
    let expr = "{...p, name: 'prefix ' + p.name}";
    let fields = extract_member_access_fields(expr);
    assert!(fields.contains(&"name".to_string()));
}

// ──────────────────────────────────────────────────────
// 模板字符串 ${} 内字段检测 + 括号访问 p['xxx']
// ──────────────────────────────────────────────────────

#[test]
fn test_template_string_runtime_field_detected() {
    // 模板字符串 ${p.delay} 中的运行时字段应被检测到
    let expr = "`节点延迟: ${p.delay}ms`";
    let fields = extract_member_access_fields(expr);
    assert!(fields.contains(&"delay".to_string()));
}

#[test]
fn test_template_string_static_field_ok() {
    // 模板字符串 ${p.name} 中的静态字段应被提取但不报错
    let expr = "`节点名: ${p.name}`";
    let fields = extract_member_access_fields(expr);
    assert!(fields.contains(&"name".to_string()));
    assert!(!fields.contains(&"delay".to_string()));
}

#[test]
fn test_template_string_plain_text_not_extracted() {
    // 模板字符串纯文本部分（非 ${}）不应被提取
    let expr = "`delay is high`";
    let fields = extract_member_access_fields(expr);
    assert!(!fields.contains(&"delay".to_string()));
}

#[test]
fn test_bracket_access_runtime_field() {
    // p['delay'] 括号访问应被检测到
    let expr = "p['delay'] < 200";
    let fields = extract_member_access_fields(expr);
    assert!(fields.contains(&"delay".to_string()));
}

#[test]
fn test_bracket_access_double_quote() {
    // p["delay"] 双引号括号访问也应被检测到
    let expr = "p[\"delay\"] < 200";
    let fields = extract_member_access_fields(expr);
    assert!(fields.contains(&"delay".to_string()));
}

#[test]
fn test_bracket_access_with_dash() {
    // p['ws-opts'] 含连字符的字段名
    let expr = "p['ws-opts'] !== undefined";
    let fields = extract_member_access_fields(expr);
    assert!(fields.contains(&"ws-opts".to_string()));
}

#[test]
fn test_filter_template_runtime_field_rejected() {
    // 端到端 — $filter 中模板字符串引用运行时字段应报错
    let yaml = r#"
proxies:
  $filter: "`${p.delay}` < 200"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err());
    let err_str = result.err().unwrap().to_string();
    assert!(err_str.contains("delay"));
    assert!(err_str.contains("runtime field"));
}

#[test]
fn test_filter_bracket_runtime_field_rejected() {
    // 端到端 — $filter 中 p['delay'] 应报错
    let yaml = r#"
proxies:
  $filter: "p['delay'] < 200"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err());
    let err_str = result.err().unwrap().to_string();
    assert!(err_str.contains("delay"));
}

#[test]
fn test_parse_rule_level_when_disabled() {
    let yaml = r#"
rules:
  $prepend:
    - DOMAIN-SUFFIX,google.com,PROXY
    - __when__:
        enabled: false
      __rule__: DOMAIN-SUFFIX,youtube.com,PROXY
    - DOMAIN-SUFFIX,facebook.com,PROXY
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);
    // The disabled rule should be filtered out, leaving 2 rules
    if let Some(arr) = patches[0].value.as_array() {
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0].as_str().unwrap(), "DOMAIN-SUFFIX,google.com,PROXY");
        assert_eq!(arr[1].as_str().unwrap(), "DOMAIN-SUFFIX,facebook.com,PROXY");
    } else {
        panic!("Expected array value");
    }
}

#[test]
fn test_parse_rule_level_when_enabled() {
    let yaml = r#"
rules:
  $prepend:
    - DOMAIN-SUFFIX,google.com,PROXY
    - __when__:
        enabled: true
      __rule__: DOMAIN-SUFFIX,youtube.com,PROXY
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);
    if let Some(arr) = patches[0].value.as_array() {
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[1].as_str().unwrap(), "DOMAIN-SUFFIX,youtube.com,PROXY");
    } else {
        panic!("Expected array value");
    }
}

#[test]
fn test_parse_rule_level_when_runtime_condition() {
    let yaml = r#"
rules:
  $prepend:
    - __when__:
        platform: macos
      __rule__: DOMAIN-SUFFIX,apple.com,PROXY
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);
    // Runtime conditions should be preserved as conditional objects
    if let Some(arr) = patches[0].value.as_array() {
        assert_eq!(arr.len(), 1);
        let item = &arr[0];
        assert!(item.is_object());
        assert!(item.get("__when__").is_some());
        assert!(item.get("__rule__").is_some());
    } else {
        panic!("Expected array value");
    }
}

// ══════════════════════════════════════════════════════════
// 对抗性测试 — 边界条件、错误路径、恶意输入
// ══════════════════════════════════════════════════════════

#[test]
fn test_after_nonexistent_file_parsed_but_dep_resolution_fails() {
    // __after__ 引用不存在的文件 — 解析阶段不报错（仅记录依赖声明），
    // 但编译器 resolve_dependencies() 时应报 DependencyNotFound。
    // 这里验证解析阶段本身成功。
    let yaml = r#"
__after__: "nonexistent-file-that-does-not-exist"
dns:
  enable: true
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(
        result.is_ok(),
        "__after__ referencing non-existent file should parse OK at DSL level"
    );
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].after.len(), 1);
}

#[test]
fn test_when_time_range_valid() {
    let yaml = r#"
__when__:
  time: "09:00-17:00"
rules:
  $prepend:
    - DOMAIN-SUFFIX,work.com,PROXY
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok(), "Valid time range should parse correctly");
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    match &patches[0].scope {
        Scope::Scoped {
            time_range: Some(tr),
            ..
        } => {
            assert_eq!(tr.start, (9, 0));
            assert_eq!(tr.end, (17, 0));
        }
        other => panic!("Expected Scoped with time_range, got: {:?}", other),
    }
}

#[test]
fn test_when_time_range_invalid() {
    let yaml = r#"
__when__:
  time: "invalid-time"
rules:
  $prepend:
    - DOMAIN-SUFFIX,work.com,PROXY
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "Invalid time range should error");
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("时间") || err_msg.contains("time") || err_msg.contains("无效"),
        "Error should mention time format issue: {}",
        err_msg
    );
}

#[test]
fn test_when_ssid_condition() {
    let yaml = r#"
__when__:
  ssid: "MyWiFi"
rules:
  $prepend:
    - DOMAIN-SUFFIX,local.com,DIRECT
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok(), "SSID condition should parse correctly");
    let patches = result.unwrap();
    match &patches[0].scope {
        Scope::Scoped { ssid: Some(s), .. } => {
            assert_eq!(s, "MyWiFi");
        }
        other => panic!("Expected Scoped with ssid, got: {:?}", other),
    }
}

#[test]
fn test_when_enabled_false_marks_disabled() {
    let yaml = r#"
__when__:
  enabled: false
rules:
  $prepend:
    - DOMAIN-SUFFIX,disabled.com,PROXY
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(
        result.is_ok(),
        "enabled: false should parse but mark scope as disabled"
    );
    let patches = result.unwrap();
    match &patches[0].scope {
        Scope::Scoped {
            enabled: Some(false),
            ..
        } => {}
        other => panic!("Expected Scoped with enabled=false, got: {:?}", other),
    }
}

#[test]
fn test_when_duplicate_declaration_errors() {
    let yaml = r#"
__when__:
  core: mihomo
__when__:
  platform: macos
rules:
  $prepend:
    - DOMAIN-SUFFIX,test.com,PROXY
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "重复 __when__ 声明应返回错误");
    let err_msg = format!("{}", result.unwrap_err());
    assert!(err_msg.contains("__when__"), "错误信息应提及 __when__");
}

#[test]
fn test_unknown_dollar_operator_with_levenshtein_suggestion() {
    let yaml = r#"
proxies:
  $foo: "some expression"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "Unknown $ operator should error");
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("Unknown DSL operation") || err_msg.contains("$foo"),
        "Error should mention unknown operation: {}",
        err_msg
    );
}

#[test]
fn test_empty_yaml_mapping_produces_no_patches() {
    let yaml = "{}";
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert!(
        patches.is_empty(),
        "Empty YAML mapping should produce no patches"
    );
}

#[test]
fn test_non_mapping_root_errors() {
    let yaml = "[1, 2, 3]";
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "Non-mapping root (array) should error");
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("mapping") || err_msg.contains("dict"),
        "Error should mention mapping requirement: {}",
        err_msg
    );
}

#[test]
fn test_filter_complex_expression() {
    let yaml = r#"
proxies:
  $filter: "p.type == 'SS' && p.name.includes('HK')"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok(), "Complex filter expression should parse");
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    assert!(matches!(patches[0].op, PatchOp::Filter { .. }));
}

#[test]
fn test_transform_with_regex_replace() {
    let yaml = r#"
proxies:
  $transform: "{name: p.name.replace(/old/new/)}"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok(), "Transform with regex replace should parse");
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    assert!(matches!(patches[0].op, PatchOp::Transform { .. }));
}

#[test]
fn test_remove_with_negation() {
    let yaml = r#"
proxies:
  $remove: "!(p.name.includes('test'))"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok(), "Remove with negation should parse");
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    assert!(matches!(patches[0].op, PatchOp::Remove { .. }));
}

#[test]
fn test_composite_patch_filter_transform_append() {
    let yaml = r#"
proxies:
  $filter: "p.type == 'ss'"
  $transform: "{...p, name: 'prefix-' + p.name}"
  $append:
    - name: "manual-node"
      type: ss
      server: manual.com
      port: 443
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(
        result.is_ok(),
        "Composite patch with filter+transform+append should parse"
    );
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    assert!(patches[0].is_composite(), "Should be composite");
    // Verify all_ops returns 3 operations in correct order
    let all_ops = patches[0].all_ops();
    assert_eq!(all_ops.len(), 3, "Should have 3 sub-operations");
    assert!(
        matches!(all_ops[0].op, PatchOp::Filter { .. }),
        "First should be Filter"
    );
    assert!(
        matches!(all_ops[1].op, PatchOp::Transform { .. }),
        "Second should be Transform"
    );
    assert!(
        matches!(all_ops[2].op, PatchOp::Append),
        "Third should be Append"
    );
}

#[test]
fn test_default_with_nested_path() {
    let yaml = r#"
dns.nameservers.0:
  $default: "1.1.1.1"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok(), "Default with nested path should parse");
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].path, "dns.nameservers.0");
    assert!(matches!(patches[0].op, PatchOp::SetDefault));
}

#[test]
fn test_deep_merge_deeply_nested_object() {
    let yaml = r#"
dns:
  enable: true
  nameservers:
    primary:
      address: "1.1.1.1"
      port: 53
    secondary:
      address: "8.8.8.8"
      port: 53
  fallback:
    enabled: true
    servers:
      - "1.0.0.1"
      - "8.8.4.4"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok(), "Deeply nested object should parse");
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    assert!(matches!(patches[0].op, PatchOp::DeepMerge));
    // Verify the nested structure is preserved
    let val = &patches[0].value;
    assert_eq!(val["nameservers"]["primary"]["address"], "1.1.1.1");
    assert_eq!(val["fallback"]["servers"][0], "1.0.0.1");
}

#[test]
fn test_override_with_complex_nested_value() {
    let yaml = r#"
tun:
  $override:
    enable: true
    stack: mixed
    dns-hijack:
      - "any:53"
    auto-route: true
    auto-detect-interface: true
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(
        result.is_ok(),
        "Override with complex nested value should parse"
    );
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    assert!(matches!(patches[0].op, PatchOp::Override));
    let val = &patches[0].value;
    assert_eq!(val["dns-hijack"][0], "any:53");
    assert_eq!(val["auto-route"], true);
}

#[test]
fn test_very_long_expression_string() {
    // 1000+ 字符的表达式字符串 — 应该能处理而不崩溃
    let long_field = "a".repeat(100);
    let long_expr = format!("p.name == '{}'", long_field);
    let yaml = format!(
        r#"
proxies:
  $filter: "{}"
"#,
        long_expr
    );
    let result = DslParser::parse_str(&yaml, None);
    assert!(
        result.is_ok(),
        "Very long expression should parse without crashing"
    );
}

#[test]
fn test_unicode_in_proxy_names_and_expressions() {
    let yaml = r#"
proxies:
  $filter: "p.name.includes('日本')"
  $transform: "{...p, name: '🇯🇵 ' + p.name}"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok(), "Unicode in expressions should parse");
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    assert!(patches[0].is_composite());
}

#[test]
fn test_prepend_with_conditional_rule_objects() {
    let yaml = r#"
rules:
  $prepend:
    - DOMAIN-SUFFIX,google.com,PROXY
    - __when__:
        enabled: false
      __rule__: DOMAIN-SUFFIX,disabled.com,PROXY
    - __when__:
        enabled: true
      __rule__: DOMAIN-SUFFIX,enabled.com,PROXY
    - __when__:
        platform: macos
      __rule__: DOMAIN-SUFFIX,apple.com,PROXY
    - DOMAIN-SUFFIX,github.com,PROXY
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(
        result.is_ok(),
        "Prepend with mixed conditional rule objects should parse"
    );
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    if let Some(arr) = patches[0].value.as_array() {
        // enabled:false should be filtered out → 4 items remain
        assert_eq!(arr.len(), 4, "enabled:false rule should be filtered out");
        assert_eq!(arr[0].as_str().unwrap(), "DOMAIN-SUFFIX,google.com,PROXY");
        // enabled:true should be resolved to plain string
        assert_eq!(arr[1].as_str().unwrap(), "DOMAIN-SUFFIX,enabled.com,PROXY");
        // platform condition should be preserved as conditional object
        assert!(
            arr[2].is_object(),
            "Runtime condition should be preserved as object"
        );
        assert_eq!(arr[3].as_str().unwrap(), "DOMAIN-SUFFIX,github.com,PROXY");
    } else {
        panic!("Expected array value");
    }
}

#[test]
fn test_override_conflict_with_filter() {
    // $override 不能与任何其他操作混用
    let yaml = r#"
proxies:
  $override:
    - name: test
  $filter: "p.type == 'ss'"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "$override mixed with $filter should error");
}

#[test]
fn test_string_literal_root_errors() {
    let yaml = r#""just a string""#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "String root should error (not a mapping)");
}

#[test]
fn test_null_root_errors() {
    let yaml = "null";
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "Null root should error (not a mapping)");
}

#[test]
fn test_numeric_root_errors() {
    let yaml = "42";
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "Numeric root should error (not a mapping)");
}

#[test]
fn test_when_with_multiple_conditions() {
    let yaml = r#"
__when__:
  core: mihomo
  platform: macos
  time: "08:00-22:00"
  ssid: "OfficeWiFi"
rules:
  $prepend:
    - DOMAIN-SUFFIX,company.com,PROXY
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(
        result.is_ok(),
        "Multiple conditions in __when__ should parse"
    );
    let patches = result.unwrap();
    match &patches[0].scope {
        Scope::Scoped {
            core,
            platform,
            time_range,
            ssid,
            ..
        } => {
            assert_eq!(core.as_deref(), Some("mihomo"));
            assert!(platform.is_some());
            assert!(time_range.is_some());
            assert_eq!(ssid.as_deref(), Some("OfficeWiFi"));
        }
        other => panic!("Expected Scoped with multiple conditions, got: {:?}", other),
    }
}

#[test]
fn test_after_as_array() {
    let yaml = r#"
__after__: ["file-a", "file-b", "file-c"]
dns:
  enable: true
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok(), "__after__ as array should parse");
    let patches = result.unwrap();
    assert_eq!(patches[0].after.len(), 3);
}

#[test]
fn test_after_invalid_type_errors() {
    let yaml = r#"
__after__: 42
dns:
  enable: true
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(
        result.is_err(),
        "__after__ with non-string/non-array should error"
    );
}

#[test]
fn test_when_not_mapping_errors() {
    let yaml = r#"
__when__: "invalid"
rules:
  $prepend:
    - DOMAIN,test,PROXY
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(
        result.is_err(),
        "__when__ as string (not mapping) should error"
    );
}

#[test]
fn test_filter_and_remove_and_transform_composite_order() {
    let yaml = r#"
proxies:
  $remove: "p.name.includes('old')"
  $filter: "p.type == 'ss'"
  $transform: "{...p, tagged: true}"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok());
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    assert!(patches[0].is_composite());
    let all_ops = patches[0].all_ops();
    assert_eq!(all_ops.len(), 3);
    // Execution order: Filter(0) → Remove(1) → Transform(2)
    assert!(matches!(all_ops[0].op, PatchOp::Filter { .. }));
    assert!(matches!(all_ops[1].op, PatchOp::Remove { .. }));
    assert!(matches!(all_ops[2].op, PatchOp::Transform { .. }));
}

#[test]
fn test_default_and_prepend_composite() {
    let yaml = r#"
rules:
  $default:
    - MATCH,DIRECT
  $prepend:
    - DOMAIN-SUFFIX,example.com,PROXY
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok());
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    assert!(patches[0].is_composite());
    let all_ops = patches[0].all_ops();
    assert_eq!(all_ops.len(), 2);
    // Execution order: SetDefault(3) → Prepend(4)
    assert!(matches!(all_ops[0].op, PatchOp::SetDefault));
    assert!(matches!(all_ops[1].op, PatchOp::Prepend));
}

#[test]
fn test_deep_merge_with_scalar_value() {
    let yaml = r#"
mode: rule
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok());
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].path, "mode");
    assert!(matches!(patches[0].op, PatchOp::DeepMerge));
    assert_eq!(
        patches[0].value,
        serde_json::Value::String("rule".to_string())
    );
}

#[test]
fn test_deep_merge_with_array_value() {
    let yaml = r#"
dns-nameserver:
  - 1.1.1.1
  - 8.8.8.8
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok());
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].path, "dns-nameserver");
    assert!(patches[0].value.is_array());
    assert_eq!(patches[0].value.as_array().unwrap().len(), 2);
}

#[test]
fn test_filter_expression_with_runtime_field_in_string() {
    // p.name.includes('delayed') — 'delayed' 在字符串中，不应触发运行时字段检测
    let yaml = r#"
proxies:
  $filter: "p.name.includes('delayed')"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(
        result.is_ok(),
        "Runtime field name inside string literal should NOT be rejected"
    );
}

#[test]
fn test_filter_expression_with_runtime_field_in_template_string() {
    // p.name == 'test' && p.delay < 200 — delay 是真正的运行时字段引用
    let yaml = r#"
proxies:
  $filter: "p.name == 'test' && p.delay < 200"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(
        result.is_err(),
        "Actual runtime field reference should be rejected"
    );
}

#[test]
fn test_unknown_operator_close_to_valid_gets_suggestion() {
    // "$filtre" is close to "$filter" (Levenshtein distance 1)
    let yaml = r#"
proxies:
  $filtre: "p.type == 'ss'"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("Did you mean"),
        "Should suggest closest valid operator: {}",
        err_msg
    );
}

#[test]
fn test_unknown_operator_far_from_valid_lists_all() {
    // "$zzzzz" is far from any valid operator — should still get a suggestion
    // (Levenshtein always finds the closest match)
    let yaml = r#"
proxies:
  $zzzzz: "something"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("Unknown DSL operation") || err_msg.contains("Did you mean"),
        "Should report unknown operation with suggestion: {}",
        err_msg
    );
}

// ══════════════════════════════════════════════════════════
// 边界测试 — 刁难、临界、对抗性情况
// ══════════════════════════════════════════════════════════

/// 1. 空文件解析
#[test]
fn test_parse_empty_file() {
    let yaml = "";
    let result = DslParser::parse_str(yaml, None);
    // Empty string is not a valid YAML mapping — should error
    assert!(result.is_err(), "空字符串不是有效的 YAML mapping");
}

/// 2. 只有 __when__ 无操作
#[test]
fn test_parse_only_when() {
    let yaml = r#"
__when__:
  core: mihomo
  platform: macos
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok(), "只有 __when__ 无操作应成功解析");
    let patches = result.unwrap();
    assert!(patches.is_empty(), "无操作键时应产生 0 个 patch");
}

/// 3. 无效 YAML
#[test]
fn test_parse_invalid_yaml() {
    let yaml = r#"
dns:
  enable: true
  - invalid: list inside mapping
    broken: [unclosed
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "无效 YAML 应返回错误");
}

/// 4. 非映射 YAML（如数组）
#[test]
fn test_parse_non_mapping_yaml() {
    let yaml = r#"
- item1
- item2
- item3
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "数组根节点应返回错误");
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("mapping") || err_msg.contains("dict"),
        "错误信息应提及 mapping: {}",
        err_msg
    );
}

/// 5. 重复 __when__ 应报错
#[test]
fn test_parse_duplicate_when() {
    let yaml = r#"
__when__:
  core: mihomo
__when__:
  platform: linux
dns:
  enable: true
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "重复 __when__ 应报错");
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("__when__"),
        "错误信息应提及 __when__: {}",
        err_msg
    );
}

/// 6. override 与其他操作混用应报错
#[test]
fn test_parse_override_with_other_ops() {
    let yaml = r#"
proxies:
  $override:
    - name: test
  $append:
    - name: another
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "$override 与 $append 混用应报错");
}

/// 7. 未知的 $ 前缀键应报错
#[test]
fn test_parse_unknown_dollar_key() {
    let yaml = r#"
proxies:
  $explode: "p.type == 'ss'"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "未知 $ 前缀键应报错");
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("Unknown DSL operation") || err_msg.contains("$explode"),
        "错误信息应提及未知操作: {}",
        err_msg
    );
}

/// 8. 空 filter 表达式
#[test]
fn test_parse_empty_filter_expression() {
    let yaml = r#"
proxies:
  $filter: ""
"#;
    let result = DslParser::parse_str(yaml, None);
    // Empty expression is technically valid syntax but semantically questionable.
    // The parser should accept it (validation happens at runtime).
    assert!(result.is_ok(), "空 filter 表达式在语法层面应被接受");
    let patches = result.unwrap();
    assert_eq!(patches.len(), 1);
    assert!(matches!(patches[0].op, PatchOp::Filter { .. }));
}

/// 9. 复杂 __when__ 条件（多平台+时间范围）
#[test]
fn test_parse_complex_condition() {
    let yaml = r#"
__when__:
  core: mihomo
  platform:
    - macos
    - linux
  time: "08:00-23:00"
  ssid: "OfficeWiFi"
  enabled: true
rules:
  $prepend:
    - DOMAIN-SUFFIX,company.com,PROXY
    - DOMAIN-SUFFIX,internal.net,DIRECT
dns:
  enable: true
  enhanced-mode: fake-ip
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok(), "复杂 __when__ 条件应成功解析");
    let patches = result.unwrap();
    assert_eq!(patches.len(), 2, "应有 2 个 patch (rules + dns)");

    // 验证 scope 条件
    match &patches[0].scope {
        Scope::Scoped {
            core,
            platform,
            time_range,
            ssid,
            enabled,
            ..
        } => {
            assert_eq!(core.as_deref(), Some("mihomo"));
            assert_eq!(platform.as_ref().map(|v| v.len()), Some(2));
            assert!(time_range.is_some());
            assert_eq!(time_range.as_ref().unwrap().start, (8, 0));
            assert_eq!(time_range.as_ref().unwrap().end, (23, 0));
            assert_eq!(ssid.as_deref(), Some("OfficeWiFi"));
            assert_eq!(*enabled, Some(true));
        }
        other => panic!("Expected Scoped variant, got: {:?}", other),
    }
}

/// 10. __after__ 依赖声明
#[test]
fn test_parse_after_dependency_boundary() {
    let yaml = r#"
__after__: ["base-network", "base-dns", "base-rules"]
tun:
  $override:
    enable: true
    stack: mixed
proxies:
  $filter: "p.type == 'ss'"
rules:
  $prepend:
    - DOMAIN-SUFFIX,example.com,PROXY
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_ok(), "__after__ 依赖声明应成功解析");
    let patches = result.unwrap();
    assert_eq!(patches.len(), 3, "应有 3 个 patch");

    // 所有 patch 都应携带相同的 3 个依赖
    for patch in &patches {
        assert_eq!(patch.after.len(), 3, "每个 patch 应有 3 个依赖");
        let dep_names: Vec<&str> = patch
            .after
            .iter()
            .filter_map(|d| match d {
                DependencyRef::FileName(name) => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert!(dep_names.contains(&"base-network"));
        assert!(dep_names.contains(&"base-dns"));
        assert!(dep_names.contains(&"base-rules"));
    }
}

// ─── DSL 解析边界扩展测试 ───

/// 验证：同一顶层键下多个子键被正确合并为 DeepMerge。
/// 例如 dns: { enable: true, ipv6: false } 应产生包含两个字段的 merge_val。
#[test]
fn test_parse_deep_merge_multiple_keys_under_same_top_level() {
    let yaml = r#"
dns:
  enable: true
  ipv6: false
  enhanced-mode: fake-ip
  nameserver:
    - https://dns.alidns.com/dns-query
    - https://doh.pub/dns-query
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1, "应产生 1 个 patch");
    assert_eq!(patches[0].path, "dns");
    assert!(matches!(patches[0].op, PatchOp::DeepMerge));

    // 验证 value 包含所有子键
    let val = &patches[0].value;
    assert_eq!(val.get("enable").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(val.get("ipv6").and_then(|v| v.as_bool()), Some(false));
    assert_eq!(
        val.get("enhanced-mode").and_then(|v| v.as_str()),
        Some("fake-ip")
    );
    let ns = val.get("nameserver").and_then(|v| v.as_array()).unwrap();
    assert_eq!(ns.len(), 2);
}

/// 验证：单独 $default 不与 DeepMerge 冲突。
/// $default 应被解析为 SetDefault 操作。
#[test]
fn test_parse_default_alone() {
    let yaml = r#"
dns:
  $default:
    enable: true
    nameserver:
      - https://dns.alidns.com/dns-query
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);
    assert!(matches!(patches[0].op, PatchOp::SetDefault));

    // 验证默认值内容
    let val = &patches[0].value;
    assert_eq!(val.get("enable").and_then(|v| v.as_bool()), Some(true));
}

/// 验证：$default 与 $filter/$prepend 等操作共存时正确处理。
/// 同键多操作应合并为复合 Patch，sub_ops 按固定顺序排列。
#[test]
fn test_parse_default_with_other_ops() {
    let yaml = r#"
proxies:
  $filter: "p.type == 'ss'"
  $default:
    - {"name": "default-proxy", "type": "ss"}
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);

    // 应有 sub_ops（复合操作）
    assert!(!patches[0].sub_ops.is_empty(), "同键多操作应产生 sub_ops");

    // 验证 sub_ops 中包含 Filter 和 SetDefault
    let op_names: Vec<&str> = patches[0]
        .sub_ops
        .iter()
        .map(|s| s.op.display_name())
        .collect();
    assert!(
        op_names.contains(&"Filter"),
        "sub_ops 应包含 Filter，实际: {:?}",
        op_names
    );
    assert!(
        op_names.contains(&"SetDefault"),
        "sub_ops 应包含 SetDefault，实际: {:?}",
        op_names
    );
}

/// 验证：$override 与其他操作混用时正确报错。
/// $override 是独占操作，不允许与其他操作共存。
#[test]
fn test_parse_override_conflict() {
    let yaml = r#"
tun:
  $override:
    enable: true
  $filter: "p.name == 'test'"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "$override 与其他操作混用应报错");
}

/// 验证：复合操作按固定顺序执行。
/// 固定顺序: Filter → Remove → Transform → SetDefault → Prepend → Append → DeepMerge → Override
#[test]
fn test_parse_execution_order() {
    let yaml = r#"
proxies:
  $append:
    - {"name": "appended", "type": "ss"}
  $filter: "p.type == 'ss'"
  $prepend:
    - {"name": "prepended", "type": "ss"}
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);

    let sub_ops = &patches[0].sub_ops;
    assert_eq!(sub_ops.len(), 3, "应有 3 个子操作");

    // 验证执行顺序：Filter(0) → Prepend(4) → Append(5)
    assert_eq!(sub_ops[0].op.display_name(), "Filter");
    assert_eq!(sub_ops[1].op.display_name(), "Prepend");
    assert_eq!(sub_ops[2].op.display_name(), "Append");
}

/// 验证：$filter 中引用运行时字段（delay, speed 等）被拒绝。
/// 运行时字段仅在执行时可用，不能在 DSL 解析时静态引用。
#[test]
fn test_parse_filter_runtime_field_rejected() {
    // delay 是运行时字段
    let yaml = r#"
proxies:
  $filter: "p.delay < 200"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "引用运行时字段 delay 应被拒绝");
    let err_str = result.unwrap_err().to_string();
    assert!(err_str.contains("delay"));
}

/// 验证：字符串中包含运行时字段名不触发误报。
/// 例如 p.name.includes('delayed') 中的 'delayed' 不应报错。
#[test]
fn test_parse_filter_static_field_in_string() {
    let yaml = r#"
proxies:
  $filter: "p.name.includes('delayed')"
"#;
    let result = DslParser::parse_str(yaml, None);
    assert!(
        result.is_ok(),
        "字符串中的 'delayed' 不应触发运行时字段误报"
    );
}

/// 验证：Unicode 字段名正确处理。
/// 中文、emoji 等非 ASCII 字符在字段名和值中应被正确解析。
#[test]
fn test_parse_unicode_field_names() {
    let yaml = r#"
proxies:
  $filter: "p.name.includes('香港')"
  $transform: "{...p, name: '🇭🇰 ' + p.name}"
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);
    assert!(!patches[0].sub_ops.is_empty());
}

/// 边界：空 YAML 文件。
/// 空字符串不是有效的 YAML mapping，应返回错误。
#[test]
fn test_parse_empty_string_errors() {
    let yaml = "";
    let result = DslParser::parse_str(yaml, None);
    assert!(result.is_err(), "空字符串不是有效的 YAML mapping");
}

/// 边界：只有 __when__ 没有操作。
/// 纯元数据文件应产生 0 个 patch。
#[test]
fn test_parse_only_when_no_operations() {
    let yaml = r#"
__when__:
  core: mihomo
  platform: macos
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 0, "仅有 __when__ 应产生 0 个 patch");
}

/// 边界：深层嵌套 YAML 结构。
/// 验证深层嵌套的配置值被正确解析为 DeepMerge。
#[test]
fn test_parse_nested_yaml_structure() {
    let yaml = r#"
dns:
  enable: true
  fake-ip-filter:
    - "*.lan"
    - "localhost.ptlogin2.qq.com"
  nameserver-policy:
    "geosite:cn":
      - https://dns.alidns.com/dns-query
    "geosite:geolocation-!cn":
      - https://dns.google/dns-query
      - https://cloudflare-dns.com/dns-query
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);
    assert!(matches!(patches[0].op, PatchOp::DeepMerge));

    // 验证深层嵌套结构
    let val = &patches[0].value;
    let policy = val
        .get("nameserver-policy")
        .and_then(|v| v.as_object())
        .unwrap();
    assert!(policy.contains_key("geosite:cn"));
    assert!(policy.contains_key("geosite:geolocation-!cn"));
}

/// 验证：__when__ platform 条件解析。
/// platform 可以是字符串或字符串数组。
#[test]
fn test_parse_when_condition_platform() {
    use clash_prism_core::scope::Platform;

    // 单平台
    let yaml = r#"
__when__:
  platform: macos
rules:
  $prepend:
    - DOMAIN-SUFFIX,apple.com,DIRECT
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);
    match &patches[0].scope {
        Scope::Scoped { platform, .. } => {
            assert_eq!(platform.as_ref().map(|v| v.len()), Some(1));
            assert_eq!(platform.as_ref().unwrap()[0], Platform::MacOS);
        }
        other => panic!("Expected Scoped, got: {:?}", other),
    }

    // 多平台
    let yaml2 = r#"
__when__:
  platform:
    - macos
    - linux
    - windows
rules:
  $prepend:
    - MATCH,DIRECT
"#;
    let patches2 = DslParser::parse_str(yaml2, None).unwrap();
    match &patches2[0].scope {
        Scope::Scoped { platform, .. } => {
            assert_eq!(platform.as_ref().map(|v| v.len()), Some(3));
            assert!(platform.as_ref().unwrap().contains(&Platform::MacOS));
            assert!(platform.as_ref().unwrap().contains(&Platform::Linux));
            assert!(platform.as_ref().unwrap().contains(&Platform::Windows));
        }
        other => panic!("Expected Scoped, got: {:?}", other),
    }
}

/// 验证：__when__ time 条件解析。
/// time 范围格式为 "HH:MM-HH:MM"。
#[test]
fn test_parse_when_condition_time_range() {
    let yaml = r#"
__when__:
  time: "09:00-18:00"
rules:
  $prepend:
    - DOMAIN-SUFFIX,work.com,PROXY
"#;
    let patches = DslParser::parse_str(yaml, None).unwrap();
    assert_eq!(patches.len(), 1);
    match &patches[0].scope {
        Scope::Scoped { time_range, .. } => {
            let tr = time_range.as_ref().unwrap();
            assert_eq!(tr.start, (9, 0));
            assert_eq!(tr.end, (18, 0));
        }
        other => panic!("Expected Scoped with time_range, got: {:?}", other),
    }
}

/// test_parse_default_null_value -- $default: null 能被正确解析
///
/// 验证 $default 的值为 YAML null 时，解析器能正确生成 PatchOp::SetDefault，
/// 且 Patch 的 value 字段为 Value::Null。
#[test]
fn test_parse_default_null_value() {
    let input = r#"
dns:
  $default: null
"#;
    let patches = DslParser::parse_str(input, None).unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].path, "dns");
    assert!(matches!(patches[0].op, PatchOp::SetDefault));
    assert!(
        patches[0].value.is_null(),
        "$default: null 的值应为 Value::Null"
    );
}

/// test_parse_default_null_in_array_field -- 数组字段的 $default: null
///
/// 验证 rules 等数组字段的 $default: null 也能被正确解析。
#[test]
fn test_parse_default_null_in_array_field() {
    let input = r#"
rules:
  $default: null
"#;
    let patches = DslParser::parse_str(input, None).unwrap();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0].path, "rules");
    assert!(matches!(patches[0].op, PatchOp::SetDefault));
    assert!(patches[0].value.is_null());
}
