//! 内嵌的 Strata 控制面：发现 CLI / profile、探测本地推理服务、启停运行时。
//!
//! RMAT 不重新实现推理引擎；它驱动本机已安装的 `strata`（Terminal / Desktop 均可），
//! 并通过 Strata 提供的 OpenAI 兼容接口（`/v1/chat/completions`、`/v1/models`）
//! 完成完全本地的对话。没有网络请求会离开本机。

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use reqwest::Client;
use serde_json::Value;
use tokio::process::Command;
use tokio::time::timeout;

use crate::config::{StrataConfig, normalize_v1_base, now_millis, server_root};

pub const DEFAULT_STRATA_BASE: &str = "http://127.0.0.1:8080/v1";

#[derive(Debug, Clone, Default)]
pub struct StrataDiscovery {
    pub cli_installed: bool,
    pub cli_version: Option<String>,
    pub profiles: Vec<String>,
    pub profile: Option<String>,
    pub plan_model: Option<String>,
    pub plan_host: Option<String>,
    pub plan_port: Option<u16>,
    pub auto_base_url: Option<String>,
    pub configured_base_url: Option<String>,
    pub effective_base_url: String,
    pub note: Option<String>,
}

impl StrataDiscovery {
    pub fn has_profile(&self) -> bool {
        self.profile.as_ref().is_some_and(|p| !p.is_empty())
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StrataModelInfo {
    pub id: String,
    pub context_length: Option<u64>,
    pub loaded: bool,
}

#[derive(Debug, Clone, Default)]
pub struct StrataStatus {
    pub reachable: bool,
    pub base_url: String,
    pub checked_at: i64,
    pub models: Vec<StrataModelInfo>,
    pub active_model: Option<String>,
    pub context_length: Option<u64>,
    pub loaded: Option<bool>,
    pub uptime_s: Option<u64>,
    pub engine: Option<String>,
    pub gpu: Option<String>,
    pub vram_used_mib: Option<f64>,
    pub vram_total_mib: Option<f64>,
    pub ram_used_gib: Option<f64>,
    pub ram_total_gib: Option<f64>,
    pub requests: Option<u64>,
    pub serving: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrataLifecycle {
    Unknown,
    Stopped,
    Starting,
    Running,
    Stopping,
    Verifying,
}

impl StrataLifecycle {
    pub fn label(self) -> &'static str {
        match self {
            StrataLifecycle::Unknown => "检测中",
            StrataLifecycle::Stopped => "未运行",
            StrataLifecycle::Starting => "启动中",
            StrataLifecycle::Running => "运行中",
            StrataLifecycle::Stopping => "停止中",
            StrataLifecycle::Verifying => "校验中",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrataOp {
    Start,
    Stop,
    Restart,
    Verify,
}

impl StrataOp {
    pub fn label(self) -> &'static str {
        match self {
            StrataOp::Start => "启动",
            StrataOp::Stop => "停止",
            StrataOp::Restart => "重启",
            StrataOp::Verify => "校验",
        }
    }

    pub fn busy_label(self) -> &'static str {
        match self {
            StrataOp::Start => "正在启动 Strata…",
            StrataOp::Stop => "正在停止 Strata…",
            StrataOp::Restart => "正在重启 Strata…",
            StrataOp::Verify => "正在校验 Strata…",
        }
    }
}

fn cli_timeout() -> Duration {
    Duration::from_secs(6)
}

async fn run_cli_raw(
    command: &str,
    args: &[String],
    wait: Duration,
) -> Result<(bool, String, String), String> {
    let mut cmd = Command::new(command);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let output = match timeout(wait, cmd.output()).await {
        Err(_) => return Err(format!("运行 {command} 超时（{} 秒）", wait.as_secs())),
        Ok(Err(e)) => return Err(format!("无法运行 {command}：{e}")),
        Ok(Ok(out)) => out,
    };
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    ))
}

/// 从命令输出里找出最后一个 JSON 对象（Strata 的 --json 输出通常单行）。
pub fn extract_json(stdout: &str) -> Option<Value> {
    let trimmed = stdout.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed)
        && v.is_object()
    {
        return Some(v);
    }
    for line in trimmed.lines().rev() {
        let line = line.trim();
        if line.starts_with('{')
            && line.ends_with('}')
            && let Ok(v) = serde_json::from_str::<Value>(line)
            && v.is_object()
        {
            return Some(v);
        }
    }
    None
}

fn scan_profile_files() -> Vec<String> {
    let mut names = Vec::new();
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return names };
    let dir = home.join(".config").join("strata").join("profiles");
    let Ok(entries) = std::fs::read_dir(dir) else { return names };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("json")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            names.push(stem.to_string());
        }
    }
    names.sort();
    names
}

/// 读取 Strata CLI 安装情况、saved profiles，以及所选 profile 的 host/port/model 规划。
pub async fn discover(cfg: &StrataConfig, _http: &Client) -> StrataDiscovery {
    let mut d = StrataDiscovery::default();

    if !cfg.base_url.trim().is_empty() {
        match normalize_v1_base(&cfg.base_url) {
            Ok(base) => d.configured_base_url = Some(base),
            Err(e) => d.note = Some(format!("配置的 Strata 地址无效：{e}")),
        }
    }

    let version_args = vec!["--version".to_string()];
    match run_cli_raw(&cfg.command, &version_args, cli_timeout()).await {
        Ok((ok, stdout, _stderr)) if ok => {
            d.cli_installed = true;
            d.cli_version = stdout.lines().next().map(|l| l.trim().to_string()).filter(|s| !s.is_empty());
        }
        Ok(_) => {
            d.cli_installed = false;
        }
        Err(e) => {
            d.cli_installed = false;
            if d.note.is_none() {
                d.note = Some(e);
            }
        }
    }

    if d.cli_installed {
        let mut profiles = Vec::new();
        let list_args = vec!["profile".to_string(), "list".to_string(), "--json".to_string()];
        if let Ok((true, stdout, _)) = run_cli_raw(&cfg.command, &list_args, cli_timeout()).await
            && let Some(json) = extract_json(&stdout)
            && let Some(arr) = json.get("profiles").and_then(Value::as_array)
        {
            for p in arr {
                if let Some(id) = p.get("id").and_then(Value::as_str) {
                    profiles.push(id.to_string());
                }
            }
        }
        if profiles.is_empty() {
            profiles = scan_profile_files();
        }
        d.profiles = profiles;

        let chosen = if !cfg.profile.trim().is_empty() {
            Some(cfg.profile.trim().to_string())
        } else {
            d.profiles
                .iter()
                .find(|p| p.starts_with("launch-"))
                .cloned()
                .or_else(|| d.profiles.first().cloned())
        };
        d.profile = chosen;

        if let Some(profile) = d.profile.clone() {
            let plan_args = vec![
                "runtime".to_string(),
                "start".to_string(),
                "--profile".to_string(),
                profile.clone(),
                "--plan".to_string(),
                "--json".to_string(),
            ];
            match run_cli_raw(&cfg.command, &plan_args, Duration::from_secs(8)).await {
                Ok((_, stdout, stderr)) => {
                    if let Some(json) = extract_json(&stdout) {
                        let launch = json.pointer("/plan/launch");
                        d.plan_model = launch
                            .and_then(|l| l.get("model_name"))
                            .and_then(Value::as_str)
                            .map(ToString::to_string);
                        let host = launch
                            .and_then(|l| l.pointer("/effective/host"))
                            .and_then(Value::as_str)
                            .unwrap_or("127.0.0.1");
                        let port = launch.and_then(|l| l.pointer("/effective/port")).and_then(Value::as_u64);
                        if let Some(port) = port {
                            d.plan_host = Some(host.to_string());
                            d.plan_port = Some(port as u16);
                            let host_part = if host.contains(':') && !host.starts_with('[') {
                                format!("[{host}]")
                            } else {
                                host.to_string()
                            };
                            d.auto_base_url = Some(format!("http://{host_part}:{port}/v1"));
                        }
                    } else if d.note.is_none() {
                        let hint = stderr.lines().last().unwrap_or("").trim();
                        if !hint.is_empty() {
                            d.note = Some(format!("无法读取 profile {profile} 的启动规划：{hint}"));
                        }
                    }
                }
                Err(e) => {
                    if d.note.is_none() {
                        d.note = Some(e);
                    }
                }
            }
        }
    }

    d.effective_base_url = d
        .configured_base_url
        .clone()
        .or_else(|| d.auto_base_url.clone())
        .unwrap_or_else(|| DEFAULT_STRATA_BASE.to_string());
    d
}

fn auth(req: reqwest::RequestBuilder, api_key: &str) -> reqwest::RequestBuilder {
    if api_key.trim().is_empty() { req } else { req.bearer_auth(api_key.trim()) }
}

/// 探测本地 Strata 服务，并采集模型与运行状态。
pub async fn probe(client: &Client, base_url: &str, api_key: &str) -> StrataStatus {
    let base = base_url.trim_end_matches('/').to_string();
    let mut status = StrataStatus { base_url: base.clone(), checked_at: now_millis(), ..Default::default() };
    let root = server_root(&base);

    let models_url = format!("{base}/models");
    let models_resp =
        match timeout(Duration::from_millis(1800), auth(client.get(&models_url), api_key).send()).await {
            Ok(Ok(resp)) => resp,
            Ok(Err(e)) => {
                status.error = Some(format!("无法连接本地 Strata：{e}"));
                return status;
            }
            Err(_) => {
                status.error = Some("连接本地 Strata 超时".to_string());
                return status;
            }
        };
    if !models_resp.status().is_success() {
        let code = models_resp.status();
        let body = models_resp.text().await.unwrap_or_default();
        status.error = Some(if code.as_u16() == 401 || code.as_u16() == 403 {
            format!("Strata 拒绝了请求（HTTP {}）：请检查 [strata].api_key / STRATA_API_KEY", code.as_u16())
        } else {
            format!("本地 Strata 返回 HTTP {}：{}", code.as_u16(), short_body(&body))
        });
        return status;
    }
    let models_json: Value = match models_resp.json().await {
        Ok(v) => v,
        Err(e) => {
            status.error = Some(format!("解析 /v1/models 失败：{e}"));
            return status;
        }
    };
    status.reachable = true;

    if let Some(arr) = models_json.get("data").and_then(Value::as_array) {
        for item in arr {
            let Some(id) = item.get("id").and_then(Value::as_str) else { continue };
            let loaded = item.pointer("/status/value").and_then(Value::as_str).is_some_and(|s| s == "loaded");
            let context = item
                .get("max_model_len")
                .or_else(|| item.get("context_length"))
                .or_else(|| item.get("max_context_length"))
                .and_then(Value::as_u64);
            status.models.push(StrataModelInfo { id: id.to_string(), context_length: context, loaded });
        }
    }
    status.active_model =
        status.models.iter().find(|m| m.loaded).or_else(|| status.models.first()).map(|m| m.id.clone());
    status.context_length = status
        .models
        .iter()
        .find(|m| Some(&m.id) == status.active_model.as_ref())
        .and_then(|m| m.context_length);

    // /v1/status 提供更丰富的遥测；失败不影响可达性判断。
    let status_url = format!("{root}/v1/status");
    if let Ok(Ok(resp)) =
        timeout(Duration::from_millis(1400), auth(client.get(&status_url), api_key).send()).await
        && resp.status().is_success()
        && let Ok(v) = resp.json::<Value>().await
    {
        if let Some(model) = v.get("model").and_then(Value::as_str)
            && !model.is_empty()
            && (status.active_model.is_none() || status.models.is_empty())
        {
            status.active_model = Some(model.to_string());
        }
        status.loaded = v.get("loaded").and_then(Value::as_bool);
        status.uptime_s = v.get("uptime_s").and_then(Value::as_u64);
        if let Some(engine) = v.get("engine") {
            status.engine = engine.as_str().map(ToString::to_string).or_else(|| {
                engine.get("version").and_then(Value::as_str).map(|s| format!("Strata Engine {s}"))
            });
        }
        if status.context_length.is_none() {
            status.context_length = v.pointer("/context/native").and_then(Value::as_u64);
        }
        status.serving = v.pointer("/concurrency/serving").and_then(Value::as_u64);
        status.requests = v.pointer("/activity/requests").and_then(Value::as_u64);
        status.gpu = v.pointer("/machine/gpu/name").and_then(Value::as_str).map(ToString::to_string);
        status.vram_used_mib = v.pointer("/machine/gpu/used_mib").and_then(Value::as_f64);
        status.vram_total_mib = v.pointer("/machine/gpu/total_mib").and_then(Value::as_f64);
        status.ram_used_gib = v.pointer("/machine/ram/used_gib").and_then(Value::as_f64);
        status.ram_total_gib = v.pointer("/machine/ram/total_gib").and_then(Value::as_f64);
    }
    status
}

fn short_body(body: &str) -> String {
    let clean = body.trim().replace(['\n', '\r'], " ");
    clean.chars().take(180).collect()
}

/// 执行 Strata 运行时操作（启动/停止/重启/校验）。返回适合展示的摘要。
pub async fn run_op(op: StrataOp, cfg: &StrataConfig, profile: &str) -> Result<String, String> {
    if profile.trim().is_empty() {
        return Err("没有可用的 Strata profile：请先运行 `strata launch` 保存一个 profile，或在 config.toml 的 [strata].profile 中指定。".to_string());
    }
    let profile = profile.trim();
    let startup_wait = cfg.start_timeout_secs.clamp(5, 600);
    let (args, wait_secs): (Vec<String>, u64) = match op {
        StrataOp::Start => (
            vec![
                "runtime".into(),
                "start".into(),
                "--profile".into(),
                profile.into(),
                "--wait".into(),
                startup_wait.to_string(),
                "--json".into(),
            ],
            startup_wait + 25,
        ),
        StrataOp::Stop => (
            vec![
                "runtime".into(),
                "stop".into(),
                "--profile".into(),
                profile.into(),
                "--wait".into(),
                "30".into(),
                "--json".into(),
            ],
            50,
        ),
        StrataOp::Restart => (
            vec![
                "runtime".into(),
                "restart".into(),
                "--profile".into(),
                profile.into(),
                "--wait".into(),
                "30".into(),
                "--startup-wait".into(),
                startup_wait.to_string(),
                "--json".into(),
            ],
            startup_wait + 60,
        ),
        StrataOp::Verify => (
            vec![
                "runtime".into(),
                "verify".into(),
                "--profile".into(),
                profile.into(),
                "--wait".into(),
                "30".into(),
                "--load".into(),
                "--json".into(),
            ],
            50,
        ),
    };
    let (success, stdout, stderr) = run_cli_raw(&cfg.command, &args, Duration::from_secs(wait_secs)).await?;
    let json = extract_json(&stdout);

    if let Some(j) = &json {
        let ok = j.get("ok").and_then(Value::as_bool).unwrap_or(success);
        if !ok {
            let msg = j
                .get("error")
                .and_then(Value::as_str)
                .or_else(|| j.get("message").and_then(Value::as_str))
                .map(ToString::to_string)
                .unwrap_or_else(|| {
                    first_nonempty(&stderr)
                        .or_else(|| first_nonempty(&stdout))
                        .unwrap_or_else(|| "Strata 操作失败".into())
                });
            return Err(format!("Strata {}失败：{}", op.label(), msg));
        }
        let state = j.get("state").and_then(Value::as_str);
        let detail = match op {
            StrataOp::Start => match state {
                Some(s) => format!("Strata 已启动（state={s}）"),
                None => "Strata 已启动".to_string(),
            },
            StrataOp::Stop => "Strata 已停止".to_string(),
            StrataOp::Restart => "Strata 已重启".to_string(),
            StrataOp::Verify => {
                match j.pointer("/verification/ok").or_else(|| j.get("verified")).and_then(Value::as_bool) {
                    Some(true) => "Strata 校验通过（API 与 token 生成正常）".to_string(),
                    _ => "Strata 校验完成".to_string(),
                }
            }
        };
        return Ok(detail);
    }

    if success {
        let line = first_nonempty(&stdout).unwrap_or_else(|| format!("Strata {}完成", op.label()));
        Ok(format!("{}：{}", op.label(), line))
    } else {
        let msg = first_nonempty(&stderr)
            .or_else(|| first_nonempty(&stdout))
            .unwrap_or_else(|| "命令以非零状态退出".to_string());
        Err(format!("Strata {}失败：{}", op.label(), msg))
    }
}

fn first_nonempty(text: &str) -> Option<String> {
    text.lines().map(str::trim).find(|l| !l.is_empty()).map(ToString::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extracts_json_from_noisy_output() {
        let json = extract_json("warning line\n{\"ok\": true, \"state\": \"running\"}\n").unwrap();
        assert_eq!(json["state"], "running");
        assert!(extract_json("not json").is_none());
    }

    #[test]
    fn parses_profile_plan_from_json() {
        let value = json!({
            "ok": true,
            "plan": {"launch": {"model_name": "qwen4-35b-a3b-compact", "effective": {"host": "127.0.0.1", "port": 18080}}}
        });
        let launch = value.pointer("/plan/launch").unwrap();
        assert_eq!(launch.get("model_name").and_then(Value::as_str), Some("qwen4-35b-a3b-compact"));
        assert_eq!(launch.pointer("/effective/port").and_then(Value::as_u64), Some(18080));
    }

    #[test]
    fn op_fails_cleanly_without_profile() {
        let cfg = StrataConfig::default();
        let err = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(run_op(StrataOp::Start, &cfg, ""))
            .unwrap_err();
        assert!(err.contains("profile"));
    }
}
