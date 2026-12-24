//! 在线模型凭据加密：AES-256-GCM 字段级认证加密 + 系统密钥托管。
//! 主密钥优先保存在系统 Secret Service（gnome-keyring / secret-tool），
//! 其次使用 systemd-creds（host+TPM2）封装，最后回退 0600 主密钥文件。

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};

const PREFIX: &str = "rmat-enc:v1:";
const AAD: &[u8] = b"rmat-secret-v1";
const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 12;

static KEY_CACHE: OnceLock<Mutex<HashMap<String, [u8; KEY_BYTES]>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<String, [u8; KEY_BYTES]>> {
    KEY_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn is_encrypted(value: &str) -> bool {
    value.starts_with(PREFIX)
}

fn parse_encoded_key(raw: &str) -> Result<[u8; KEY_BYTES]> {
    let trimmed = raw.trim();
    if trimmed.len() == KEY_BYTES * 2 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        let mut out = [0u8; KEY_BYTES];
        for i in 0..KEY_BYTES {
            out[i] = u8::from_str_radix(&trimmed[i * 2..i * 2 + 2], 16)
                .map_err(|_| anyhow!("RMAT_MASTER_KEY 十六进制格式无效"))?;
        }
        return Ok(out);
    }
    let bytes = STANDARD_NO_PAD
        .decode(trimmed)
        .or_else(|_| base64::engine::general_purpose::STANDARD.decode(trimmed))
        .map_err(|_| anyhow!("RMAT_MASTER_KEY 必须是 32 字节 base64 或 64 位十六进制"))?;
    if bytes.len() != KEY_BYTES {
        bail!("主密钥长度错误：需要 32 字节，实际 {} 字节", bytes.len());
    }
    let mut out = [0u8; KEY_BYTES];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn generate_key() -> Result<[u8; KEY_BYTES]> {
    let mut key = [0u8; KEY_BYTES];
    SystemRandom::new().fill(&mut key).map_err(|_| anyhow!("生成随机主密钥失败"))?;
    Ok(key)
}

fn command_stdin(program: &str, args: &[&str], input: &[u8]) -> Option<Vec<u8>> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }
    let output = child.wait_with_output().ok()?;
    if output.status.success() { Some(output.stdout) } else { None }
}

fn keyring_lookup_or_create() -> Option<[u8; KEY_BYTES]> {
    let lookup_args = ["lookup", "service", "rmat", "account", "master-key-v1"];
    if let Some(out) = command_stdin("secret-tool", &lookup_args, b"") {
        let text = String::from_utf8_lossy(&out).trim().to_string();
        if !text.is_empty()
            && let Ok(key) = parse_encoded_key(&text)
        {
            return Some(key);
        }
    }
    let key = generate_key().ok()?;
    let encoded = STANDARD_NO_PAD.encode(key);
    let store_args =
        ["store", "--label=RMAT master encryption key", "service", "rmat", "account", "master-key-v1"];
    command_stdin("secret-tool", &store_args, encoded.as_bytes())?;
    let verify = command_stdin("secret-tool", &lookup_args, b"")?;
    let text = String::from_utf8_lossy(&verify).trim().to_string();
    parse_encoded_key(&text).ok().filter(|k| k == &key)
}

fn systemd_creds_path(config_dir: &Path) -> PathBuf {
    config_dir.join("master.key.cred")
}

fn key_from_systemd_creds(config_dir: &Path) -> Option<[u8; KEY_BYTES]> {
    let _ = std::fs::create_dir_all(config_dir);
    let cred = systemd_creds_path(config_dir);
    if cred.is_file() {
        let cred_str = cred.to_str()?.to_string();
        let out =
            command_stdin("systemd-creds", &["decrypt", "--name=rmat-master-key", &cred_str, "-"], b"")?;
        let text = String::from_utf8_lossy(&out).trim().to_string();
        return parse_encoded_key(&text).ok();
    }
    let key = generate_key().ok()?;
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let plain = config_dir.join(format!(".master-key-{nonce}.tmp"));
    let _ = std::fs::write(&plain, STANDARD_NO_PAD.encode(key).as_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o600));
    }
    let plain_str = plain.to_str()?.to_string();
    let cred_str = cred.to_str()?.to_string();
    let enc_ok = Command::new("systemd-creds")
        .args(["encrypt", "--with-key=host+tpm2", "--name=rmat-master-key", &plain_str, &cred_str])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let _ = std::fs::remove_file(&plain);
    if !enc_ok {
        let _ = std::fs::remove_file(&cred);
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&cred, std::fs::Permissions::from_mode(0o600));
    }
    Some(key)
}

fn keyfile_path(config_dir: &Path) -> PathBuf {
    config_dir.join("master.key")
}

fn key_from_file(config_dir: &Path) -> Result<[u8; KEY_BYTES]> {
    std::fs::create_dir_all(config_dir)
        .with_context(|| format!("创建密钥目录失败：{}", config_dir.display()))?;
    let path = keyfile_path(config_dir);
    if path.is_file() {
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("读取主密钥文件失败：{}", path.display()))?;
        return parse_encoded_key(&text);
    }
    let key = generate_key()?;
    let encoded = STANDARD_NO_PAD.encode(key);
    let tmp = config_dir.join(format!(".master-key-{}.tmp", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, encoded.as_bytes()).context("写入主密钥临时文件失败")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
            .context("设置主密钥文件权限失败")?;
    }
    std::fs::rename(&tmp, &path).context("保存主密钥文件失败")?;
    Ok(key)
}

fn resolve_key(config_dir: &Path) -> Result<[u8; KEY_BYTES]> {
    if let Ok(raw) = std::env::var("RMAT_MASTER_KEY")
        && !raw.trim().is_empty()
    {
        return parse_encoded_key(&raw);
    }
    let mut guard = cache().lock().map_err(|_| anyhow!("主密钥缓存锁已损坏"))?;
    if let Some(key) = guard.get("system:keyring") {
        return Ok(*key);
    }
    if let Some(key) = keyring_lookup_or_create() {
        guard.insert("system:keyring".to_string(), key);
        return Ok(key);
    }
    let dir_key = format!("dir:{}", config_dir.display());
    if let Some(key) = guard.get(&dir_key) {
        return Ok(*key);
    }
    if let Some(key) = key_from_systemd_creds(config_dir) {
        guard.insert(dir_key, key);
        return Ok(key);
    }
    let key = key_from_file(config_dir)?;
    guard.insert(dir_key, key);
    Ok(key)
}

/// 加密单个秘密字段（配置/凭据文件路径用于定位密钥目录）。
pub fn encrypt_for_file(path: &Path, plaintext: &str) -> Result<String> {
    if plaintext.is_empty() || is_encrypted(plaintext) {
        return Ok(plaintext.to_string());
    }
    let config_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let key = resolve_key(config_dir)?;
    encrypt_with_key(&key, plaintext)
}

/// 解密单个字段；非加密旧明文原样返回（供自动迁移）。
pub fn decrypt_for_file(path: &Path, value: &str) -> Result<String> {
    if !is_encrypted(value) {
        return Ok(value.to_string());
    }
    let config_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let key = resolve_key(config_dir)?;
    decrypt_with_key(&key, value)
}

fn encrypt_with_key(key: &[u8; KEY_BYTES], plaintext: &str) -> Result<String> {
    let unbound = UnboundKey::new(&AES_256_GCM, key).map_err(|_| anyhow!("初始化 AES-256-GCM 失败"))?;
    let key = LessSafeKey::new(unbound);
    let mut nonce_bytes = [0u8; NONCE_BYTES];
    SystemRandom::new().fill(&mut nonce_bytes).map_err(|_| anyhow!("生成随机 nonce 失败"))?;
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let mut in_out = plaintext.as_bytes().to_vec();
    let tag = key
        .seal_in_place_separate_tag(nonce, Aad::from(AAD), &mut in_out)
        .map_err(|_| anyhow!("AES-256-GCM 加密失败"))?;
    let mut payload = Vec::with_capacity(NONCE_BYTES + in_out.len() + tag.as_ref().len());
    payload.extend_from_slice(&nonce_bytes);
    payload.extend_from_slice(&in_out);
    payload.extend_from_slice(tag.as_ref());
    Ok(format!("{PREFIX}{}", STANDARD_NO_PAD.encode(payload)))
}

fn decrypt_with_key(key: &[u8; KEY_BYTES], value: &str) -> Result<String> {
    let encoded = value.strip_prefix(PREFIX).ok_or_else(|| anyhow!("不支持的密文格式"))?;
    let payload = STANDARD_NO_PAD
        .decode(encoded)
        .or_else(|_| base64::engine::general_purpose::STANDARD.decode(encoded))
        .map_err(|_| anyhow!("密文 base64 解码失败"))?;
    if payload.len() < NONCE_BYTES + 16 {
        bail!("密文长度不足");
    }
    let (nonce_bytes, rest) = payload.split_at(NONCE_BYTES);
    let mut nonce_arr = [0u8; NONCE_BYTES];
    nonce_arr.copy_from_slice(nonce_bytes);
    let nonce = Nonce::assume_unique_for_key(nonce_arr);
    let unbound = UnboundKey::new(&AES_256_GCM, key).map_err(|_| anyhow!("初始化 AES-256-GCM 失败"))?;
    let key = LessSafeKey::new(unbound);
    let mut in_out = rest.to_vec();
    let plain = key
        .open_in_place(nonce, Aad::from(AAD), &mut in_out)
        .map_err(|_| anyhow!("密文解密或完整性校验失败（密钥不匹配或文件被篡改）"))?;
    String::from_utf8(plain.to_vec()).map_err(|_| anyhow!("解密结果不是有效 UTF-8"))
}

/// 工具函数：是否存在加密字段前缀。
pub fn contains_ciphertext(text: &str) -> bool {
    text.contains(PREFIX)
}

/// 描述当前主密钥托管方式（供文档/诊断使用）。
pub fn key_backend_hint() -> &'static str {
    if std::env::var("RMAT_MASTER_KEY").map(|v| !v.trim().is_empty()).unwrap_or(false) {
        "env:RMAT_MASTER_KEY"
    } else if command_exists("secret-tool") {
        "secret-service"
    } else if command_exists("systemd-creds") {
        "systemd-creds"
    } else {
        "keyfile"
    }
}

fn command_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(name).is_file()))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir() -> PathBuf {
        let root = std::env::temp_dir().join(format!("rmat-secret-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn aes_gcm_roundtrip_and_tamper_rejection() {
        let key = generate_key().unwrap();
        let cipher = encrypt_with_key(&key, "sk-super-secret-token").unwrap();
        assert!(is_encrypted(&cipher));
        assert!(!cipher.contains("sk-super-secret-token"));
        assert_eq!(decrypt_with_key(&key, &cipher).unwrap(), "sk-super-secret-token");
        let cipher2 = encrypt_with_key(&key, "sk-super-secret-token").unwrap();
        assert_ne!(cipher, cipher2);
        let mut tampered: Vec<char> = cipher.chars().collect();
        let idx = tampered.len() - 1;
        tampered[idx] = if tampered[idx] == 'A' { 'B' } else { 'A' };
        let tampered: String = tampered.into_iter().collect();
        assert!(decrypt_with_key(&key, &tampered).is_err());
        let other = generate_key().unwrap();
        assert!(decrypt_with_key(&other, &cipher).is_err());
    }

    #[test]
    fn encrypt_decrypt_file_roundtrip_and_plaintext_passthrough() {
        let dir = test_dir();
        let file = dir.join("config.toml");
        let cipher = encrypt_for_file(&file, "https://api.example.com/v1").unwrap();
        assert!(is_encrypted(&cipher));
        assert!(!cipher.contains("api.example.com"));
        assert_eq!(decrypt_for_file(&file, &cipher).unwrap(), "https://api.example.com/v1");
        assert_eq!(decrypt_for_file(&file, "legacy-plain").unwrap(), "legacy-plain");
        assert!(contains_ciphertext(&cipher));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
