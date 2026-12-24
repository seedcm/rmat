//! 本机 DSH 自动连接：复用 dst/dsh 在 ~/.dsh 中的登录凭据，自动启动 dsh web 并读取登录地址与令牌。
//! RMAT 不复制/解密 DSH 凭据；由 dsh web 进程使用本机 DSH 凭据完成模型登录。

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::config::{DshAccount, Paths, normalize_server_url, now_millis};
use crate::dsh::{DshClient, DshModelCatalog, DshPermissionCatalog, DshSessionSummary, DshVerifyInfo};

pub struct LocalDshConnected {
    pub account: DshAccount,
    pub client: Arc<DshClient>,
    pub sessions: Vec<DshSessionSummary>,
    pub catalog: DshModelCatalog,
    pub verify: DshVerifyInfo,
    pub permission_catalog: DshPermissionCatalog,
    pub reused: bool,
}

struct DshState {
    sessions: Vec<DshSessionSummary>,
    catalog: DshModelCatalog,
    verify: DshVerifyInfo,
    permission_catalog: DshPermissionCatalog,
}

/// 解析 dsh web 启动横幅，例如：
/// dsh web: http://127.0.0.1:39123/?token=abc...
pub fn parse_web_banner(text: &str) -> Option<(String, String)> {
    for line in text.lines() {
        let Some(idx) = line.find("dsh web:") else { continue };
        let rest = line[idx + "dsh web:".len()..].trim();
        let Some(raw) = rest.split_whitespace().next() else { continue };
        let Ok(url) = reqwest::Url::parse(raw) else { continue };
        let Some(token) = url.query_pairs().find(|(k, _)| k == "token").map(|(_, v)| v.to_string()) else {
            continue;
        };
        if token.trim().is_empty() {
            continue;
        }
        let Ok(base) = normalize_server_url(url.as_str()) else { continue };
        return Some((base, token));
    }
    None
}

fn local_dsh_bin() -> String {
    std::env::var("RMAT_DSH_BIN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "dsh".to_string())
}

fn local_log_path(paths: &Paths) -> PathBuf {
    paths.data_dir.join("dsh-web.log")
}

fn open_local_log(path: &Path) -> Result<File, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建 DSH 日志目录失败：{e}"))?;
    }
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path).map_err(|e| format!("创建 DSH 日志文件失败：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(file)
}

fn pid_is_local_dsh(pid: u32) -> bool {
    let Ok(raw) = std::fs::read(format!("/proc/{pid}/cmdline")) else { return false };
    let text = String::from_utf8_lossy(&raw).replace('\0', " ").to_ascii_lowercase();
    (text.contains("dsh") || text.contains("deepseek-ai")) && text.contains("web")
}

/// 停止由 RMAT 启动的本机 dsh web（仅当 PID 仍指向 dsh web 进程时）。
pub fn stop_local_web(pid: Option<u32>) {
    let Some(pid) = pid else { return };
    if pid == 0 || pid == std::process::id() || !pid_is_local_dsh(pid) {
        return;
    }
    let _ = Command::new("kill")
        .arg("-TERM")
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(50));
        if !pid_is_local_dsh(pid) {
            return;
        }
    }
    let _ = Command::new("kill")
        .arg("-KILL")
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn redact_secrets(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for part in text.split_whitespace() {
        let lower = part.to_ascii_lowercase();
        if lower.contains("token=") {
            out.push("token=<已脱敏>".to_string());
        } else if lower.starts_with("sk-") {
            out.push("sk-<已脱敏>".to_string());
        } else {
            out.push(part.to_string());
        }
    }
    out.join(" ")
}

fn log_tail(text: &str) -> String {
    let lines: Vec<String> = text
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(redact_secrets)
        .collect();
    lines.join(" | ")
}

async fn collect_state(client: &Arc<DshClient>) -> Result<DshState, String> {
    let catalog = client.model_catalog().await.map_err(|e| e.to_string())?;
    let sessions = client.list_sessions().await.map_err(|e| e.to_string())?;
    let permission_catalog = match client.permission_catalog().await {
        Ok(c) => c,
        Err(e) => {
            let mut fallback = DshPermissionCatalog::fallback();
            fallback.note = Some(format!("读取权限目录失败：{e}"));
            fallback
        }
    };
    let verify = DshVerifyInfo {
        session_count: sessions.len(),
        model_count: catalog.model_count(),
        provider_count: catalog.groups.len(),
        default_model: catalog.first_valid_selection(),
    };
    Ok(DshState { sessions, catalog, verify, permission_catalog })
}

fn connected(
    account: DshAccount,
    client: Arc<DshClient>,
    state: DshState,
    reused: bool,
) -> LocalDshConnected {
    LocalDshConnected {
        account,
        client,
        sessions: state.sessions,
        catalog: state.catalog,
        verify: state.verify,
        permission_catalog: state.permission_catalog,
        reused,
    }
}

/// 复用本机 DSH 凭据（dst/dsh 的 ~/.dsh 登录）：优先复用仍存活的本机 dsh web；
/// 否则启动新的 dsh web --host 127.0.0.1 --port 0 并读取其启动地址/令牌。
pub async fn local_dsh_connect(
    previous: Option<&DshAccount>,
    paths: &Paths,
) -> Result<LocalDshConnected, String> {
    if let Some(prev) = previous
        && prev.local_managed
        && prev.is_configured()
    {
        if let Ok(client) = DshClient::new(prev, 30)
            && let Ok(Ok(state)) = tokio::time::timeout(Duration::from_secs(10), collect_state(&client)).await
        {
            return Ok(connected(prev.clone(), client, state, true));
        }
        stop_local_web(prev.local_pid);
    }

    let log_path = local_log_path(paths);
    let log = open_local_log(&log_path)?;
    let log_err = log.try_clone().map_err(|e| format!("初始化 DSH 日志失败：{e}"))?;
    let bin = local_dsh_bin();
    let mut cmd = Command::new(&bin);
    cmd.arg("web")
        .arg("--no-open")
        .arg("--host")
        .arg("127.0.0.1")
        .arg("--port")
        .arg("0")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!(
            "未找到 {bin} 命令：本机 DSH 自动连接需要已安装并登录的 DeepSeek Harness（dsh，例如 dst 使用的同一个 dsh）；请先运行 dst doctor 检查，或设置 RMAT_DSH_BIN 指定 dsh 路径（{e}）"
        ),
        _ => format!("启动本机 dsh web 失败：{e}"),
    })?;
    let pid = child.id();
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut banner = None;
    while Instant::now() < deadline {
        if let Ok(text) = std::fs::read_to_string(&log_path)
            && let Some(found) = parse_web_banner(&text)
        {
            banner = Some(found);
            break;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let tail = std::fs::read_to_string(&log_path).map(|t| log_tail(&t)).unwrap_or_default();
                let detail = if tail.is_empty() {
                    String::new()
                } else {
                    format!("：{tail}（日志：{}）", log_path.display())
                };
                return Err(format!(
                    "本机 dsh web 启动后退出（{status}）{detail}；请检查 DSH 登录与 profile（dst doctor / dsh web）"
                ));
            }
            Err(e) => {
                stop_local_web(Some(pid));
                return Err(format!("等待本机 dsh web 启动失败：{e}"));
            }
            _ => {}
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let Some((base, token)) = banner else {
        stop_local_web(Some(pid));
        return Err(format!(
            "等待本机 dsh web 输出登录地址超时（25s）；请检查 dst/dsh 登录状态（dst doctor）与日志：{}",
            log_path.display()
        ));
    };
    let account = DshAccount {
        url: base,
        username: String::new(),
        password: String::new(),
        token,
        saved_at: now_millis(),
        local_managed: true,
        local_pid: Some(pid),
    };
    let client = match DshClient::new(&account, 30) {
        Ok(c) => c,
        Err(e) => {
            stop_local_web(Some(pid));
            return Err(format!("连接本机 dsh web 失败：{e}"));
        }
    };
    let state = match tokio::time::timeout(Duration::from_secs(25), collect_state(&client)).await {
        Ok(Ok(state)) => state,
        Ok(Err(e)) => {
            stop_local_web(Some(pid));
            return Err(format!("连接本机 dsh web 失败：{e}"));
        }
        Err(_) => {
            stop_local_web(Some(pid));
            return Err("连接本机 dsh web 超时（25s）".to_string());
        }
    };
    Ok(connected(account, client, state, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dsh_web_banner_and_token() {
        let text = "warn: something\n dsh web: http://127.0.0.1:39123/?token=abc_DEF-123 \n";
        let (base, token) = parse_web_banner(text).expect("banner");
        assert_eq!(base, "http://127.0.0.1:39123");
        assert_eq!(token, "abc_DEF-123");
        assert!(parse_web_banner("no banner here").is_none());
        assert!(parse_web_banner("dsh web: http://127.0.0.1:1/").is_none());
        assert!(parse_web_banner("dsh web: https://example.com/?token=").is_none());
    }

    #[test]
    fn dsh_log_tail_redacts_tokens_and_keys() {
        let text = "line one token=secret123\nline two sk-apitest\n\n";
        let tail = log_tail(text);
        assert!(!tail.contains("secret123"), "{tail}");
        assert!(!tail.contains("sk-apitest"), "{tail}");
        assert!(tail.contains("<已脱敏>"));
    }
}
