//! 自定义模型提供方：OpenAI 兼容的在线模型（DeepSeek、OpenAI、OpenRouter 等）与本地模型（Ollama、LM Studio、vLLM、llama.cpp 等）。
//!
//! - 配置来源：`[[providers]]`（`config.toml`）。
//! - 自动发现：探测常见本机 OpenAI 兼容端口（Ollama 11434、LM Studio 1234、vLLM 8000、llama.cpp 8080），
//!   以及环境变量 `DEEPSEEK_API_KEY` 对应的 DeepSeek 官方 API。
//! - 余额：DeepSeek 官方 `/user/balance` 或自定义 `balance_url`。

use std::time::{Duration, Instant};

use futures_util::future::join_all;
use reqwest::Client;
use serde_json::Value;

use crate::config::{
    ProviderConfig, ProviderKind, join_url, normalize_server_url, normalize_v1_base, server_root,
    valid_provider_id,
};
use crate::openai::OpenAiModel;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderSource {
    Configured,
    DiscoveredLocal,
    DiscoveredEnv,
}

impl ProviderSource {
    pub fn label(self) -> &'static str {
        match self {
            ProviderSource::Configured => "已配置",
            ProviderSource::DiscoveredLocal => "自动发现（本机）",
            ProviderSource::DiscoveredEnv => "环境变量",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProviderState {
    pub config: ProviderConfig,
    pub source: ProviderSource,
    pub reachable: bool,
    pub models: Vec<OpenAiModel>,
    pub error: Option<String>,
    pub api_key_configured: bool,
    pub latency_ms: Option<u64>,
}

impl ProviderState {
    pub fn name(&self) -> String {
        self.config.effective_name()
    }

    pub fn id(&self) -> &str {
        self.config.id.as_str()
    }

    pub fn api_key(&self) -> String {
        self.config.resolved_api_key()
    }

    pub fn model_ids(&self) -> Vec<String> {
        self.models.iter().map(|m| m.id.clone()).collect()
    }

    pub fn supports_model(&self, model: &str) -> bool {
        self.models.iter().any(|m| m.id == model)
    }

    /// 选择当前应使用的模型：显式选择（若仍可用）→ 配置默认 → 第一个可用模型。
    pub fn effective_model(&self, chosen: Option<&str>) -> Option<String> {
        if let Some(c) = chosen.map(str::trim).filter(|c| !c.is_empty())
            && (self.models.is_empty() || self.supports_model(c))
        {
            return Some(c.to_string());
        }
        let default = self.config.default_model.trim();
        if !default.is_empty() && (self.models.is_empty() || self.supports_model(default)) {
            return Some(default.to_string());
        }
        self.models.first().map(|m| m.id.clone()).or_else(|| {
            if !default.is_empty() { Some(default.to_string()) } else { self.config.models.first().cloned() }
        })
    }

    pub fn status_line(&self) -> String {
        if self.reachable {
            format!("可用 · {} 个模型", self.models.len())
        } else if let Some(err) = &self.error {
            format!("不可用：{err}")
        } else {
            "不可用".to_string()
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProviderDiscovery {
    pub states: Vec<ProviderState>,
    pub notes: Vec<String>,
}

fn local_preset(id: &str, name: &str, base_url: &str) -> ProviderConfig {
    ProviderConfig {
        id: id.to_string(),
        name: name.to_string(),
        kind: ProviderKind::Local,
        base_url: base_url.to_string(),
        enabled: true,
        ..Default::default()
    }
}

/// 可自动探测的本机 OpenAI 兼容服务。
pub fn local_presets() -> Vec<ProviderConfig> {
    vec![
        local_preset("ollama", "Ollama（本机）", "http://127.0.0.1:11434/v1"),
        local_preset("lmstudio", "LM Studio（本机）", "http://127.0.0.1:1234/v1"),
        local_preset("vllm", "vLLM（本机）", "http://127.0.0.1:8000/v1"),
        local_preset("llamacpp", "llama.cpp（本机）", "http://127.0.0.1:8080/v1"),
    ]
}

fn env_deepseek_provider() -> Option<ProviderConfig> {
    let key = std::env::var("DEEPSEEK_API_KEY").ok()?;
    if key.trim().is_empty() {
        return None;
    }
    Some(ProviderConfig {
        id: "deepseek".to_string(),
        name: "DeepSeek API（环境变量）".to_string(),
        kind: ProviderKind::Online,
        base_url: "https://api.deepseek.com/v1".to_string(),
        api_key_env: "DEEPSEEK_API_KEY".to_string(),
        enabled: true,
        ..Default::default()
    })
}

/// 探测配置的提供方 + 自动发现的候选提供方。
///
/// `exclude_base_urls` 用于排除与内置 Strata 相同地址的本机服务（避免把 Strata 误认为 llama.cpp）。
pub async fn discover_all(
    configured: &[ProviderConfig],
    client: &Client,
    exclude_base_urls: &[String],
) -> ProviderDiscovery {
    let mut discovery = ProviderDiscovery::default();
    let mut known_ids: Vec<String> = Vec::new();
    let mut known_urls: Vec<String> = Vec::new();
    for url in exclude_base_urls {
        if let Ok(norm) = normalize_v1_base(url) {
            known_urls.push(norm.to_ascii_lowercase());
        }
    }

    let mut candidates: Vec<(ProviderConfig, ProviderSource)> = Vec::new();
    for cfg in configured {
        if !cfg.enabled {
            discovery.notes.push(format!("提供方 `{}` 已在配置中停用（enabled=false）", cfg.id));
            continue;
        }
        if let Some(err) = cfg.validate() {
            discovery.notes.push(format!("忽略无效的提供方配置：{err}"));
            continue;
        }
        if known_ids.contains(&cfg.id) {
            discovery.notes.push(format!("提供方 id `{}` 重复，仅使用第一条配置", cfg.id));
            continue;
        }
        known_ids.push(cfg.id.clone());
        if let Ok(norm) = normalize_v1_base(&cfg.base_url) {
            known_urls.push(norm.to_ascii_lowercase());
        }
        candidates.push((cfg.clone(), ProviderSource::Configured));
    }

    if let Some(env_ds) = env_deepseek_provider()
        && !known_ids.contains(&env_ds.id)
    {
        let norm = normalize_v1_base(&env_ds.base_url).map(|s| s.to_ascii_lowercase()).unwrap_or_default();
        if !known_urls.contains(&norm) {
            known_ids.push(env_ds.id.clone());
            known_urls.push(norm);
            candidates.push((env_ds, ProviderSource::DiscoveredEnv));
        }
    }

    for preset in local_presets() {
        if known_ids.contains(&preset.id) {
            continue;
        }
        let Ok(norm) = normalize_v1_base(&preset.base_url) else { continue };
        let norm_lower = norm.to_ascii_lowercase();
        if known_urls.contains(&norm_lower) {
            continue;
        }
        known_ids.push(preset.id.clone());
        known_urls.push(norm_lower);
        candidates.push((preset, ProviderSource::DiscoveredLocal));
    }

    let futures = candidates.into_iter().map(|(cfg, source)| {
        let client = client.clone();
        async move { probe_provider(&cfg, source, &client).await }
    });
    let probed = join_all(futures).await;
    for state in probed {
        // 自动发现的本机服务只有在“可达”时才加入列表；环境变量在线提供方即使报错也保留以便排查。
        match state.source {
            ProviderSource::DiscoveredLocal if !state.reachable => continue,
            _ => {}
        }
        discovery.states.push(state);
    }
    discovery
}

/// 探测单个提供方并列出其模型。
pub async fn probe_provider(
    config: &ProviderConfig,
    source: ProviderSource,
    client: &Client,
) -> ProviderState {
    let mut state = ProviderState {
        config: config.clone(),
        source,
        reachable: false,
        models: Vec::new(),
        error: None,
        api_key_configured: !config.resolved_api_key().is_empty(),
        latency_ms: None,
    };
    let configured_models: Vec<OpenAiModel> = config
        .models
        .iter()
        .map(|m| m.trim())
        .filter(|m| !m.is_empty())
        .map(|m| OpenAiModel { id: m.to_string(), context_length: None })
        .collect();

    if let Some(err) = config.validate() {
        state.models = configured_models;
        state.error = Some(err);
        return state;
    }
    let base = match normalize_v1_base(&config.base_url) {
        Ok(b) => b,
        Err(e) => {
            state.error = Some(format!("base_url 无效：{e}"));
            return state;
        }
    };
    let api_key = config.resolved_api_key();
    if config.kind == ProviderKind::Online
        && api_key.is_empty()
        && config.api_key_env.trim().is_empty()
        && config.api_key.trim().is_empty()
    {
        state.models = configured_models;
        state.error = Some(format!(
            "未配置 API key（设置 api_key 或 api_key_env，例如 {}_API_KEY）",
            config.id.to_ascii_uppercase()
        ));
        return state;
    }

    let url = join_url(&base, "models");
    let started = Instant::now();
    let mut req = client.get(&url).timeout(Duration::from_secs(3));
    if !api_key.is_empty() {
        req = req.bearer_auth(&api_key);
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            state.models = configured_models;
            state.latency_ms = Some(started.elapsed().as_millis() as u64);
            state.error = Some(if e.is_timeout() {
                format!("连接超时：{base}")
            } else if e.is_connect() {
                format!("无法连接 {base}")
            } else {
                format!("请求失败：{e}")
            });
            return state;
        }
    };
    state.latency_ms = Some(started.elapsed().as_millis() as u64);
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        state.models = configured_models;
        let detail = crate::openai::extract_api_error(&text);
        state.error = Some(match status.as_u16() {
            401 | 403 => format!("API key 无效或无权限（HTTP {}）：{detail}", status.as_u16()),
            404 => {
                "模型列表接口不存在（HTTP 404）：请检查 base_url 是否为 OpenAI 兼容的 /v1 地址".to_string()
            }
            code => format!("模型列表返回 HTTP {code}：{detail}"),
        });
        return state;
    }
    let value: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            state.models = configured_models;
            state.error = Some(format!("解析模型列表失败：{e}"));
            return state;
        }
    };
    let fetched = parse_model_list(&value);
    state.models = merge_models(&configured_models, fetched);
    state.reachable = true;
    state.error = None;
    state
}

pub fn parse_model_list(value: &Value) -> Vec<OpenAiModel> {
    let mut out = Vec::new();
    let Some(arr) = value.get("data").and_then(Value::as_array) else { return out };
    for item in arr {
        let Some(id) = item.get("id").and_then(Value::as_str) else { continue };
        if id.trim().is_empty() {
            continue;
        }
        let context_length = item
            .get("context_length")
            .or_else(|| item.get("max_model_len"))
            .or_else(|| item.get("max_context_length"))
            .or_else(|| item.get("context_window"))
            .and_then(Value::as_u64);
        out.push(OpenAiModel { id: id.to_string(), context_length });
    }
    out
}

pub fn merge_models(configured: &[OpenAiModel], fetched: Vec<OpenAiModel>) -> Vec<OpenAiModel> {
    let mut out: Vec<OpenAiModel> = Vec::new();
    for m in configured {
        if !out.iter().any(|x| x.id == m.id) {
            out.push(m.clone());
        }
    }
    for m in fetched {
        if let Some(existing) = out.iter_mut().find(|x| x.id == m.id) {
            if existing.context_length.is_none() {
                existing.context_length = m.context_length;
            }
        } else {
            out.push(m);
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderBalance {
    pub currency: String,
    pub total: String,
    pub granted: Option<String>,
    pub topped_up: Option<String>,
    pub is_available: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BalanceStatus {
    Idle,
    Loading,
    Ready(Vec<ProviderBalance>),
    Unsupported(String),
    Error(String),
}

/// 解析 DeepSeek `/user/balance` 以及常见的简化余额 JSON。
pub fn parse_balance_json(value: &Value) -> Result<Vec<ProviderBalance>, String> {
    let root = value.get("data").filter(|d| d.is_object()).unwrap_or(value);
    if let Some(infos) =
        root.get("balance_infos").or_else(|| value.get("balance_infos")).and_then(Value::as_array)
    {
        let is_available =
            root.get("is_available").or_else(|| value.get("is_available")).and_then(Value::as_bool);
        let mut out = Vec::new();
        for info in infos {
            let currency = info.get("currency").and_then(Value::as_str).unwrap_or("CNY").to_string();
            let total = value_to_string(info.get("total_balance").or_else(|| info.get("balance")))
                .unwrap_or_else(|| "0".to_string());
            out.push(ProviderBalance {
                currency,
                total,
                granted: value_to_string(info.get("granted_balance")),
                topped_up: value_to_string(info.get("topped_up_balance")),
                is_available,
            });
        }
        if out.is_empty() {
            return Err("余额响应中的 balance_infos 为空".to_string());
        }
        return Ok(out);
    }
    if let Some(total) = value_to_string(root.get("total_balance").or_else(|| root.get("balance"))) {
        let currency = root.get("currency").and_then(Value::as_str).unwrap_or("CNY").to_string();
        let is_available = root.get("is_available").and_then(Value::as_bool);
        return Ok(vec![ProviderBalance {
            currency,
            total,
            granted: value_to_string(root.get("granted_balance")),
            topped_up: value_to_string(root.get("topped_up_balance")),
            is_available,
        }]);
    }
    Err("无法识别的余额响应格式（支持 DeepSeek /user/balance 或 {\"total_balance\":\"…\",\"currency\":\"CNY\"}）".to_string())
}

fn value_to_string(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// 查询在线提供方余额。本地提供方返回 Unsupported。
pub async fn fetch_balance(config: &ProviderConfig, client: &Client) -> BalanceStatus {
    if config.kind == ProviderKind::Local {
        return BalanceStatus::Unsupported("本地模型不产生在线余额".to_string());
    }
    let Some(url) = balance_url_for(config) else {
        return BalanceStatus::Unsupported(
            "该提供方未配置 balance_url（DeepSeek 官方地址会自动查询 /user/balance）".to_string(),
        );
    };
    let key = config.resolved_api_key();
    if key.is_empty() {
        return BalanceStatus::Error("未配置 API key，无法查询余额".to_string());
    }
    let mut req = client
        .get(&url)
        .bearer_auth(&key)
        .timeout(Duration::from_secs(8))
        .header(reqwest::header::ACCEPT, "application/json");
    // 保持与 DSH 相同的 UA，避免部分网关拒绝空 UA。
    req = req.header(reqwest::header::USER_AGENT, format!("rmat/{}", env!("CARGO_PKG_VERSION")));
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            return BalanceStatus::Error(if e.is_timeout() {
                "余额查询超时".to_string()
            } else {
                format!("余额查询失败：{e}")
            });
        }
    };
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let detail = crate::openai::extract_api_error(&text);
        return BalanceStatus::Error(match status.as_u16() {
            401 | 403 => {
                format!("余额查询被拒绝（HTTP {}）：API key 无效或无权限（{detail}）", status.as_u16())
            }
            404 => format!("余额接口不存在（HTTP 404）：{url}"),
            code => format!("余额查询返回 HTTP {code}：{detail}"),
        });
    }
    let value: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => return BalanceStatus::Error(format!("解析余额响应失败：{e}")),
    };
    match parse_balance_json(&value) {
        Ok(wallets) => BalanceStatus::Ready(wallets),
        Err(e) => BalanceStatus::Error(e),
    }
}

/// 计算提供方的余额查询地址。
pub fn balance_url_for(config: &ProviderConfig) -> Option<String> {
    if config.kind != ProviderKind::Online {
        return None;
    }
    let custom = config.balance_url.trim();
    if !custom.is_empty() {
        return normalize_server_url(custom).ok();
    }
    if config.is_deepseek() {
        let base = normalize_v1_base(&config.base_url).ok()?;
        return Some(format!("{}/user/balance", server_root(&base)));
    }
    None
}

/// 生成内置的 OpenAI 兼容提供方配置说明（供 UI/诊断展示）。
pub fn provider_hint_lines() -> Vec<&'static str> {
    vec![
        "在 config.toml 的 [[providers]] 中添加在线或本地模型，例如：",
        "[[providers]]",
        "id = \"deepseek\"",
        "name = \"DeepSeek API\"",
        "kind = \"online\"            # online 或 local",
        "base_url = \"https://api.deepseek.com/v1\"",
        "api_key_env = \"DEEPSEEK_API_KEY\"",
        "models = [\"deepseek-chat\", \"deepseek-reasoner\"]",
        "default_model = \"deepseek-chat\"",
        "",
        "本地服务（Ollama :11434、LM Studio :1234、vLLM :8000、llama.cpp :8080）会被自动探测。",
    ]
}

/// 检查 id 是否为保留的内置提供方名。
pub fn is_reserved_id(id: &str) -> bool {
    !valid_provider_id(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_deepseek_and_generic_balances() {
        let ds = json!({
            "is_available": true,
            "balance_infos": [
                {"currency":"CNY","total_balance":"12.50","granted_balance":"2.50","topped_up_balance":"10.00"},
                {"currency":"USD","total_balance":"1.20","granted_balance":"0.20","topped_up_balance":"1.00"}
            ]
        });
        let wallets = parse_balance_json(&ds).unwrap();
        assert_eq!(wallets.len(), 2);
        assert_eq!(wallets[0].currency, "CNY");
        assert_eq!(wallets[0].total, "12.50");
        assert_eq!(wallets[0].granted.as_deref(), Some("2.50"));
        assert_eq!(wallets[1].is_available, Some(true));

        let generic = json!({"balance": 3.5, "currency": "USD"});
        let wallets = parse_balance_json(&generic).unwrap();
        assert_eq!(wallets.len(), 1);
        assert_eq!(wallets[0].total, "3.5");
        assert!(parse_balance_json(&json!({"foo": "bar"})).is_err());
    }

    #[test]
    fn merges_configured_and_fetched_models_preserving_order() {
        let configured = vec![OpenAiModel { id: "deepseek-chat".into(), context_length: None }];
        let fetched = vec![
            OpenAiModel { id: "deepseek-reasoner".into(), context_length: Some(65536) },
            OpenAiModel { id: "deepseek-chat".into(), context_length: Some(65536) },
        ];
        let merged = merge_models(&configured, fetched);
        assert_eq!(
            merged.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["deepseek-chat", "deepseek-reasoner"]
        );
        assert_eq!(merged[0].context_length, Some(65536));
    }

    #[test]
    fn effective_model_prefers_available_choice_then_default() {
        let state = ProviderState {
            config: ProviderConfig { default_model: "b".into(), ..Default::default() },
            source: ProviderSource::Configured,
            reachable: true,
            models: vec![
                OpenAiModel { id: "a".into(), context_length: None },
                OpenAiModel { id: "b".into(), context_length: None },
            ],
            error: None,
            api_key_configured: false,
            latency_ms: None,
        };
        assert_eq!(state.effective_model(Some("a")).as_deref(), Some("a"));
        assert_eq!(state.effective_model(Some("missing")).as_deref(), Some("b"));
        assert_eq!(state.effective_model(None).as_deref(), Some("b"));
    }

    #[test]
    fn balance_url_detection() {
        let mut cfg = ProviderConfig {
            id: "deepseek".into(),
            kind: ProviderKind::Online,
            base_url: "https://api.deepseek.com".into(),
            ..Default::default()
        };
        assert_eq!(balance_url_for(&cfg).as_deref(), Some("https://api.deepseek.com/user/balance"));
        cfg.balance_url = "https://example.com/custom/balance".into();
        assert_eq!(balance_url_for(&cfg).as_deref(), Some("https://example.com/custom/balance"));
        cfg.kind = ProviderKind::Local;
        assert!(balance_url_for(&cfg).is_none());
        let other = ProviderConfig {
            base_url: "https://api.openai.com/v1".into(),
            kind: ProviderKind::Online,
            ..Default::default()
        };
        assert!(balance_url_for(&other).is_none());
    }

    #[test]
    fn reserved_ids_and_backend_parse() {
        assert!(is_reserved_id("strata"));
        assert!(is_reserved_id("Bad ID"));
        assert!(!is_reserved_id("deepseek"));
    }
}
