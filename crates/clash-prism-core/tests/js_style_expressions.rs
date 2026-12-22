//! 常见 JavaScript 写法（Zephyr 使用说明里的示例）必须能被求值器正确处理。
//! 这些写法以前会报 Unsupported，在 $filter / $remove 中静默失效。

use clash_prism_core::executor::{evaluate_predicate, evaluate_transform_expr};
use serde_json::json;

fn node() -> serde_json::Value {
    json!({
        "name": "香港 01 (IPLC)",
        "type": "ss",
        "server": "10.0.0.1",
        "port": 443,
        "tls": false,
        "skip-cert-verify": true,
        "alpn": ["h2", "http/1.1"]
    })
}

#[test]
fn strict_equality_operators() {
    let p = node();
    assert!(evaluate_predicate("p.port === 443", &p).unwrap());
    assert!(!evaluate_predicate("p.tls === true", &p).unwrap());
    assert!(evaluate_predicate("p.type !== 'vmess'", &p).unwrap());
    // 字符串里的 === 不改写
    assert!(!evaluate_predicate("p.name == 'a === b'", &p).unwrap());
}

#[test]
fn bracket_field_access_and_truthiness() {
    let p = node();
    assert!(!evaluate_predicate("!p['skip-cert-verify']", &p).unwrap());
    assert!(evaluate_predicate("p[\"skip-cert-verify\"] == true", &p).unwrap());
    assert!(!evaluate_predicate("p.tls", &p).unwrap());
    assert!(evaluate_predicate("!p.missing-field", &p).unwrap());
}

#[test]
fn string_methods() {
    let p = node();
    assert!(
        evaluate_predicate(
            "p.server.startsWith('10.') || p.server.startsWith('192.168.')",
            &p
        )
        .unwrap()
    );
    assert!(evaluate_predicate("p.server.endsWith('.1')", &p).unwrap());
    assert!(evaluate_predicate("p.name.contains('IPLC')", &p).unwrap());
    assert!(evaluate_predicate("p.alpn.includes('h2')", &p).unwrap());
    assert!(!evaluate_predicate("p.alpn.includes('h3')", &p).unwrap());
}

#[test]
fn assignment_style_transforms() {
    let p = node();
    let out = evaluate_transform_expr("p.name = p.name.replace(/\\s*\\(.*\\)/, '')", &p).unwrap();
    assert_eq!(out["name"], "香港 01");
    assert_eq!(out["port"], 443, "other fields are kept");

    let out = evaluate_transform_expr("p.tls = true; p['skip-cert-verify'] = false", &p).unwrap();
    assert_eq!(out["tls"], true);
    assert_eq!(out["skip-cert-verify"], false);

    // 对象写法保持不变
    let out = evaluate_transform_expr("{...p, tls: true}", &p).unwrap();
    assert_eq!(out["tls"], true);
}

#[test]
fn index_of_comparisons() {
    let p = node();
    assert!(evaluate_predicate("p.name.indexOf('IPLC') !== -1", &p).unwrap());
    assert!(evaluate_predicate("p.name.indexOf('IPLC') >= 0", &p).unwrap());
    assert!(evaluate_predicate("p.name.indexOf('日本') === -1", &p).unwrap());
    assert!(!evaluate_predicate("p.name.indexOf('日本') > -1", &p).unwrap());
    assert!(evaluate_predicate("p.type == 'ss' && p.name.indexOf('香港') != -1", &p).unwrap());
}
