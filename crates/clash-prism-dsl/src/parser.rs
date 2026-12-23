//! DSL 解析器 — 将 .prism.yaml 文件解析为 Patch IR
//!
//! ## 解析流程
//!
//! 1. 使用 serde_yaml_ng 读取 YAML 文件为 Value
//! 2. 提取元数据（__when__、__after__）
//! 3. 遍历每个顶层键，识别操作类型（$ 前缀键 vs 普通键）
//! 4. 按 §2.4 固定执行顺序编译操作
//! 5. 静态字段白名单校验

use std::path::{Path, PathBuf};

use clash_prism_core::compiler::ConditionPrecompiler;
use clash_prism_core::error::{PrismError, Result};
use clash_prism_core::ir::{CompiledPredicate, DependencyRef, Patch, PatchOp, SubOp};
use clash_prism_core::scope::Scope;
use clash_prism_core::source::PatchSource;

/// DSL 操作符前缀
const OP_PREFIX: char = '$';

/// 元数据键名
const META_WHEN: &str = "__when__";
const META_AFTER: &str = "__after__";
const META_VARS: &str = "__vars__";

/// All valid DSL operations (enforced at parse time).
///
/// Note: `DeepMerge` is the **implicit default operation** — it does NOT use a `$` prefix.
/// When a YAML key has no `$`-prefixed operations (e.g., plain `dns: { enable: true }`),
/// the parser treats it as a DeepMerge. Therefore, DeepMerge is intentionally absent
/// from this list. The 7 explicit operations below all require the `$` prefix.
///
/// **Single source of truth**: `schema.rs` auto-generates the JSON Schema from this constant.
/// When adding/removing operators, update this list and `compile_path_group()`.
pub const VALID_OPS: &[&str] = &[
    "$override",
    "$prepend",
    "$append",
    "$filter",
    "$transform",
    "$remove",
    "$default",
];

/// Prism DSL 解析器
pub struct DslParser;

impl DslParser {
    /// 解析单个 .prism.yaml 文件，返回一组 Patches
    pub fn parse_file(file_path: impl AsRef<Path>) -> Result<Vec<Patch>> {
        let file_path = file_path.as_ref();
        let content = std::fs::read_to_string(file_path).map_err(|e| PrismError::DslParse {
            message: format!("Failed to read file: {}", e),
            file: Some(file_path.to_path_buf()),
            line: None,
        })?;

        Self::parse_str(&content, Some(file_path.to_path_buf()))
    }

    /// 从字符串解析 .prism.yaml 内容
    pub fn parse_str(content: &str, file_path: Option<PathBuf>) -> Result<Vec<Patch>> {
        // 1. 解析 YAML
        let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(content)?;

        // 2. 提取为 serde_yaml_ng::Mapping
        let mapping = match value {
            serde_yaml_ng::Value::Mapping(m) => m,
            _ => {
                return Err(PrismError::DslParse {
                    message: "Prism DSL file must be a YAML mapping (dict)".into(),
                    file: file_path.clone(),
                    line: None,
                });
            }
        };

        // 3. 提取元数据
        Self::check_when_uniqueness(&mapping, &file_path)?;
        let scope = Self::extract_scope(&mapping, &file_path)?;
        let after_deps = Self::extract_after_dependencies(&mapping, &file_path)?;

        // 4. 收集所有非元数据的键并按路径分组
        //    同一路径下的多个 $ 操作合并为一个 Patch（内部按固定顺序处理）
        let mut patches = Vec::new();

        // 分组：普通键路径 → 该路径下的所有操作
        let mut path_groups: std::collections::BTreeMap<String, serde_yaml_ng::Mapping> =
            std::collections::BTreeMap::new();

        for (key, val) in &mapping {
            let key_str = match key.as_str() {
                Some(s) => s,
                None => {
                    // YAML 非字符串键静默回退时添加 warn 日志
                    tracing::warn!(
                        target = "clash_prism_dsl",
                        key_type = ?key,
                        file_path = ?file_path,
                        "YAML 键为非字符串类型，已跳过该条目"
                    );
                    continue;
                }
            };
            if key_str.starts_with("__") && key_str.ends_with("__") {
                continue; // 跳过元数据
            }

            if let Some(path) = Self::resolve_target_path(key_str) {
                // 检查值是否为包含 $ 操作符的映射
                // 例如: tun: { $override: { enable: true } }
                // 需要将内层的 $ 操作符键提取到 ops_mapping 中
                if let Some(inner_mapping) = val.as_mapping() {
                    let has_dsl_op = inner_mapping
                        .keys()
                        .any(|k| k.as_str().map(|s| s.starts_with('$')).unwrap_or(false));
                    if has_dsl_op {
                        // 将内层映射的所有键值对直接作为该路径的操作
                        let entry = path_groups.entry(path).or_default();
                        // $ 操作直接作为该路径的操作；同级的普通键收集为 { 路径键: {...} }，
                        // 以 DeepMerge 与这些操作一起执行（否则会被丢弃或丢失键名）。
                        let mut plain = serde_yaml_ng::Mapping::new();
                        for (inner_key, inner_val) in inner_mapping {
                            if inner_key.as_str().is_some_and(|k| k.starts_with('$')) {
                                entry.insert(inner_key.clone(), inner_val.clone());
                            } else {
                                plain.insert(inner_key.clone(), inner_val.clone());
                            }
                        }
                        if !plain.is_empty() {
                            entry.insert(key.clone(), serde_yaml_ng::Value::Mapping(plain));
                        }
                        continue;
                    }
                }

                path_groups
                    .entry(path)
                    .or_default()
                    .insert(key.clone(), val.clone());
            }
        }

        // 5. 对每个路径组编译 Patch
        for (path, ops_mapping) in &path_groups {
            let patch =
                Self::compile_path_group(path, ops_mapping, &scope, &after_deps, &file_path)?;
            if let Some(p) = patch {
                patches.push(p);
            }
        }

        Ok(patches)
    }

    /// 检查 `__when__` 唯一性（§2.3：一个文件只能有一个 `__when__`）
    fn check_when_uniqueness(
        mapping: &serde_yaml_ng::Mapping,
        file_path: &Option<PathBuf>,
    ) -> Result<()> {
        let when_count = mapping
            .keys()
            .filter(|k| k.as_str() == Some(META_WHEN))
            .count();
        if when_count > 1 {
            return Err(PrismError::DslParse {
                message: format!(
                    "found {} `__when__` declarations in one file (only one is allowed)",
                    when_count
                ),
                file: file_path.clone(),
                line: None,
            });
        }
        Ok(())
    }

    /// 提取作用域（从 __when__ 元数据）
    fn extract_scope(
        mapping: &serde_yaml_ng::Mapping,
        file_path: &Option<PathBuf>,
    ) -> Result<Scope> {
        match mapping.get(serde_yaml_ng::Value::String(META_WHEN.into())) {
            Some(when_val) => {
                let when_map = when_val.as_mapping().ok_or_else(|| PrismError::DslParse {
                    message: "__when__ must be a mapping (dict)".into(),
                    file: file_path.clone(),
                    line: None,
                })?;
                ConditionPrecompiler::compile_when(when_map).map_err(|e| PrismError::DslParse {
                    message: e.to_string(),
                    file: file_path.clone(),
                    line: None,
                })
            }
            None => Ok(Scope::Global),
        }
    }

    /// 提取依赖声明（从 __after__ 元数据）
    fn extract_after_dependencies(
        mapping: &serde_yaml_ng::Mapping,
        file_path: &Option<PathBuf>,
    ) -> Result<Vec<DependencyRef>> {
        match mapping.get(serde_yaml_ng::Value::String(META_AFTER.into())) {
            Some(after_val) => match after_val {
                serde_yaml_ng::Value::String(s) => {
                    Ok(vec![DependencyRef::FileName(s.as_str().to_string())])
                }
                serde_yaml_ng::Value::Sequence(seq) => {
                    let mut deps = vec![];
                    for item in seq {
                        if let Some(s) = item.as_str() {
                            deps.push(DependencyRef::FileName(s.to_string()));
                        }
                    }
                    Ok(deps)
                }
                _ => Err(PrismError::DslParse {
                    message: "__after__ 必须是字符串或字符串数组".into(),
                    file: file_path.clone(),
                    line: None,
                }),
            },
            None => Ok(vec![]),
        }
    }

    /// 提取变量声明（从 `__vars__` 元数据）
    ///
    /// 返回文件级变量名到默认值的映射。这些默认值在编译时作为变量模板的兜底，
    /// 优先级低于 `PrismHost::get_variables()` 提供的运行时值。
    fn extract_variables(
        mapping: &serde_yaml_ng::Mapping,
        file_path: &Option<PathBuf>,
    ) -> Result<std::collections::HashMap<String, String>> {
        match mapping.get(serde_yaml_ng::Value::String(META_VARS.into())) {
            Some(vars_val) => {
                let vars_map = vars_val.as_mapping().ok_or_else(|| PrismError::DslParse {
                    message: "`__vars__` must be a mapping (dict)".into(),
                    file: file_path.clone(),
                    line: None,
                })?;

                let mut vars = std::collections::HashMap::new();
                for (key, val) in vars_map {
                    let name = key.as_str().ok_or_else(|| PrismError::DslParse {
                        message: "`__vars__` keys must be strings".into(),
                        file: file_path.clone(),
                        line: None,
                    })?;

                    let default_val = val.as_str().ok_or_else(|| PrismError::DslParse {
                        message: format!(
                            "`__vars__.{}` value must be a string, got {}",
                            name,
                            match val {
                                serde_yaml_ng::Value::Number(_) => "number",
                                serde_yaml_ng::Value::Bool(_) => "boolean",
                                serde_yaml_ng::Value::Sequence(_) => "array",
                                serde_yaml_ng::Value::Mapping(_) => "mapping",
                                serde_yaml_ng::Value::Null => "null",
                                _ => "other",
                            }
                        ),
                        file: file_path.clone(),
                        line: None,
                    })?;

                    vars.insert(name.to_string(), default_val.to_string());
                }
                Ok(vars)
            }
            None => Ok(std::collections::HashMap::new()),
        }
    }

    /// 从字符串解析 .prism.yaml 内容，同时提取 `__vars__` 变量声明
    ///
    /// 返回 `(patches, file_vars)`，其中 `file_vars` 是该文件中 `__vars__` 声明的
    /// 变量默认值映射。调用方应将这些默认值与 `PrismHost::get_variables()` 合并
    /// 后用于模板替换。
    pub fn parse_str_with_vars(
        content: &str,
        file_path: Option<PathBuf>,
    ) -> Result<(Vec<Patch>, std::collections::HashMap<String, String>)> {
        let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(content)?;

        let mapping = match value {
            serde_yaml_ng::Value::Mapping(m) => m,
            _ => {
                return Err(PrismError::DslParse {
                    message: "Prism DSL file must be a YAML mapping (dict)".into(),
                    file: file_path.clone(),
                    line: None,
                });
            }
        };

        Self::check_when_uniqueness(&mapping, &file_path)?;
        let scope = Self::extract_scope(&mapping, &file_path)?;
        let after_deps = Self::extract_after_dependencies(&mapping, &file_path)?;
        let file_vars = Self::extract_variables(&mapping, &file_path)?;

        let mut patches = Vec::new();
        let mut path_groups: std::collections::BTreeMap<String, serde_yaml_ng::Mapping> =
            std::collections::BTreeMap::new();

        for (key, val) in &mapping {
            let key_str = match key.as_str() {
                Some(s) => s,
                None => {
                    tracing::warn!(
                        target = "clash_prism_dsl",
                        key_type = ?key,
                        file_path = ?file_path,
                        "YAML 键为非字符串类型，已跳过该条目"
                    );
                    continue;
                }
            };
            if key_str.starts_with("__") && key_str.ends_with("__") {
                continue;
            }

            if let Some(path) = Self::resolve_target_path(key_str) {
                if let Some(inner_mapping) = val.as_mapping() {
                    let has_dsl_op = inner_mapping
                        .keys()
                        .any(|k| k.as_str().map(|s| s.starts_with('$')).unwrap_or(false));
                    if has_dsl_op {
                        let entry = path_groups.entry(path).or_default();
                        // $ 操作直接作为该路径的操作；同级的普通键收集为 { 路径键: {...} }，
                        // 以 DeepMerge 与这些操作一起执行（否则会被丢弃或丢失键名）。
                        let mut plain = serde_yaml_ng::Mapping::new();
                        for (inner_key, inner_val) in inner_mapping {
                            if inner_key.as_str().is_some_and(|k| k.starts_with('$')) {
                                entry.insert(inner_key.clone(), inner_val.clone());
                            } else {
                                plain.insert(inner_key.clone(), inner_val.clone());
                            }
                        }
                        if !plain.is_empty() {
                            entry.insert(key.clone(), serde_yaml_ng::Value::Mapping(plain));
                        }
                        continue;
                    }
                }

                path_groups
                    .entry(path)
                    .or_default()
                    .insert(key.clone(), val.clone());
            }
        }

        for (path, ops_mapping) in &path_groups {
            let patch =
                Self::compile_path_group(path, ops_mapping, &scope, &after_deps, &file_path)?;
            if let Some(p) = patch {
                patches.push(p);
            }
        }

        Ok((patches, file_vars))
    }

    /// 解析目标路径：$ 操作符的父级键即为目标路径
    ///
    /// 例如：
    /// - `dns:` → 路径 "dns"
    /// - `rules:` → 路径 "rules"
    /// - `proxies:` → 路径 "proxies"
    fn resolve_target_path(key: &str) -> Option<String> {
        if key.starts_with(OP_PREFIX) || key.starts_with("__") {
            None // 操作符和元数据不是目标路径
        } else {
            Some(key.to_string())
        }
    }

    /// 编译单个路径下的所有操作为一个或多个 Patch
    ///
    /// 核心逻辑：按照固定执行顺序处理同一键下的多个操作
    ///
    /// ## DeepMerge 隐式操作
    ///
    /// DeepMerge 是**隐式默认操作**，不使用 `$` 前缀。当 `ops_mapping` 中存在
    /// 非 `$` 前缀的普通键（如 `dns: { enable: true }` 中的 `enable`）时，
    /// 这些键值对会被收集为 DeepMerge 的合并源。DeepMerge 与其他显式操作
    /// （`$filter`、`$prepend` 等）可以共存于同一个路径组中。
    fn compile_path_group(
        path: &str,
        ops_mapping: &serde_yaml_ng::Mapping,
        scope: &Scope,
        after_deps: &[DependencyRef],
        file_path: &Option<PathBuf>,
    ) -> Result<Option<Patch>> {
        use serde_yaml_ng::Value;

        // 检查是否有 $override（独占操作）
        if ops_mapping.contains_key(Value::String("$override".into())) {
            if ops_mapping.len() > 1 {
                // $override 不能与其他操作混用
                return Err(PrismError::OverrideConflict {
                    field: path.to_string(),
                });
            }

            let override_val = ops_mapping.get(Value::String("$override".into())).unwrap();
            let json_val = yaml_value_to_json(override_val).map_err(|e| PrismError::DslParse {
                message: e,
                file: file_path.clone(),
                line: None,
            })?;

            let source = PatchSource::yaml_file(
                file_path
                    .as_ref()
                    .and_then(|p| p.to_str())
                    .unwrap_or("unknown")
                    .to_string(),
                None,
            );

            let mut patch = Patch::new(source, scope.clone(), path, PatchOp::Override, json_val);
            for dep in after_deps {
                patch = patch.with_after(dep.clone());
            }

            return Ok(Some(patch));
        }

        // 非独占模式：收集所有操作，按固定顺序编译
        //
        // 固定执行顺序: $filter → $remove → $transform → $prepend → $append
        // 普通键（无 $ 前缀）作为 DeepMerge 处理
        // $default 作为 SetDefault 处理

        let mut has_ops = false;
        let mut filter_expr = None;
        let mut remove_expr = None;
        let mut transform_expr = None;
        let mut prepend_val = None;
        let mut append_val = None;
        let mut default_val = None;
        let mut merge_val: Option<serde_json::Value> = None;

        for (key, val) in ops_mapping {
            let key_str = match key.as_str() {
                Some(s) if !s.is_empty() => s,
                _ => {
                    // 而非静默映射为空字符串进入 match（可能导致意外的 DeepMerge 行为）。
                    let key_repr = key.as_str().unwrap_or("(non-string key)");
                    return Err(PrismError::DslParse {
                        message: format!(
                            "路径 '{}' 的操作映射包含无效键 '{}'：键必须是非空字符串",
                            path, key_repr
                        ),
                        file: file_path.clone(),
                        line: None,
                    });
                }
            };

            match key_str {
                "$filter" => {
                    has_ops = true;
                    let expr_str = val.as_str().ok_or_else(|| PrismError::DslParse {
                        message: format!("{} 的值必须是字符串表达式", key_str),
                        file: file_path.clone(),
                        line: None,
                    })?;
                    // 静态字段校验
                    let referenced = Self::validate_static_fields(expr_str, path, file_path)?;
                    filter_expr = Some(CompiledPredicate::new(expr_str, referenced));
                }
                "$remove" => {
                    has_ops = true;
                    let expr_str = val.as_str().ok_or_else(|| PrismError::DslParse {
                        message: format!("{} 的值必须是字符串表达式", key_str),
                        file: file_path.clone(),
                        line: None,
                    })?;
                    let referenced = Self::validate_static_fields(expr_str, path, file_path)?;
                    remove_expr = Some(CompiledPredicate::new(expr_str, referenced));
                }
                "$transform" => {
                    has_ops = true;
                    let expr_str = val.as_str().ok_or_else(|| PrismError::DslParse {
                        message: format!("{} 的值必须是字符串表达式", key_str),
                        file: file_path.clone(),
                        line: None,
                    })?;
                    let referenced = Self::validate_static_fields(expr_str, path, file_path)?;
                    transform_expr = Some(CompiledPredicate::new(expr_str, referenced));
                }
                "$prepend" => {
                    has_ops = true;
                    let raw_val = yaml_value_to_json(val).map_err(|e| PrismError::DslParse {
                        message: e,
                        file: file_path.clone(),
                        line: None,
                    })?;
                    prepend_val = Some(process_conditional_array_items(&raw_val).map_err(
                        |message| PrismError::DslParse {
                            message,
                            file: file_path.clone(),
                            line: None,
                        },
                    )?);
                }
                "$append" => {
                    has_ops = true;
                    let raw_val = yaml_value_to_json(val).map_err(|e| PrismError::DslParse {
                        message: e,
                        file: file_path.clone(),
                        line: None,
                    })?;
                    append_val = Some(process_conditional_array_items(&raw_val).map_err(
                        |message| PrismError::DslParse {
                            message,
                            file: file_path.clone(),
                            line: None,
                        },
                    )?);
                }
                "$default" => {
                    has_ops = true;
                    default_val =
                        Some(yaml_value_to_json(val).map_err(|e| PrismError::DslParse {
                            message: e,
                            file: file_path.clone(),
                            line: None,
                        })?);
                }
                _ => {
                    // Reject unknown `$`-prefixed keys
                    if key_str.starts_with('$') {
                        Self::validate_operation_name(key_str, file_path)?;
                    }
                    // Normal key -> DeepMerge
                    // 多个普通键时合并到 merge_val，而非覆盖
                    let val = yaml_value_to_json(val).map_err(|e| PrismError::DslParse {
                        message: e,
                        file: file_path.clone(),
                        line: None,
                    })?;
                    match &mut merge_val {
                        None => {
                            merge_val = Some(val);
                        }
                        Some(serde_json::Value::Object(target)) => {
                            if let serde_json::Value::Object(source) = val {
                                target.extend(source);
                            } else {
                                return Err(PrismError::DslParse {
                                    message: format!(
                                        "路径 '{}' 已有普通键的值，额外的普通键 '{}' 的值必须是对象类型，用于深度合并",
                                        path, key_str
                                    ),
                                    file: file_path.clone(),
                                    line: None,
                                });
                            }
                        }
                        Some(_) => {
                            return Err(PrismError::DslParse {
                                message: format!(
                                    "路径 '{}' 的首个普通键值不是对象类型，无法与额外的普通键 '{}' 合并",
                                    path, key_str
                                ),
                                file: file_path.clone(),
                                line: None,
                            });
                        }
                    }
                }
            }
        }

        // 如果没有任何操作且没有合并值，跳过
        if !has_ops && merge_val.is_none() {
            return Ok(None);
        }

        let source = PatchSource::yaml_file(
            file_path
                .as_ref()
                .and_then(|p| p.to_str())
                .unwrap_or("unknown")
                .to_string(),
            None,
        );

        // Determine primary operation type + collect all sub-operations (composite execution)
        //
        // Fixed execution order: $filter -> $remove -> $transform -> $prepend -> $append -> $default
        // Executor retrieves all operations via patch.all_ops() in correct sorted order.
        // SubOp refactoring: each sub-operation now carries its own value alongside the op.
        let mut sub_ops: Vec<SubOp> = vec![];

        let (op, value) =
            if filter_expr.is_some() || remove_expr.is_some() || transform_expr.is_some() {
                // Collect all array operations into sub_ops
                if let Some(expr) = &filter_expr {
                    sub_ops.push(SubOp {
                        op: PatchOp::Filter { expr: expr.clone() },
                        value: serde_json::Value::Null,
                    });
                }
                if let Some(expr) = &remove_expr {
                    sub_ops.push(SubOp {
                        op: PatchOp::Remove { expr: expr.clone() },
                        value: serde_json::Value::Null,
                    });
                }
                if let Some(expr) = &transform_expr {
                    sub_ops.push(SubOp {
                        op: PatchOp::Transform { expr: expr.clone() },
                        value: serde_json::Value::Null,
                    });
                }
                // Also collect prepend/append when filter/transform/remove are present
                if let Some(pv) = &prepend_val {
                    sub_ops.push(SubOp {
                        op: PatchOp::Prepend,
                        value: pv.clone(),
                    });
                }
                if let Some(av) = &append_val {
                    sub_ops.push(SubOp {
                        op: PatchOp::Append,
                        value: av.clone(),
                    });
                }
                if let Some(dv) = &default_val {
                    sub_ops.push(SubOp {
                        op: PatchOp::SetDefault,
                        value: dv.clone(),
                    });
                }
                // Primary operation is the first one
                if let Some(expr) = filter_expr.take() {
                    (PatchOp::Filter { expr }, serde_json::Value::Null)
                } else if let Some(expr) = remove_expr.take() {
                    (PatchOp::Remove { expr }, serde_json::Value::Null)
                } else if let Some(expr) = transform_expr.take() {
                    (PatchOp::Transform { expr }, serde_json::Value::Null)
                } else {
                    // 替换 unreachable!() 为安全的降级处理
                    // 理论上不应到达此处（filter/remove/transform 均已处理），
                    // 但如果因未来代码变更导致到达，记录警告并跳过
                    tracing::warn!("compile_path_group: 未预期的操作组合，跳过该路径: {}", path);
                    return Ok(None);
                }
            } else if prepend_val.is_some() || append_val.is_some() {
                // Array insert operations
                if let Some(pv) = &prepend_val {
                    sub_ops.push(SubOp {
                        op: PatchOp::Prepend,
                        value: pv.clone(),
                    });
                }
                if let Some(av) = &append_val {
                    sub_ops.push(SubOp {
                        op: PatchOp::Append,
                        value: av.clone(),
                    });
                }
                if let Some(dv) = &default_val {
                    sub_ops.push(SubOp {
                        op: PatchOp::SetDefault,
                        value: dv.clone(),
                    });
                }
                if let Some(pv) = prepend_val {
                    (PatchOp::Prepend, pv)
                } else {
                    (PatchOp::Append, append_val.unwrap())
                }
            } else if let Some(default) = default_val {
                sub_ops.push(SubOp {
                    op: PatchOp::SetDefault,
                    value: default.clone(),
                });
                (PatchOp::SetDefault, default)
            } else if let Some(merge) = merge_val.take() {
                (PatchOp::DeepMerge, merge)
            } else {
                tracing::warn!("compile_path_group: 未预期的操作组合，跳过该路径: {}", path);
                return Ok(None);
            };

        // 普通键（DeepMerge）与 $default / $filter 等写在同一路径下时，也要执行，
        // 不能因为走了其它分支就被丢掉。
        if let Some(merge) = merge_val.take() {
            sub_ops.push(SubOp {
                op: PatchOp::DeepMerge,
                value: merge,
            });
        }

        let mut patch = Patch::new(source, scope.clone(), path, op, value);

        // 注册子操作（如果有多个操作）
        if !sub_ops.is_empty() {
            patch = patch.with_sub_ops(sub_ops)?;
        }

        for dep in after_deps {
            patch = patch.with_after(dep.clone());
        }

        Ok(Some(patch))
    }

    /// 静态字段白名单校验（AST 级别 — 基于标识符节点提取，非字符串匹配）
    ///
    /// ## 设计决策（§2.6）
    ///
    /// 使用精确的词法分析提取 `p.xxx` 成员访问中的字段标识符，
    /// 而非简单的 `expr.contains("p.delay")` 字符串匹配。
    ///
    /// 这避免了误杀合法写法，例如：
    /// - `p.name.includes('delayed')` — 字符串 'delayed' 不应触发 delay 检测 ✅
    /// - `p.type === 'latency_test'` — 字符串不应触发 type 以外的检测 ✅
    /// - `p.delay < 200` — 真正引用了运行时字段 ❌ 应报错
    fn validate_static_fields(
        expr: &str,
        _path: &str,
        _file_path: &Option<PathBuf>,
    ) -> Result<Vec<String>> {
        // 提取表达式中所有 p.xxx 形式的字段引用（AST 级别的标识符提取）
        let referenced_fields = extract_member_access_fields(expr);

        for field in &referenced_fields {
            if clash_prism_core::ir::is_runtime_field(field) {
                return Err(PrismError::RuntimeFieldInStaticFilter {
                    field: field.clone(),
                    hint: format!(
                        "`{}` is a runtime field (only available after speed testing). \
                         Use Smart Selector for latency-based selection.",
                        field
                    ),
                });
            }
        }
        Ok(referenced_fields)
    }

    /// Validate that a `$`-prefixed key is a known DSL operation.
    fn validate_operation_name(key: &str, file_path: &Option<PathBuf>) -> Result<()> {
        if !VALID_OPS.contains(&key) {
            let suggestion = VALID_OPS
                .iter()
                .filter(|op| levenshtein_distance(key, op) <= 3)
                .min_by_key(|op| levenshtein_distance(key, op))
                .map(|s| s.to_string());

            return Err(PrismError::DslParse {
                message: if let Some(sugg) = suggestion {
                    format!("Unknown DSL operation `{}`. Did you mean `{}`?", key, sugg)
                } else {
                    format!(
                        "Unknown DSL operation `{}`. Valid operations are: {}",
                        key,
                        VALID_OPS.join(", ")
                    )
                },
                file: file_path.clone(),
                line: None,
            });
        }
        Ok(())
    }
}

// ══════════════════════════════════════════════════════════
// AST 级别字段引用提取（§2.6 静态字段白名单校验）
// ══════════════════════════════════════════════════════════

/// From expression, extract all `p.xxx` member access field names.
///
/// `p['ws-opts'].path`. Template string `${p.delay}` expressions are now
/// preserved by `strip_strings_and_comments` and thus also checked.
fn extract_member_access_fields(expr: &str) -> Vec<String> {
    use regex::Regex;
    use std::sync::OnceLock;

    // ── Phase 1: Extract bracket-access fields BEFORE stripping strings ──
    // p['field'] and p["field"] contain quotes that look like string literals,
    // so we must capture them on the raw expression first.
    static BRACKET_RE: OnceLock<Regex> = OnceLock::new();
    let bracket_re = BRACKET_RE
        .get_or_init(|| Regex::new(r#"\bp\[\s*'([^']+)'\s*\]|\bp\[\s*"([^"]+)"\s*\]"#).unwrap());

    let mut fields = Vec::new();
    for cap in bracket_re.captures_iter(expr) {
        let field = cap.get(1).or_else(|| cap.get(2));
        if let Some(m) = field {
            let f = m.as_str().to_string();
            if !fields.contains(&f) {
                fields.push(f);
            }
        }
    }

    // ── Phase 2: Extract dot-access fields from stripped expression ──
    static DOT_RE: OnceLock<Regex> = OnceLock::new();
    let dot_re = DOT_RE.get_or_init(|| Regex::new(r#"\bp\.([a-zA-Z_$][a-zA-Z0-9_$]*)"#).unwrap());

    // Strip string literals and comments before matching (AST-level accuracy)
    let cleaned = strip_strings_and_comments(expr);

    for cap in dot_re.captures_iter(&cleaned) {
        if let Some(m) = cap.get(1) {
            let f = m.as_str().to_string();
            if !fields.contains(&f) {
                fields.push(f);
            }
        }
    }

    fields
}

/// 移除表达式中的字符串字面量和注释，返回"纯代码"版本
///
///
/// 这是实现 AST 级别校验的关键：先剥离字符串和注释，
/// 再做字段匹配，就不会误杀字符串内容中包含运行时字段名的合法写法。
///
/// ## Note on duplication
///
/// A similar function exists in `clash-prism-script/src/runtime.rs` (`strip_code_strings_and_comments`).
/// The two implementations have intentional differences:
/// - **This version** (parser.rs): Uses `match` chains, no regex literal handling
///   (DSL expressions don't contain regex literals).
/// - **Script version** (runtime.rs): Handles **regex literals** (`/pattern/flags`) because
///   script validation needs to detect dangerous content inside regex patterns too.
fn strip_strings_and_comments(expr: &str) -> String {
    let mut result = String::with_capacity(expr.len());
    let chars: Vec<char> = expr.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];

        match ch {
            // 单行注释 //
            '/' if i + 1 < chars.len() && chars[i + 1] == '/' => {
                i = skip_line_comment(&chars, i);
            }
            // 多行注释 /* */
            '/' if i + 1 < chars.len() && chars[i + 1] == '*' => {
                i = skip_block_comment(&chars, i);
            }
            // 单引号字符串 '
            '\'' => {
                i = skip_string_literal(&chars, i, '\'', &mut result);
            }
            // 双引号字符串 "
            '"' => {
                i = skip_string_literal(&chars, i, '"', &mut result);
            }
            // 反引号模板字符串 `
            '`' => {
                i = skip_template_literal(&chars, i, &mut result);
            }
            _ => {
                result.push(ch);
                i += 1;
            }
        }
    }

    result
}

/// 跳过单行注释 `// ...`，返回跳过后的位置（指向 `\n` 或末尾）
fn skip_line_comment(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && chars[i] != '\n' {
        i += 1;
    }
    i
}

/// 跳过多行注释 `/* ... */`，返回跳过后的位置（`*/` 之后）
fn skip_block_comment(chars: &[char], mut i: usize) -> usize {
    i += 2; // 跳过 /*
    while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
        i += 1;
    }
    i += 2; // 跳过 */
    i
}

/// 跳过字符串字面量（单引号或双引号），将内容替换为空格
/// 返回跳过后的位置（闭合引号之后）
fn skip_string_literal(chars: &[char], mut i: usize, quote: char, result: &mut String) -> usize {
    result.push(' '); // 起始引号用空格占位
    i += 1;
    while i < chars.len() && chars[i] != quote {
        if chars[i] == '\\' && i + 1 < chars.len() {
            result.push(' '); // 转义字符占位
            i += 2;
        } else {
            result.push(' ');
            i += 1;
        }
    }
    if i < chars.len() {
        result.push(' '); // 闭合引号用空格占位
        i += 1;
    }
    i
}

/// 跳过模板字面量 `` `...` ``，保留 `${...}` 内的表达式代码
/// 返回跳过后的位置（闭合反引号之后）
fn skip_template_literal(chars: &[char], mut i: usize, result: &mut String) -> usize {
    result.push(' '); // 起始反引号用空格占位
    i += 1;
    while i < chars.len() && chars[i] != '`' {
        if chars[i] == '\\' && i + 1 < chars.len() {
            // 转义字符处理 — 跳过反斜杠和下一个字符
            result.push(' ');
            result.push(' ');
            i += 2;
        } else if chars[i] == '$' && i + 1 < chars.len() && chars[i + 1] == '{' {
            // 模板表达式 ${...}：保留内部代码用于字段提取
            result.push('$');
            result.push('{');
            i += 2;
            i = skip_template_expr(chars, i, result);
        } else {
            result.push(' ');
            i += 1;
        }
    }
    if i < chars.len() {
        result.push(' '); // 闭合反引号用空格占位
        i += 1;
    }
    i
}

/// 跳过模板表达式 `${...}` 内部内容，保留代码到 result
/// 返回 `}` 之后的位置
fn skip_template_expr(chars: &[char], mut i: usize, result: &mut String) -> usize {
    let mut depth = 1usize;
    let mut in_expr_string = false;
    let mut expr_string_char = ' ';

    while i < chars.len() && depth > 0 {
        let c = chars[i];
        if in_expr_string {
            if c == '\\' && i + 1 < chars.len() {
                result.push(c);
                i += 1;
                result.push(chars[i]);
                i += 1;
                continue;
            }
            if c == expr_string_char {
                in_expr_string = false;
            }
            result.push(c);
            i += 1;
        } else if c == '"' || c == '\'' {
            in_expr_string = true;
            expr_string_char = c;
            result.push(c);
            i += 1;
        } else if c == '\\' && i + 1 < chars.len() {
            result.push(c);
            i += 1;
            result.push(chars[i]);
            i += 1;
        } else if c == '{' {
            depth += 1;
            result.push(c);
            i += 1;
        } else if c == '}' {
            depth -= 1;
            if depth > 0 {
                result.push(c);
            } else {
                result.push('}'); // 闭合 }
            }
            i += 1;
        } else {
            result.push(c);
            i += 1;
        }
    }
    i
}

// ──────────────────────────────────────────────────────
// YAML ↔ JSON 转换工具
// ──────────────────────────────────────────────────────

/// 将 serde_yaml_ng::Value 转换为 serde_json::Value
///
/// 如果遇到 NaN 或 Infinity 浮点值，返回错误而非静默替换为 0。
fn yaml_value_to_json(
    yaml_val: &serde_yaml_ng::Value,
) -> std::result::Result<serde_json::Value, String> {
    yaml_value_to_json_inner(yaml_val, 0)
}

/// 递归深度限制（防止恶意构造的深层嵌套 YAML 或 Tagged 值导致栈溢出）
const MAX_YAML_TO_JSON_DEPTH: usize = 10;

/// `yaml_value_to_json` 的内部递归实现，带深度跟踪。
fn yaml_value_to_json_inner(
    yaml_val: &serde_yaml_ng::Value,
    depth: usize,
) -> std::result::Result<serde_json::Value, String> {
    if depth > MAX_YAML_TO_JSON_DEPTH {
        tracing::warn!(
            target = "clash_prism_dsl",
            depth = depth,
            max_depth = MAX_YAML_TO_JSON_DEPTH,
            "yaml_value_to_json: 递归深度超过限制 ({} > {})，返回 Null。\
             输入可能包含恶意构造的深层嵌套 YAML 结构。",
            depth,
            MAX_YAML_TO_JSON_DEPTH
        );
        return Ok(serde_json::Value::Null);
    }

    match yaml_val {
        serde_yaml_ng::Value::Null => Ok(serde_json::Value::Null),
        serde_yaml_ng::Value::Bool(b) => Ok(serde_json::Value::Bool(*b)),
        serde_yaml_ng::Value::Number(n) => {
            // 尝试转为 i64 或 f64
            if let Some(i) = n.as_i64() {
                Ok(serde_json::Value::Number(serde_json::Number::from(i)))
            } else if let Some(f) = n.as_f64() {
                if f.is_nan() || f.is_infinite() {
                    return Err(format!("YAML 中包含非法浮点值: {}", f));
                }
                // f64 拥有 53 位尾数，当 |f| > 2^53 时整数部分无法精确表示。
                if f.abs() > 9_007_199_254_740_992.0 && f.fract() == 0.0 {
                    tracing::warn!(
                        target = "clash_prism_dsl",
                        value = f,
                        "yaml_value_to_json: 浮点值超出 i64 精确表示范围 (|f| > 2^53)，\
                         转换为 JSON 时可能丢失精度"
                    );
                }
                // from_f64 对无法精确表示的值返回 None，
                // 此时使用 f64 的整数近似值（截断）而非静默替换为 0
                Ok(serde_json::Value::Number(
                    serde_json::Number::from_f64(f)
                        .unwrap_or_else(|| serde_json::Number::from(f as i64)),
                ))
            } else if let Some(u) = n.as_u64() {
                Ok(serde_json::Value::Number(serde_json::Number::from(u)))
            } else {
                Ok(serde_json::Value::Null)
            }
        }
        serde_yaml_ng::Value::String(s) => Ok(serde_json::Value::String(s.clone())),
        serde_yaml_ng::Value::Sequence(arr) => {
            let json_arr: std::result::Result<Vec<_>, String> = arr
                .iter()
                .map(|v| yaml_value_to_json_inner(v, depth + 1))
                .collect();
            Ok(serde_json::Value::Array(json_arr?))
        }
        serde_yaml_ng::Value::Mapping(map) => {
            let mut json_map = serde_json::Map::new();
            for (k, v) in map {
                if let Some(key_str) = k.as_str() {
                    json_map.insert(key_str.to_string(), yaml_value_to_json_inner(v, depth + 1)?);
                }
            }
            Ok(serde_json::Value::Object(json_map))
        }
        // serde_yaml_ng 0.9+ 引入了 Tagged 变体，尝试转换内部值
        // 注意：Tagged 值的转换可能导致递归（例如自引用的 Tagged 结构），
        // 因此使用深度限制防止无限循环
        other => match serde_yaml_ng::to_value(other) {
            Ok(v) => yaml_value_to_json_inner(&v, depth + 1),
            Err(e) => {
                tracing::warn!(
                    "YAML Tagged value conversion failed: {}, returning Null. \
                         This may indicate an unsupported YAML feature in the input.",
                    e
                );
                Ok(serde_json::Value::Null)
            }
        },
    }
}

/// Process conditional rule objects in $prepend/$append arrays.
///
/// Supports the `__when__` + `__rule__` pattern for per-element conditions:
/// - `{ __when__: { enabled: false }, __rule__: "DOMAIN-SUFFIX,example.com,PROXY" }` -> skipped
/// - `{ __when__: { enabled: true }, __rule__: "DOMAIN-SUFFIX,example.com,PROXY" }` -> included as string
/// - `{ __when__: { platform: macos }, __rule__: "DOMAIN-SUFFIX,example.com,PROXY" }` -> kept as-is for runtime eval
/// - Plain strings -> kept as-is
fn process_conditional_array_items(
    arr: &serde_json::Value,
) -> std::result::Result<serde_json::Value, String> {
    let items = match arr.as_array() {
        Some(a) => a,
        None => return Ok(arr.clone()),
    };

    let mut result = Vec::with_capacity(items.len());

    for item in items {
        if let Some(obj) = item.as_object() {
            // Check if this is a conditional rule object (has __when__ key)
            if obj.contains_key("__when__")
                && let Some(when_obj) = obj.get("__when__").and_then(|v| v.as_object())
            {
                // Check for `enabled` condition — can be resolved at parse time
                if let Some(enabled_val) = when_obj.get("enabled") {
                    if let Some(false) = enabled_val.as_bool() {
                        // enabled: false -> skip this rule entirely
                        continue;
                    }
                    // enabled: true -> extract __rule__ if present
                    if let Some(rule_str) = obj.get("__rule__").and_then(|v| v.as_str()) {
                        result.push(serde_json::Value::String(rule_str.to_string()));
                        continue;
                    }
                }

                // Has __when__ but no `enabled` key (e.g., platform, core, time conditions)
                // -> keep as conditional object for runtime evaluation
                // Extract __rule__ if present, otherwise keep the whole object
                if let Some(rule_str) = obj.get("__rule__").and_then(|v| v.as_str()) {
                    // Wrap in a conditional object that the executor can evaluate later
                    let mut cond_obj = serde_json::Map::new();
                    cond_obj.insert(
                        "__when__".to_string(),
                        obj.get("__when__").cloned().unwrap_or_default(),
                    );
                    // 预编译条件，执行器据此在运行时决定是否保留这条规则
                    let when_map = match serde_yaml_ng::to_value(when_obj) {
                        Ok(serde_yaml_ng::Value::Mapping(m)) => m,
                        _ => return Err(format!("规则 '{}' 的 __when__ 无法解析", rule_str)),
                    };
                    let scope = ConditionPrecompiler::compile_when(&when_map)
                        .map_err(|e| format!("规则 '{}' 的 __when__ 无效: {}", rule_str, e))?;
                    let scope_json = serde_json::to_value(&scope).map_err(|e| e.to_string())?;
                    cond_obj.insert("__scope__".to_string(), scope_json);
                    cond_obj.insert(
                        "__rule__".to_string(),
                        serde_json::Value::String(rule_str.to_string()),
                    );
                    result.push(serde_json::Value::Object(cond_obj));
                    continue;
                }
            }
        }
        // Plain string or unrecognized format -> keep as-is
        result.push(item.clone());
    }

    Ok(serde_json::Value::Array(result))
}

const LEVENSHTEIN_MAX_LEN: usize = 256;

fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let (a_len, b_len) = (a_chars.len(), b_chars.len());

    // 超过长度限制时直接返回最大距离（保守估计）
    if a_len > LEVENSHTEIN_MAX_LEN || b_len > LEVENSHTEIN_MAX_LEN {
        return a_len.max(b_len);
    }

    let mut prev_row: Vec<usize> = (0..=b_len).collect();
    for i in 1..=a_len {
        let mut curr_row = vec![i];
        for j in 1..=b_len {
            let cost = if a_chars[i - 1] == b_chars[j - 1] {
                0
            } else {
                1
            };
            let min_val = *prev_row
                .get(j - 1)
                .unwrap_or(&0)
                .min(curr_row.get(j - 1).unwrap_or(&0))
                .min(&(*prev_row.get(j).unwrap_or(&0) + cost));
            curr_row.push(min_val);
        }
        prev_row = curr_row;
    }
    prev_row[b_len]
}

#[cfg(test)]
mod tests;
