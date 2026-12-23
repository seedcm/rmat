//! 配置、路径、凭据与 URL 规整。
//!
//! 配置位于 `~/.config/mt/config.toml`（可用 `MT_CONFIG_DIR` 覆盖），
//! 在线 DSH 的账号凭据单独存放在 `dsh_account.toml`（0600 权限），
//! 本地会话与输入历史位于 `~/.local/share/mt`（可用 `MT_DATA_DIR` 覆盖）。

use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BackendKind {
    #[default]
    Strata,
    Dsh,
}

impl BackendKind {
    pub fn label(self) -> &'static str {
        match self {
            BackendKind::Strata => "本地 Strata",
            BackendKind::Dsh => "在线 DSH",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            BackendKind::Strata => "Strata",
            BackendKind::Dsh => "DSH",
        }
    }

    pub fn other(self) -> Self {
        match self {
            BackendKind::Strata => BackendKind::Dsh,
            BackendKind::Dsh => BackendKind::Strata,
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "strata" | "local" | "本地" => Some(BackendKind::Strata),
            "dsh" | "online" | "在线" => Some(BackendKind::Dsh),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct Config {
    pub general: GeneralConfig,
    pub strata: StrataConfig,
    pub dsh: DshConfig,
    pub ui: UiConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    /// 默认后端：`strata`（本地）或 `dsh`（在线）。
    pub default_backend: BackendKind,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self { default_backend: BackendKind::Strata }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StrataConfig {
    /// Strata CLI 可执行文件（默认 `strata`）。
    pub command: String,
    /// 本地 Strata 服务地址（例如 `http://127.0.0.1:18080/v1`）。留空自动探测。
    pub base_url: String,
    /// `strata runtime` 使用的已保存 profile。留空自动选择。
    pub profile: String,
    /// 若 Strata 服务启用了 API key，在此填写（也读取 `STRATA_API_KEY`）。
    pub api_key: String,
    /// 打开 MT 时是否自动启动 Strata 运行时。
    pub auto_start: bool,
    /// 启动运行时等待就绪的秒数。
    pub start_timeout_secs: u64,
    /// 单次本地推理的请求超时秒数。
    pub request_timeout_secs: u64,
    /// 选用的模型；留空使用服务端报告的第一个模型。
    pub model: String,
}

impl Default for StrataConfig {
    fn default() -> Self {
        Self {
            command: "strata".to_string(),
            base_url: String::new(),
            profile: String::new(),
            api_key: String::new(),
            auto_start: false,
            start_timeout_secs: 90,
            request_timeout_secs: 600,
            model: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DshConfig {
    /// 上次登录的在线 DSH 地址（凭据文件保存后以此为准，这里仅作预填）。
    pub url: String,
    /// 新会话的远端工作目录；留空使用 DSH 服务端默认值。
    pub default_cwd: String,
    /// 偏好的模型，格式 `provider/model`（例如 `strata-local/qwen4-35b-a3b-compact`）。
    pub model: String,
    /// RPC 请求超时秒数。
    pub request_timeout_secs: u64,
    /// 等待在线会话时的轮询间隔（毫秒）。
    pub poll_interval_ms: u64,
    /// 等待在线会话完成的最长秒数。
    pub wait_timeout_secs: u64,
}

impl Default for DshConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            default_cwd: String::new(),
            model: String::new(),
            request_timeout_secs: 30,
            poll_interval_ms: 500,
            wait_timeout_secs: 900,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// 主题：`aurora`、`ember` 或 `mono`。
    pub theme: String,
    /// 是否展示模型思考过程。
    pub show_reasoning: bool,
    /// 是否展示侧栏（宽终端）。
    pub show_sidebar: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self { theme: "aurora".to_string(), show_reasoning: true, show_sidebar: true }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(text) => {
                toml::from_str(&text).with_context(|| format!("解析配置文件失败：{}", path.display()))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(err) => Err(err).with_context(|| format!("读取配置文件失败：{}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let text = toml::to_string_pretty(self).context("序列化配置失败")?;
        write_private_atomic(path, text.as_bytes(), 0o600)?;
        Ok(())
    }

    /// Strata 实际使用的 API key：配置优先，其次环境变量。
    pub fn strata_api_key(&self) -> String {
        if !self.strata.api_key.trim().is_empty() {
            self.strata.api_key.trim().to_string()
        } else {
            std::env::var("STRATA_API_KEY").unwrap_or_default().trim().to_string()
        }
    }
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl Paths {
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        let config_dir = std::env::var_os("MT_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config").join("mt"));
        let data_dir = std::env::var_os("MT_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("share").join("mt"));
        Self { config_dir, data_dir }
    }

    pub fn for_test(root: &Path) -> Self {
        Self { config_dir: root.join("config"), data_dir: root.join("data") }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn credentials_file(&self) -> PathBuf {
        self.config_dir.join("dsh_account.toml")
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.data_dir.join("sessions")
    }

    pub fn history_file(&self) -> PathBuf {
        self.data_dir.join("input_history.json")
    }

    pub fn ensure(&self) -> Result<()> {
        fs::create_dir_all(&self.config_dir)
            .with_context(|| format!("创建配置目录失败：{}", self.config_dir.display()))?;
        fs::create_dir_all(self.sessions_dir())
            .with_context(|| format!("创建数据目录失败：{}", self.sessions_dir().display()))?;
        Ok(())
    }
}

/// 在线 DSH 登录凭据。手动实现 Debug，避免把密码/令牌写入日志或 panic 输出。
#[derive(Clone, Serialize, Deserialize, Default)]
pub struct DshAccount {
    pub url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    pub token: String,
    #[serde(default)]
    pub saved_at: i64,
}

impl fmt::Debug for DshAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DshAccount")
            .field("url", &self.url)
            .field("username", &self.username)
            .field("password", &if self.password.is_empty() { "" } else { "<redacted>" })
            .field("token", &if self.token.is_empty() { "" } else { "<redacted>" })
            .finish()
    }
}

impl DshAccount {
    pub fn is_configured(&self) -> bool {
        !self.url.trim().is_empty() && !self.token.trim().is_empty()
    }

    pub fn basic_auth(&self) -> Option<(String, String)> {
        if self.username.is_empty() && self.password.is_empty() {
            None
        } else {
            Some((self.username.clone(), self.password.clone()))
        }
    }

    pub fn display_url(&self) -> String {
        normalize_server_url(&self.url).unwrap_or_else(|_| self.url.clone())
    }

    pub fn masked_token(&self) -> String {
        mask_secret(&self.token)
    }
}

pub fn mask_secret(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.is_empty() {
        return "(未设置)".to_string();
    }
    if chars.len() <= 6 {
        return "•".repeat(chars.len());
    }
    let head: String = chars.iter().take(3).collect();
    let tail: String = chars.iter().skip(chars.len() - 2).collect();
    format!("{head}…{tail}")
}

pub fn load_account(path: &Path) -> Result<Option<DshAccount>> {
    match fs::read_to_string(path) {
        Ok(text) => {
            let account: DshAccount =
                toml::from_str(&text).with_context(|| format!("解析凭据文件失败：{}", path.display()))?;
            if account.is_configured() { Ok(Some(account)) } else { Ok(None) }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("读取凭据文件失败：{}", path.display())),
    }
}

pub fn save_account(path: &Path, account: &DshAccount) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = toml::to_string_pretty(account).context("序列化凭据失败")?;
    write_private_atomic(path, text.as_bytes(), 0o600)
}

pub fn clear_account(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("删除凭据文件失败：{}", path.display())),
    }
}

/// 私有文件原子写入：先写同目录临时文件、设置权限，再 rename。
pub fn write_private_atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.tmp-{}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("mt"),
        uuid::Uuid::new_v4()
    ));
    {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        #[cfg(not(unix))]
        let _ = mode;
        file.write_all(bytes)?;
        file.sync_all().ok();
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

/// 解析登录地址：允许省略协议（回环地址默认 http，其余默认 https），
/// 也接受从浏览器复制的 `https://host/?token=...` 形式并提取 token。
pub fn parse_login_target(raw_url: &str, raw_token: &str) -> Result<(String, String), String> {
    let mut input = raw_url.trim().to_string();
    if input.is_empty() {
        return Err("服务器地址不能为空".to_string());
    }
    let mut token = raw_token.trim().to_string();
    if !input.contains("://") {
        let lower = input.to_ascii_lowercase();
        let local = lower.starts_with("localhost") || lower.starts_with("127.") || lower.starts_with("[::1]");
        input = format!("{}://{}", if local { "http" } else { "https" }, input);
    }
    let mut url = reqwest::Url::parse(&input).map_err(|e| format!("服务器地址无效：{e}"))?;
    if let Some(pairs) =
        url.query_pairs().find(|(k, _)| k == "token" || k == "web_token").map(|(_, v)| v.to_string())
        && token.is_empty()
    {
        token = pairs;
    }
    let scheme = url.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!("不支持的协议：{scheme}（只支持 http/https）"));
    }
    if url.host_str().is_none() {
        return Err("服务器地址缺少主机名".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("请不要把用户名/密码写进地址，使用下面的用户名和密码输入框".to_string());
    }
    url.set_query(None);
    url.set_fragment(None);
    let mut normalized = url.to_string();
    while normalized.ends_with('/') {
        normalized.pop();
    }
    if normalized.is_empty() {
        return Err("服务器地址无效".to_string());
    }
    Ok((normalized, token))
}

/// 规整 DSH 基础地址（不含末尾斜杠）。
pub fn normalize_server_url(input: &str) -> std::result::Result<String, String> {
    let trimmed = input.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("地址为空".to_string());
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        let lower = trimmed.to_ascii_lowercase();
        let local = lower.starts_with("localhost") || lower.starts_with("127.") || lower.starts_with("[::1]");
        format!("{}://{}", if local { "http" } else { "https" }, trimmed)
    };
    let mut url = reqwest::Url::parse(&with_scheme).map_err(|e| format!("地址无效：{e}"))?;
    let scheme = url.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!("不支持的协议：{scheme}"));
    }
    if url.host_str().is_none() {
        return Err("地址缺少主机名".to_string());
    }
    url.set_query(None);
    url.set_fragment(None);
    let mut out = url.to_string();
    while out.ends_with('/') {
        out.pop();
    }
    Ok(out)
}

/// 规整 OpenAI 兼容的 base URL，确保以 `/v1` 结尾。
pub fn normalize_v1_base(input: &str) -> Result<String> {
    let normalized = normalize_server_url(input).map_err(|e| anyhow!(e))?;
    if normalized.ends_with("/v1") { Ok(normalized) } else { Ok(format!("{normalized}/v1")) }
}

/// 由 `/v1` base 得到服务根地址（用于 /health、/v1/status 等）。
pub fn server_root(v1_base: &str) -> String {
    let s = v1_base.trim_end_matches('/');
    s.strip_suffix("/v1").unwrap_or(s).to_string()
}

/// 拼接基础地址与路径。
pub fn join_url(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), path.trim_start_matches('/'))
}

pub fn is_loopback_url(url: &str) -> bool {
    let candidate = if url.contains("://") { url.to_string() } else { format!("http://{url}") };
    match reqwest::Url::parse(&candidate) {
        Ok(u) => matches!(u.host_str(), Some("localhost") | Some("127.0.0.1") | Some("::1") | Some("[::1]")),
        Err(_) => false,
    }
}

/// 返回不含协议与路径的显示主机。
pub fn display_authority(url: &str) -> String {
    let candidate = if url.contains("://") { url.to_string() } else { format!("http://{url}") };
    match reqwest::Url::parse(&candidate) {
        Ok(u) => {
            let host = u.host_str().unwrap_or("?");
            match u.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            }
        }
        Err(_) => url.to_string(),
    }
}

pub fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn format_timestamp(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_millis_opt(ms) {
        chrono::LocalResult::Single(dt) => dt.format("%m-%d %H:%M").to_string(),
        _ => "--".to_string(),
    }
}

pub fn format_clock(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_millis_opt(ms) {
        chrono::LocalResult::Single(dt) => dt.format("%H:%M").to_string(),
        _ => "--:--".to_string(),
    }
}

pub fn anyhow_err(msg: impl Into<String>) -> anyhow::Error {
    anyhow!(msg.into())
}

pub fn bail_msg<T>(msg: impl Into<String>) -> Result<T> {
    bail!(msg.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_launch_url_extracts_token_and_strips_query() {
        let (url, token) = parse_login_target("http://127.0.0.1:39123/?token=abc123", "").unwrap();
        assert_eq!(url, "http://127.0.0.1:39123");
        assert_eq!(token, "abc123");
    }

    #[test]
    fn login_target_defaults_scheme_by_host() {
        let (url, _) = parse_login_target("localhost:39123", "t").unwrap();
        assert_eq!(url, "http://localhost:39123");
        let (url, _) = parse_login_target("dsh.example.com", "t").unwrap();
        assert_eq!(url, "https://dsh.example.com");
        let (url, _) = parse_login_target("https://dsh.example.com/prefix/", "t").unwrap();
        assert_eq!(url, "https://dsh.example.com/prefix");
    }

    #[test]
    fn v1_base_normalization() {
        assert_eq!(normalize_v1_base("http://127.0.0.1:18080").unwrap(), "http://127.0.0.1:18080/v1");
        assert_eq!(normalize_v1_base("http://127.0.0.1:18080/v1/").unwrap(), "http://127.0.0.1:18080/v1");
        assert_eq!(server_root("http://127.0.0.1:18080/v1"), "http://127.0.0.1:18080");
        assert!(is_loopback_url("http://localhost:8080"));
        assert!(!is_loopback_url("https://dsh.example.com"));
    }

    #[test]
    fn account_roundtrip_is_private_and_redacted() {
        let root = std::env::temp_dir().join(format!("mt-config-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let account = DshAccount {
            url: "https://dsh.example.com".into(),
            username: "alice".into(),
            password: "s3cret".into(),
            token: "tok-123456789".into(),
            saved_at: 1,
        };
        let file = paths.credentials_file();
        save_account(&file, &account).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let debug = format!("{account:?}");
        assert!(!debug.contains("s3cret"));
        assert!(!debug.contains("tok-123456789"));
        let loaded = load_account(&file).unwrap().unwrap();
        assert_eq!(loaded.token, account.token);
        clear_account(&file).unwrap();
        assert!(load_account(&file).unwrap().is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn config_roundtrip_and_defaults() {
        let root = std::env::temp_dir().join(format!("mt-config-test-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        let mut cfg = Config::default();
        assert_eq!(cfg.general.default_backend, BackendKind::Strata);
        assert_eq!(cfg.strata.command, "strata");
        cfg.dsh.url = "https://dsh.example.com".into();
        cfg.ui.theme = "ember".into();
        let file = paths.config_file();
        cfg.save(&file).unwrap();
        let loaded = Config::load(&file).unwrap();
        assert_eq!(loaded.dsh.url, "https://dsh.example.com");
        assert_eq!(loaded.ui.theme, "ember");
        assert!(loaded.ui.show_sidebar);
        let _ = fs::remove_dir_all(&root);
    }
}
