use super::*;
use crate::ir::PatchOp;
use crate::source::SourceKind;

fn make_test_trace(
    _id: &str,
    file: Option<&str>,
    op: PatchOp,
    matched: bool,
    summary: TraceSummary,
) -> ExecutionTrace {
    ExecutionTrace::new(
        PatchId::new(),
        crate::source::PatchSource {
            kind: SourceKind::YamlFile,
            file: file.map(|s| s.to_string()),
            line: None,
            plugin_id: None,
        },
        op,
        42,
        matched,
        summary,
        vec![],
    )
}

#[test]
fn test_statistics_empty() {
    let mgr = TraceManager::new();
    let stats = mgr.statistics();
    assert_eq!(stats.total_patches, 0);
    assert_eq!(stats.succeeded, 0);
    assert_eq!(stats.skipped, 0);
}

#[test]
fn test_statistics_mixed_results() {
    let mut mgr = TraceManager::new();
    mgr.push(
        make_test_trace(
            "1",
            Some("a.yaml"),
            PatchOp::DeepMerge,
            true,
            TraceSummary::new(1, 0, 2, 5, 8, 10),
        ),
        Patch::new(
            crate::source::PatchSource {
                kind: SourceKind::Builtin,
                file: None,
                line: None,
                plugin_id: None,
            },
            crate::scope::Scope::Global,
            "dns",
            PatchOp::DeepMerge,
            serde_json::json!({}),
        ),
    );
    mgr.push(
        make_test_trace(
            "2",
            Some("b.yaml"),
            PatchOp::Append,
            false,
            TraceSummary::new(0, 0, 0, 3, 3, 3),
        ),
        Patch::new(
            crate::source::PatchSource {
                kind: SourceKind::Builtin,
                file: None,
                line: None,
                plugin_id: None,
            },
            crate::scope::Scope::Global,
            "rules",
            PatchOp::Append,
            serde_json::json!([]),
        ),
    );
    mgr.push(
        make_test_trace(
            "3",
            Some("a.yaml"),
            PatchOp::SetDefault,
            true,
            TraceSummary::new(0, 0, 1, 0, 0, 1),
        ),
        Patch::new(
            crate::source::PatchSource {
                kind: SourceKind::Builtin,
                file: None,
                line: None,
                plugin_id: None,
            },
            crate::scope::Scope::Global,
            "tun",
            PatchOp::SetDefault,
            serde_json::json!({}),
        ),
    );

    let stats = mgr.statistics();
    assert_eq!(stats.total_patches, 3);
    assert_eq!(stats.succeeded, 2);
    assert_eq!(stats.skipped, 1);
    assert_eq!(stats.total_added, 1);
    assert_eq!(stats.total_modified, 3); // 2 + 1
    assert_eq!(stats.total_duration_us, 126); // 42 * 3
}

#[test]
fn test_filter_by_source_file() {
    let mut mgr = TraceManager::new();
    mgr.push(
        make_test_trace(
            "1",
            Some("/path/to/base-dns.yaml"),
            PatchOp::DeepMerge,
            true,
            TraceSummary::new(0, 0, 0, 0, 0, 0),
        ),
        Patch::new(
            crate::source::PatchSource {
                kind: SourceKind::Builtin,
                file: None,
                line: None,
                plugin_id: None,
            },
            crate::scope::Scope::Global,
            "dns",
            PatchOp::DeepMerge,
            serde_json::json!({}),
        ),
    );
    mgr.push(
        make_test_trace(
            "2",
            Some("/path/to/rules.yaml"),
            PatchOp::Append,
            true,
            TraceSummary::new(0, 0, 0, 0, 0, 0),
        ),
        Patch::new(
            crate::source::PatchSource {
                kind: SourceKind::Builtin,
                file: None,
                line: None,
                plugin_id: None,
            },
            crate::scope::Scope::Global,
            "rules",
            PatchOp::Append,
            serde_json::json!([]),
        ),
    );

    let filtered = mgr.filter_by_source_file("base-dns");
    assert_eq!(filtered.len(), 1);

    let all = mgr.filter_by_source_file(".yaml");
    assert_eq!(all.len(), 2);
}

#[test]
fn test_filter_by_op() {
    let mut mgr = TraceManager::new();
    mgr.push(
        make_test_trace(
            "1",
            None,
            PatchOp::DeepMerge,
            true,
            TraceSummary::new(0, 0, 0, 0, 0, 0),
        ),
        Patch::new(
            crate::source::PatchSource {
                kind: SourceKind::Builtin,
                file: None,
                line: None,
                plugin_id: None,
            },
            crate::scope::Scope::Global,
            "a",
            PatchOp::DeepMerge,
            serde_json::json!({}),
        ),
    );
    mgr.push(
        make_test_trace(
            "2",
            None,
            PatchOp::DeepMerge,
            true,
            TraceSummary::new(0, 0, 0, 0, 0, 0),
        ),
        Patch::new(
            crate::source::PatchSource {
                kind: SourceKind::Builtin,
                file: None,
                line: None,
                plugin_id: None,
            },
            crate::scope::Scope::Global,
            "b",
            PatchOp::DeepMerge,
            serde_json::json!({}),
        ),
    );
    mgr.push(
        make_test_trace(
            "3",
            None,
            PatchOp::Append,
            true,
            TraceSummary::new(0, 0, 0, 0, 0, 0),
        ),
        Patch::new(
            crate::source::PatchSource {
                kind: SourceKind::Builtin,
                file: None,
                line: None,
                plugin_id: None,
            },
            crate::scope::Scope::Global,
            "c",
            PatchOp::Append,
            serde_json::json!([]),
        ),
    );

    let merges = mgr.filter_by_op(&PatchOp::DeepMerge);
    assert_eq!(merges.len(), 2);

    let appends = mgr.filter_by_op(&PatchOp::Append);
    assert_eq!(appends.len(), 1);
}

#[test]
fn test_affected_paths_dedup() {
    let mut mgr = TraceManager::new();
    // 同一路径被多个 patch 修改 → 去重后只出现一次
    for _ in 0..3 {
        mgr.push(
            make_test_trace(
                "x",
                None,
                PatchOp::DeepMerge,
                true,
                TraceSummary::new(0, 0, 0, 0, 0, 0),
            ),
            Patch::new(
                crate::source::PatchSource {
                    kind: SourceKind::Builtin,
                    file: None,
                    line: None,
                    plugin_id: None,
                },
                crate::scope::Scope::Global,
                "dns",
                PatchOp::DeepMerge,
                serde_json::json!({}),
            ),
        );
    }
    mgr.push(
        make_test_trace(
            "y",
            None,
            PatchOp::Append,
            true,
            TraceSummary::new(0, 0, 0, 0, 0, 0),
        ),
        Patch::new(
            crate::source::PatchSource {
                kind: SourceKind::Builtin,
                file: None,
                line: None,
                plugin_id: None,
            },
            crate::scope::Scope::Global,
            "rules",
            PatchOp::Append,
            serde_json::json!([]),
        ),
    );

    let paths = mgr.affected_paths();
    assert_eq!(paths.len(), 2); // dns + rules（去重）
    assert!(paths.contains(&"dns".to_string()));
    assert!(paths.contains(&"rules".to_string()));
}

#[test]
fn test_full_report_contains_header() {
    let mgr = TraceManager::new();
    let report = mgr.full_report();
    assert!(report.contains("Prism Engine 执行追踪报告"));
    assert!(report.contains("总览"));
}

/// 验证 replay_at_step 与手动 apply_patch_simple 的一致性。
///
/// 确保 replay 机制能正确复现单步 Patch 执行的结果，
/// 这是 Explain View 和 Diff View 功能正确性的基础。
#[test]
fn test_replay_consistency_basic() {
    use crate::scope::Scope;

    // 1. 创建简单的 base_config
    let base_config = serde_json::json!({
        "dns": { "enable": false },
        "mixed-port": 7890
    });

    // 2. 创建一个简单的 Patch（DeepMerge 操作）
    let patch = Patch::new(
        crate::source::PatchSource {
            kind: SourceKind::Builtin,
            file: None,
            line: None,
            plugin_id: None,
        },
        Scope::Global,
        "dns",
        PatchOp::DeepMerge,
        serde_json::json!({ "enable": true, "nameserver": ["8.8.8.8"] }),
    );

    // 3. 手动执行 apply_patch_simple 得到结果 A
    let mut config_a = base_config.clone();
    apply_patch_simple(&mut config_a, &patch);

    // 4. 创建 TraceManager 并 push patch，然后使用 replay_at_step(0) 得到结果 B
    let mut mgr = TraceManager::new();
    let trace = ExecutionTrace::new(
        patch.id.clone(),
        crate::source::PatchSource {
            kind: SourceKind::Builtin,
            file: None,
            line: None,
            plugin_id: None,
        },
        PatchOp::DeepMerge,
        0,
        true,
        TraceSummary::new(0, 0, 1, 1, 1, 2),
        vec![],
    );
    mgr.push(trace, patch.clone());

    let context = crate::executor::ExecutionContext::default();
    let config_b = mgr
        .replay_at_step(0, &base_config, &context)
        .expect("replay_at_step(0) 应返回 Some");

    // 5. 断言 A == B
    assert_eq!(
        config_a, config_b,
        "手动 apply_patch_simple 结果应与 replay_at_step(0) 一致"
    );

    // 额外验证：DeepMerge 应正确合并字段
    assert_eq!(config_a["dns"]["enable"], true);
    assert_eq!(
        config_a["dns"]["nameserver"],
        serde_json::json!(["8.8.8.8"])
    );
    // 原始字段不受影响
    assert_eq!(config_a["mixed-port"], 7890);
}

#[test]
fn test_replay_out_of_range() {
    let mgr = TraceManager::new();
    let base_config = serde_json::json!({});
    let context = crate::executor::ExecutionContext::default();
    assert!(
        mgr.replay_at_step(0, &base_config, &context).is_none(),
        "空 TraceManager 调用 replay_at_step(0) 应返回 None"
    );
}

#[test]
fn test_replay_step_exceeds_length() {
    let mut mgr = TraceManager::new();
    mgr.push(
        make_test_trace(
            "only",
            None,
            PatchOp::DeepMerge,
            true,
            TraceSummary::new(0, 0, 0, 0, 0, 0),
        ),
        Patch::new(
            crate::source::PatchSource {
                kind: SourceKind::Builtin,
                file: None,
                line: None,
                plugin_id: None,
            },
            crate::scope::Scope::Global,
            "dns",
            PatchOp::DeepMerge,
            serde_json::json!({}),
        ),
    );
    let base_config = serde_json::json!({});
    let context = crate::executor::ExecutionContext::default();
    // 只有 1 个 trace (index 0)，请求 index 1 应返回 None
    assert!(
        mgr.replay_at_step(1, &base_config, &context).is_none(),
        "有 1 个 trace 时调用 replay_at_step(1) 应返回 None"
    );
}

#[test]
fn test_import_length_mismatch() {
    let mut mgr = TraceManager::new();
    let trace = make_test_trace(
        "1",
        None,
        PatchOp::DeepMerge,
        true,
        TraceSummary::new(0, 0, 0, 0, 0, 0),
    );
    let patch = Patch::new(
        crate::source::PatchSource {
            kind: SourceKind::Builtin,
            file: None,
            line: None,
            plugin_id: None,
        },
        crate::scope::Scope::Global,
        "dns",
        PatchOp::DeepMerge,
        serde_json::json!({}),
    );
    // 1 个 trace + 2 个 patches → 长度不一致
    let result = mgr.import(vec![trace], vec![patch.clone(), patch]);
    assert!(result.is_err(), "traces 和 configs 长度不一致时应返回 Err");
}

#[test]
fn test_statistics_total_removed_zero() {
    let mut mgr = TraceManager::new();
    // 只添加 added 操作，没有 removed
    mgr.push(
        make_test_trace(
            "1",
            None,
            PatchOp::Append,
            true,
            TraceSummary::new(3, 0, 0, 0, 0, 3),
        ),
        Patch::new(
            crate::source::PatchSource {
                kind: SourceKind::Builtin,
                file: None,
                line: None,
                plugin_id: None,
            },
            crate::scope::Scope::Global,
            "rules",
            PatchOp::Append,
            serde_json::json!([]),
        ),
    );
    mgr.push(
        make_test_trace(
            "2",
            None,
            PatchOp::Prepend,
            true,
            TraceSummary::new(2, 0, 1, 0, 0, 2),
        ),
        Patch::new(
            crate::source::PatchSource {
                kind: SourceKind::Builtin,
                file: None,
                line: None,
                plugin_id: None,
            },
            crate::scope::Scope::Global,
            "rules",
            PatchOp::Prepend,
            serde_json::json!([]),
        ),
    );
    let stats = mgr.statistics();
    assert_eq!(
        stats.total_removed, 0,
        "没有 remove 操作时 total_removed 应为 0"
    );
}

#[test]
fn test_statistics_avg_duration() {
    let mut mgr = TraceManager::new();
    // 3 个 succeeded trace，duration 分别为 100、200、300 → total=600, avg=200
    for duration in [100u64, 200, 300] {
        let mut trace = make_test_trace(
            "x",
            None,
            PatchOp::DeepMerge,
            true,
            TraceSummary::new(0, 0, 0, 0, 0, 0),
        );
        trace.duration_us = duration;
        mgr.push(
            trace,
            Patch::new(
                crate::source::PatchSource {
                    kind: SourceKind::Builtin,
                    file: None,
                    line: None,
                    plugin_id: None,
                },
                crate::scope::Scope::Global,
                "dns",
                PatchOp::DeepMerge,
                serde_json::json!({}),
            ),
        );
    }
    let stats = mgr.statistics();
    assert_eq!(stats.succeeded, 3);
    assert_eq!(stats.total_duration_us, 600);
    assert_eq!(
        stats.avg_duration_us, 200,
        "avg_duration_us 应等于 total_duration_us / succeeded"
    );
}
