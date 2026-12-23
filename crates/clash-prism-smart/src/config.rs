//! Smart Selector 配置（smart.toml 解析）
//!
//! ## 配置结构
//!
//! ```toml
//! [score]
//! type = "ema"
//!
//! [score.weights]
//! latency_p90 = 0.4
//! success_rate = 0.4
//! stability = 0.2
//!
//! [score.decay]
//! half_life_hours = 1.0
//!
//! [scheduler]
//! base_interval_secs = 300
//! adaptive = true
//!
//! [proxy-groups.auto]
//! filter = "name.includes('香港')"
//! url = "http://www.gstatic.com/generate_204"
//! interval = 300
//! tolerance = 50
//! ```

use serde::{Deserialize, Serialize};

use crate::scorer::{DecayConfig, ScoreWeights};

/// smart.toml 完整配置
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SmartConfig {
    /// 评分配置
    #[serde(default)]
    pub score: ScoreConfig,

    /// 调度器配置
    #[serde(default)]
    pub scheduler: SchedulerConfig,

    /// 自动代理组配置
    /// TOML 中写作 `[proxy-groups.<name>]`（与 mihomo 配置一致）；`proxy_groups` 也接受。
    #[serde(default, alias = "proxy-groups")]
    pub proxy_groups: std::collections::BTreeMap<String, ProxyGroupSmartConfig>,
}

/// 评分配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoreConfig {
    /// 评分算法类型（v1 仅支持 ema）
    #[serde(default = "default_score_type")]
    pub r#type: String,

    /// 权重配置
    #[serde(default)]
    pub weights: ScoreWeights,

    /// 时间衰减配置
    #[serde(default)]
    pub decay: DecayConfig,
}

fn default_score_type() -> String {
    "ema".into()
}

impl Default for ScoreConfig {
    fn default() -> Self {
        Self {
            r#type: default_score_type(),
            weights: ScoreWeights::default(),
            decay: DecayConfig::default(),
        }
    }
}

/// 调度器配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchedulerConfig {
    /// 基础测速间隔（秒）
    #[serde(default = "default_base_interval")]
    pub base_interval_secs: u64,

    /// 是否启用自适应调度
    #[serde(default = "default_adaptive")]
    pub adaptive: bool,

    /// 自适应参数
    /// 当 adaptive=true 时此字段必须存在，serde 反序列化时自动填充默认值
    #[serde(default = "default_adaptive_params")]
    pub adaptive_params: Option<AdaptiveParams>,

    /// 最大测速间隔（秒），防止自适应调度在网络好时间隔过长
    /// 默认 3600 秒（1 小时）
    #[serde(default = "default_max_interval")]
    pub max_interval_secs: Option<u64>,

    /// 最小测速间隔（秒），防止自适应调度在网络差时间隔过短
    /// 默认 10 秒
    #[serde(default = "default_min_interval")]
    pub min_interval_secs: Option<u64>,
}

fn default_max_interval() -> Option<u64> {
    Some(3600)
}

fn default_min_interval() -> Option<u64> {
    Some(10)
}

fn default_base_interval() -> u64 {
    300 // 5 分钟
}

fn default_adaptive() -> bool {
    true
}

/// serde 默认值：adaptive=true 时 adaptive_params 默认为 Some(AdaptiveParams::default())
/// 这与 SchedulerConfig 的 Default impl 行为一致，避免反序列化时出现 None 导致 panic
fn default_adaptive_params() -> Option<AdaptiveParams> {
    Some(AdaptiveParams::default())
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            base_interval_secs: default_base_interval(),
            adaptive: default_adaptive(),
            adaptive_params: Some(AdaptiveParams::default()),
            max_interval_secs: default_max_interval(),
            min_interval_secs: default_min_interval(),
        }
    }
}

/// 自适应调度参数
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdaptiveParams {
    /// 网络质量好时的阈值
    #[serde(default = "default_good_threshold")]
    pub good_quality_threshold: f64,

    /// 网络质量差时的阈值
    #[serde(default = "default_bad_threshold")]
    pub bad_quality_threshold: f64,
}

fn default_good_threshold() -> f64 {
    0.9
}
fn default_bad_threshold() -> f64 {
    0.3
}

impl Default for AdaptiveParams {
    fn default() -> Self {
        Self {
            good_quality_threshold: default_good_threshold(),
            bad_quality_threshold: default_bad_threshold(),
        }
    }
}

/// 单个智能代理组配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyGroupSmartConfig {
    /// 基于**静态字段**的预筛选表达式
    pub filter: Option<String>,

    /// 测速 URL。
    ///
    /// Smart Selector 本身不发起网络请求：测速由宿主（GUI 或内核）执行，
    /// 宿主读取此字段决定测哪个 URL，再把结果喂给 [`NodeHistory`](crate::history::NodeHistory)。
    #[serde(default = "default_test_url")]
    pub url: String,

    /// 测速间隔（秒），供宿主调度测速使用；
    /// 需要自适应间隔时用 [`AdaptiveScheduler`](crate::scheduler::AdaptiveScheduler)。
    #[serde(default = "default_interval")]
    pub interval: u64,

    /// 容差（毫秒）：新节点的 P90 延迟至少比当前节点低这么多才切换。
    /// 传给 [`SmartScorer::select_with_tolerance`](crate::scorer::SmartScorer::select_with_tolerance)。
    #[serde(default = "default_tolerance")]
    pub tolerance: u64,
}

fn default_test_url() -> String {
    "http://www.gstatic.com/generate_204".into()
}
fn default_interval() -> u64 {
    300
}
fn default_tolerance() -> u64 {
    50
}

impl Default for ProxyGroupSmartConfig {
    fn default() -> Self {
        Self {
            filter: None,
            url: default_test_url(),
            interval: default_interval(),
            tolerance: default_tolerance(),
        }
    }
}

/// smart.toml 的 filter 允许直接写字段名（`name.includes('香港')`），
/// 也允许 DSL 风格的 `p.name`。这里把裸字段名补上 `p.` 前缀，交给统一的求值器。
fn normalize_filter(expr: &str) -> String {
    const KEYWORDS: &[&str] = &["true", "false", "null", "undefined"];
    let chars: Vec<char> = expr.chars().collect();
    let mut out = String::with_capacity(expr.len() + 8);
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if c == '\'' || c == '"' || c == '`' {
            quote = Some(c);
            out.push(c);
            i += 1;
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let after_dot = out.ends_with('.');
            let is_p_access = word == "p" && matches!(chars.get(i), Some('.' | '['));
            if !after_dot && !is_p_access && !KEYWORDS.contains(&word.as_str()) {
                out.push_str("p.");
            }
            out.push_str(&word);
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

impl ProxyGroupSmartConfig {
    /// 节点（mihomo `proxies` 里的一项，JSON 形式）是否通过本组的 `filter`。
    ///
    /// 未设置 `filter` 时所有节点都通过。表达式语法与 DSL `$filter` 相同。
    ///
    /// # Errors
    ///
    /// 表达式无法解析或求值时返回错误信息。
    pub fn matches(&self, proxy: &serde_json::Value) -> Result<bool, String> {
        match &self.filter {
            None => Ok(true),
            Some(expr) => {
                clash_prism_core::executor::evaluate_predicate(&normalize_filter(expr), proxy)
                    .map_err(|e| e.to_string())
            }
        }
    }

    /// 从 `proxies` 中挑出本组的候选节点（按原顺序）。
    ///
    /// # Errors
    ///
    /// 表达式无法解析或求值时返回错误信息。
    pub fn candidates<'a>(
        &self,
        proxies: &'a [serde_json::Value],
    ) -> Result<Vec<&'a serde_json::Value>, String> {
        let mut out = Vec::new();
        for p in proxies {
            if self.matches(p)? {
                out.push(p);
            }
        }
        Ok(out)
    }
}

impl SmartConfig {
    /// 从 TOML 字符串解析配置
    pub fn from_toml(toml_str: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(toml_str)
    }

    /// 验证配置的合法性
    ///
    /// 检查关键字段是否满足基本约束，收集所有错误一次性返回。
    ///
    /// 返回 `Result<(), Vec<String>>`，与 `PluginManifest::validate()` 风格一致，
    /// 支持一次性报告所有问题，避免反复修改-验证循环。
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = vec![];

        // score.type 校验：v1 仅支持 "ema" 算法
        if !matches!(self.score.r#type.as_str(), "ema") {
            errors.push(format!(
                "score.type '{}' is not supported. Only 'ema' is available in v1",
                self.score.r#type
            ));
        }

        if self.scheduler.base_interval_secs == 0 {
            errors.push("base_interval_secs must be > 0".into());
        }
        if let Some(adaptive) = &self.scheduler.adaptive_params {
            if adaptive.good_quality_threshold <= 0.0 || adaptive.good_quality_threshold > 1.0 {
                errors.push("adaptive_params.good_quality_threshold must be in (0, 1]".into());
            }
            if adaptive.bad_quality_threshold < 0.0 || adaptive.bad_quality_threshold >= 1.0 {
                errors.push("adaptive_params.bad_quality_threshold must be in [0, 1)".into());
            }
            // good > bad 检查
            if adaptive.good_quality_threshold <= adaptive.bad_quality_threshold {
                errors.push(format!(
                    "adaptive_params.good_quality_threshold ({}) must be > bad_quality_threshold ({})",
                    adaptive.good_quality_threshold, adaptive.bad_quality_threshold
                ));
            }
        }
        if self.score.decay.half_life_hours <= 0.0 {
            errors.push("score.decay.half_life_hours must be > 0".into());
        }
        // 权重非负检查
        if self.score.weights.latency_p90 < 0.0 {
            errors.push("score.weights.latency_p90 must be >= 0".into());
        }
        if self.score.weights.success_rate < 0.0 {
            errors.push("score.weights.success_rate must be >= 0".into());
        }
        if self.score.weights.stability < 0.0 {
            errors.push("score.weights.stability must be >= 0".into());
        }
        let weight_sum = self.score.weights.latency_p90
            + self.score.weights.success_rate
            + self.score.weights.stability;
        if (weight_sum - 1.0).abs() > 0.01 {
            errors.push(format!(
                "score.weights sum ({:.4}) must be approximately 1.0 (tolerance 0.01)",
                weight_sum
            ));
        }

        for (group_name, group_config) in &self.proxy_groups {
            if let Some(filter) = &group_config.filter {
                if filter.trim().is_empty() {
                    errors.push(format!("proxy-groups.{}.filter 不能为空字符串", group_name));
                }
                // 用真实求值器检查语法：对一个字段齐全的示例节点求值，
                // 只把语法错误 / 不支持的写法 / 正则错误报为错误。
                let sample = serde_json::json!({
                    "name": "", "type": "", "server": "", "port": 0,
                    "udp": false, "tls": false, "network": "", "cipher": ""
                });
                if let Err(e) = clash_prism_core::executor::evaluate_predicate(
                    &normalize_filter(filter),
                    &sample,
                ) && matches!(
                    e,
                    clash_prism_core::executor::ExprError::ParseError(_)
                        | clash_prism_core::executor::ExprError::Unsupported(_)
                        | clash_prism_core::executor::ExprError::RegexError(_)
                ) {
                    errors.push(format!("proxy-groups.{}.filter 无效: {}", group_name, e));
                }
                // 括号匹配检查
                let mut depth = 0i32;
                for ch in filter.chars() {
                    match ch {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    if depth < 0 {
                        errors.push(format!(
                            "proxy-groups.{}.filter 括号不匹配：存在多余的闭合括号",
                            group_name
                        ));
                        break;
                    }
                }
                if depth > 0 {
                    errors.push(format!(
                        "proxy-groups.{}.filter 括号不匹配：存在未闭合的括号",
                        group_name
                    ));
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// 获取默认配置的 TOML 示例
    pub fn example_toml() -> String {
        let default_config = SmartConfig::default();
        // Build a representative example with proxy-groups section
        let mut example = default_config;
        example.proxy_groups.insert(
            "auto".to_string(),
            ProxyGroupSmartConfig {
                filter: Some("name.includes('香港')".to_string()),
                url: "http://www.gstatic.com/generate_204".to_string(),
                interval: 300,
                tolerance: 50,
            },
        );
        toml::to_string_pretty(&example)
            .unwrap_or_else(|_| "# Error generating example TOML\n".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// 辅助：构建一个合法的完整配置
    fn valid_config() -> SmartConfig {
        SmartConfig::default()
    }

    // -----------------------------------------------------------------------
    // test_validate_valid_default_config
    // -----------------------------------------------------------------------
    #[test]
    fn test_validate_valid_default_config() {
        let config = valid_config();
        assert!(config.validate().is_ok(), "默认配置应通过验证");
    }

    // -----------------------------------------------------------------------
    // test_validate_rejects_invalid_score_type
    // -----------------------------------------------------------------------
    #[test]
    fn test_validate_rejects_invalid_score_type() {
        let mut config = valid_config();
        config.score.r#type = "invalid".into();
        let errs = config.validate().unwrap_err();
        assert!(
            errs.iter()
                .any(|e| e.contains("'invalid' is not supported")),
            "应报告 score.type 不合法，实际错误: {errs:?}"
        );
    }

    // -----------------------------------------------------------------------
    // test_validate_rejects_zero_base_interval
    // -----------------------------------------------------------------------
    #[test]
    fn test_validate_rejects_zero_base_interval() {
        let mut config = valid_config();
        config.scheduler.base_interval_secs = 0;
        let errs = config.validate().unwrap_err();
        assert!(
            errs.iter()
                .any(|e| e.contains("base_interval_secs must be > 0")),
            "应报告 base_interval_secs 为零，实际错误: {errs:?}"
        );
    }

    // -----------------------------------------------------------------------
    // test_validate_rejects_inverted_thresholds
    // good >= bad 应报错（good 必须大于 bad）
    // -----------------------------------------------------------------------
    #[test]
    fn test_validate_rejects_inverted_thresholds() {
        let mut config = valid_config();
        // 默认 good=0.9, bad=0.3 → 合法。反转后 good=0.3, bad=0.9 → good <= bad
        config.scheduler.adaptive_params = Some(AdaptiveParams {
            good_quality_threshold: 0.3,
            bad_quality_threshold: 0.9,
        });
        let errs = config.validate().unwrap_err();
        assert!(
            errs.iter().any(|e| e
                .contains("good_quality_threshold (0.3) must be > bad_quality_threshold (0.9)")),
            "应报告阈值反转，实际错误: {errs:?}"
        );
    }

    // -----------------------------------------------------------------------
    // test_validate_rejects_weight_sum_not_one
    // -----------------------------------------------------------------------
    #[test]
    fn test_validate_rejects_weight_sum_not_one() {
        let mut config = valid_config();
        config.score.weights.latency_p90 = 0.5;
        config.score.weights.success_rate = 0.5;
        config.score.weights.stability = 0.5; // sum = 1.5
        let errs = config.validate().unwrap_err();
        assert!(
            errs.iter().any(|e| e.contains("score.weights sum")),
            "应报告权重和不等于 1.0，实际错误: {errs:?}"
        );
    }

    // -----------------------------------------------------------------------
    // test_validate_rejects_unbalanced_parens_filter
    // -----------------------------------------------------------------------
    #[test]
    fn test_validate_rejects_unbalanced_parens_filter() {
        let mut config = valid_config();
        let mut groups: BTreeMap<String, ProxyGroupSmartConfig> = BTreeMap::new();
        groups.insert(
            "auto".to_string(),
            ProxyGroupSmartConfig {
                filter: Some("name.includes('香港'".to_string()), // 缺少右括号
                url: default_test_url(),
                interval: 300,
                tolerance: 50,
            },
        );
        config.proxy_groups = groups;
        let errs = config.validate().unwrap_err();
        assert!(
            errs.iter().any(|e| e.contains("括号不匹配")),
            "应报告括号不匹配，实际错误: {errs:?}"
        );
    }

    // -----------------------------------------------------------------------
    // test_example_toml_is_valid
    // -----------------------------------------------------------------------
    #[test]
    fn test_example_toml_is_valid() {
        let toml_str = SmartConfig::example_toml();
        let parsed = SmartConfig::from_toml(&toml_str).expect("example_toml() 输出应能被成功解析");
        assert!(
            parsed.validate().is_ok(),
            "解析后的配置应通过验证，错误: {:?}",
            parsed.validate().unwrap_err()
        );
    }
}

#[cfg(test)]
mod group_filter_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn filter_selects_candidates() {
        let g = ProxyGroupSmartConfig {
            filter: Some("p.type === 'ss' && p.name.includes('US')".into()),
            ..Default::default()
        };
        let proxies = vec![
            json!({"name": "US 01", "type": "ss"}),
            json!({"name": "US 02", "type": "vmess"}),
            json!({"name": "HK 01", "type": "ss"}),
        ];
        let c = g.candidates(&proxies).unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["name"], "US 01");
        assert!(
            ProxyGroupSmartConfig::default()
                .matches(&proxies[1])
                .unwrap()
        );
    }

    #[test]
    fn validate_rejects_broken_filter_and_accepts_good_one() {
        let toml_ok = "[proxy-groups.auto]\nfilter = \"p.type == 'ss'\"\n";
        assert!(SmartConfig::from_toml(toml_ok).unwrap().validate().is_ok());
        let toml_bad = "[proxy-groups.auto]\nfilter = \"p.type ==\"\n";
        assert!(
            SmartConfig::from_toml(toml_bad)
                .unwrap()
                .validate()
                .is_err()
        );
    }
}

#[cfg(test)]
mod normalize_tests {
    use super::normalize_filter;

    #[test]
    fn bare_fields_get_prefixed() {
        assert_eq!(
            normalize_filter("name.includes('香港')"),
            "p.name.includes('香港')"
        );
        assert_eq!(normalize_filter("p.type == 'ss'"), "p.type == 'ss'");
        assert_eq!(
            normalize_filter("type == 'ss' && port > 1"),
            "p.type == 'ss' && p.port > 1"
        );
        assert_eq!(normalize_filter("udp == true"), "p.udp == true");
        assert_eq!(normalize_filter("name == 'a b'"), "p.name == 'a b'");
    }
}
