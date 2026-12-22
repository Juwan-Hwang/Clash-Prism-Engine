use super::*;

#[test]
fn test_compile_mihomo_yaml() {
    let compiler = TargetCompiler::mihomo();
    let config = serde_json::json!({
        "proxies": [
            {"name": "test", "type": "ss", "server": "example.com", "port": 8388}
        ],
        "rules": ["MATCH,DIRECT"]
    });

    let result = compiler.compile(&config).unwrap();
    assert!(result.contains("proxies:"));
    assert!(result.contains("name: test"));
    assert!(result.contains("rules:"));
    assert!(result.contains("MATCH,DIRECT"));
}

#[test]
fn test_compile_clash_rs_yaml() {
    let compiler = TargetCompiler::clash_rs();
    let config = serde_json::json!({
        "mixed-port": 7890,
        "mode": "rule"
    });

    let result = compiler.compile(&config).unwrap();
    assert!(result.contains("mixed-port: 7890"));
    assert!(result.contains("mode: rule"));
}

#[test]
fn test_compile_json_output() {
    let compiler = TargetCompiler::json_output();
    let config = serde_json::json!({"key": "value"});

    let result = compiler.compile(&config).unwrap();
    assert!(result.starts_with("{"));
    assert!(result.contains("\"key\""));
    assert!(result.contains("\"value\""));
}

#[test]
fn test_empty_config() {
    let compiler = TargetCompiler::mihomo();
    let config = serde_json::json!({});

    let result = compiler.compile(&config).unwrap();
    assert_eq!(result.trim(), "{}");
}

#[test]
fn test_complex_config_roundtrip() {
    let compiler = TargetCompiler::mihomo();
    let config = serde_json::json!({
        "mixed-port": 7890,
        "allow-lan": true,
        "mode": "rule",
        "log-level": "info",
        "dns": {
            "enable": true,
            "ipv6": false,
            "nameserver": ["https://dns.alidns.com/dns-query"]
        },
        "proxies": [],
        "proxy-groups": [
            {"name": "PROXY", "type": "select", "proxies": ["DIRECT"]}
        ],
        "rules": ["MATCH,DIRECT"]
    });

    let yaml_output = compiler.compile(&config).unwrap();

    // 验证关键结构存在
    assert!(yaml_output.contains("mixed-port:"));
    assert!(yaml_output.contains("dns:"));
    assert!(yaml_output.contains("enable:"));
    assert!(yaml_output.contains("proxy-groups:"));
    assert!(yaml_output.contains("rules:"));

    // 验证可以反向解析（round-trip）
    let parsed: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml_output).unwrap();
    assert!(parsed.get("mixed-port").is_some());
    assert!(parsed.get("dns").is_some());
}

// ─── §4.6 原子写入测试 ───

#[test]
fn test_atomic_write_creates_file() {
    let compiler = TargetCompiler::mihomo();
    let config = serde_json::json!({"mixed-port": 7890});
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yaml");

    let bytes = compiler.atomic_write(&config, &path).unwrap();
    assert!(bytes > 0);
    assert!(path.exists());

    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("mixed-port:"));
}

#[test]
fn test_atomic_write_overwrites_existing() {
    let compiler = TargetCompiler::mihomo();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yaml");

    // 第一次写入
    compiler
        .atomic_write(&serde_json::json!({"port": 1111}), &path)
        .unwrap();
    // 第二次写入（原子替换）
    compiler
        .atomic_write(&serde_json::json!({"port": 2222}), &path)
        .unwrap();

    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("2222"));
    assert!(!content.contains("1111"));
}

#[test]
fn test_atomic_write_creates_parent_dirs() {
    let compiler = TargetCompiler::mihomo();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("sub").join("config.yaml");

    let result = compiler.atomic_write(&serde_json::json!({}), &path);
    assert!(result.is_ok());
    assert!(path.exists());
}

// ─── §4.6 热重载测试 ───

#[test]
fn test_hot_reload_none_strategy() {
    let compiler = TargetCompiler::mihomo();
    let result = compiler.notify_hot_reload(
        std::path::Path::new("/tmp/test.yaml"),
        HotReloadStrategy::None,
    );
    let reload = result.unwrap();
    assert!(reload.success);
    assert_eq!(reload.strategy, "none");
}

#[test]
fn test_write_and_reload_combined() {
    let compiler = TargetCompiler::json_output();
    let config = serde_json::json!({"key": "value"});
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("output.json");

    let (bytes, reload) = compiler
        .write_and_reload(&config, &path, HotReloadStrategy::None)
        .unwrap();

    assert!(bytes > 0);
    assert!(reload.success);
    assert!(path.exists());
}

// ─── v2 表驱动字段映射测试 ───

#[test]
fn test_adapt_remove_field_for_clash_rs() {
    let compiler = TargetCompiler::clash_rs();
    let config = serde_json::json!({
        "tun": {
            "enable": true,
            "device": "Meta",
            "stack": "mixed"
        }
    });

    let result = compiler.compile(&config).unwrap();
    let parsed: serde_yaml_ng::Value = serde_yaml_ng::from_str(&result).unwrap();
    let tun = &parsed["tun"];
    assert!(tun.get("device").is_none(), "tun.device 应被移除");
    assert!(
        tun.get("interface-name").is_some(),
        "tun.interface-name 应存在"
    );
    assert!(tun.get("enable").is_some(), "tun.enable 应存在");
}

#[test]
fn test_adapt_no_change_for_mihomo() {
    let compiler = TargetCompiler::mihomo();
    let config = serde_json::json!({
        "tun": {
            "enable": true,
            "device": "Meta",
            "stack": "mixed"
        }
    });

    let result = compiler.compile(&config).unwrap();
    // All fields should remain for mihomo
    assert!(result.contains("device"));
    assert!(result.contains("stack"));
    assert!(result.contains("enable"));
}

#[test]
fn test_adapt_remove_nonexistent_field() {
    let compiler = TargetCompiler::clash_rs();
    let config = serde_json::json!({
        "dns": {"enable": true}
    });

    // Should not panic when field doesn't exist
    let result = compiler.compile(&config).unwrap();
    assert!(result.contains("enable"));
}

// ─── 原子写入扩展测试 ───

/// 权限保留：替换已存在的文件后，新文件应继承原文件的权限模式。
/// 验证 atomic_write 在 Unix 系统上正确复制 metadata.permissions。
#[test]
fn test_atomic_write_preserves_permissions() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let compiler = TargetCompiler::mihomo();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");

        // 第一次写入
        compiler
            .atomic_write(&serde_json::json!({"port": 1111}), &path)
            .unwrap();

        // 设置特定权限 0o644
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        // 第二次原子写入（应保留权限）
        compiler
            .atomic_write(&serde_json::json!({"port": 2222}), &path)
            .unwrap();

        let metadata = std::fs::metadata(&path).unwrap();
        let mode = metadata.permissions().mode() & 0o777;
        assert_eq!(mode, 0o644, "原子替换后文件权限应保持 0o644");
    }
    #[cfg(not(unix))]
    {
        // 非 Unix 系统跳过权限测试
    }
}

/// 边界：空内容写入。空 JSON 对象 {} 编译后应产生有效输出。
#[test]
fn test_atomic_write_empty_content() {
    let compiler = TargetCompiler::mihomo();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.yaml");

    let bytes = compiler
        .atomic_write(&serde_json::json!({}), &path)
        .unwrap();
    assert!(bytes > 0, "空配置编译后仍应产生输出");
    assert!(path.exists());

    let content = std::fs::read_to_string(&path).unwrap();
    assert!(!content.is_empty(), "文件不应为空");
}

/// 边界：大文件写入（>1MB）。验证原子写入能正确处理大配置。
#[test]
fn test_atomic_write_large_content() {
    let compiler = TargetCompiler::mihomo();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.yaml");

    // 构造一个超过 1MB 的 JSON 配置（大量代理节点）
    let mut proxies = Vec::new();
    for i in 0..5000 {
        proxies.push(serde_json::json!({
            "name": format!("proxy-{:04}-长名称测试节点用于验证大文件写入功能", i),
            "type": "ss",
            "server": format!("server-{}.example.com", i),
            "port": 8388 + (i % 1000)
        }));
    }
    let config = serde_json::json!({
        "proxies": proxies,
        "rules": ["MATCH,DIRECT"]
    });

    let bytes = compiler.atomic_write(&config, &path).unwrap();
    assert!(bytes > 100_000, "写入字节数应超过 100KB，实际: {}", bytes);
    assert!(path.exists());

    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("proxies:"));
}

/// Unicode 内容：中文、emoji、零宽字符。验证原子写入正确处理多字节字符。
#[test]
fn test_atomic_write_unicode_content() {
    let compiler = TargetCompiler::mihomo();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unicode.yaml");

    let config = serde_json::json!({
        "proxies": [
            {
                "name": "🇭🇰 香港 IPLC 节点 \u{200B}零宽空格\u{200C}零宽非连接符",
                "type": "ss",
                "server": "hk.example.com"
            },
            {
                "name": "🇯🇵 日本 🇺🇸 美国 🇸🇬 新加坡",
                "type": "vmess",
                "server": "jp.example.com"
            },
            {
                "name": "测试中文混合English和特殊字符★☆♪♫",
                "type": "trojan",
                "server": "test.example.com"
            }
        ]
    });

    let bytes = compiler.atomic_write(&config, &path).unwrap();
    assert!(bytes > 0);
    assert!(path.exists());

    let content = std::fs::read_to_string(&path).unwrap();
    // 验证 Unicode 内容被正确写入
    assert!(content.contains("香港"));
    assert!(content.contains("日本"));
    assert!(content.contains("美国"));
}

/// 并发：多线程同时原子写入不同文件，验证线程安全性。
/// 每个线程写入不同的目标文件，不应出现数据竞争或文件损坏。
#[test]
fn test_atomic_write_concurrent() {
    use std::sync::Arc;
    use std::thread;

    let compiler = Arc::new(TargetCompiler::mihomo());
    let dir = Arc::new(tempfile::tempdir().unwrap());
    let num_threads = 8;

    let handles: Vec<_> = (0..num_threads)
        .map(|i| {
            let compiler = Arc::clone(&compiler);
            let dir = Arc::clone(&dir);
            thread::spawn(move || {
                let path = dir.path().join(format!("concurrent-{}.yaml", i));
                let config = serde_json::json!({
                    "thread": i,
                    "data": format!("来自线程 {} 的数据", i)
                });
                let bytes = compiler.atomic_write(&config, &path).unwrap();
                (i, bytes, path)
            })
        })
        .collect();

    for handle in handles {
        let (i, bytes, path) = handle.join().unwrap();
        assert!(bytes > 0, "线程 {} 写入字节数应大于 0", i);
        assert!(path.exists(), "线程 {} 的文件应存在", i);

        // 验证文件内容正确（未被其他线程覆盖）
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(
            content.contains(&format!("thread: {}", i)),
            "线程 {} 的文件内容应包含正确的 thread 标识",
            i
        );
    }
}
