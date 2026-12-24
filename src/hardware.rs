//! 本机硬件探测与模型参数自动推荐。
//!
//! 启动时读取 CPU / 内存（`/proc/meminfo`）与 NVIDIA GPU（`nvidia-smi`）。
//! 推荐值只决定 RMAT 发送给模型的采样与上下文预算参数，不修改 Strata 自身的启动配置。

use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tokio::time::timeout;

use crate::config::ModelParams;

#[derive(Debug, Clone, Default)]
pub struct HardwareInfo {
    pub cpu_model: String,
    pub cpu_cores: usize,
    pub ram_total_gib: f64,
    pub ram_available_gib: f64,
    pub gpu_name: Option<String>,
    pub vram_total_mib: Option<u64>,
    pub vram_free_mib: Option<u64>,
    pub source: String,
}

impl HardwareInfo {
    pub fn has_gpu(&self) -> bool {
        self.gpu_name.is_some() && self.vram_total_mib.unwrap_or(0) > 0
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.cpu_cores > 0 {
            parts.push(format!("{} 线程", self.cpu_cores));
        }
        if self.ram_total_gib > 0.0 {
            parts.push(format!("内存 {:.1} GiB", self.ram_total_gib));
        }
        if let Some(gpu) = &self.gpu_name {
            match self.vram_total_mib {
                Some(mib) if mib > 0 => parts.push(format!("{gpu} · 显存 {:.1} GiB", mib as f64 / 1024.0)),
                _ => parts.push(gpu.clone()),
            }
        } else {
            parts.push("未检测到 NVIDIA GPU（使用 CPU/内存档位）".to_string());
        }
        if parts.is_empty() { "硬件信息不可用".to_string() } else { parts.join(" · ") }
    }
}

/// 异步探测硬件（阻塞操作放在 spawn_blocking 中）。
pub async fn detect() -> HardwareInfo {
    tokio::task::spawn_blocking(detect_blocking).await.unwrap_or_default()
}

pub fn detect_blocking() -> HardwareInfo {
    let mut info = HardwareInfo {
        cpu_cores: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        cpu_model: read_cpu_model().unwrap_or_default(),
        ..Default::default()
    };

    if let Some((total, avail)) = read_meminfo_gib() {
        info.ram_total_gib = total;
        info.ram_available_gib = avail;
    }

    if let Some(gpu) = detect_nvidia_gpu() {
        info.gpu_name = Some(gpu.0);
        info.vram_total_mib = Some(gpu.1);
        info.vram_free_mib = Some(gpu.2);
    }
    let mut sources = Vec::new();
    if info.ram_total_gib > 0.0 {
        sources.push("/proc/meminfo");
    }
    if info.gpu_name.is_some() {
        sources.push("nvidia-smi");
    }
    info.source = if sources.is_empty() { "fallback".to_string() } else { sources.join(" + ") };
    info
}

fn read_cpu_model() -> Option<String> {
    let text = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("model name")
            && let Some((_, value)) = rest.split_once(':')
        {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn read_meminfo_gib() -> Option<(f64, f64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    parse_meminfo(&text)
}

pub fn parse_meminfo(text: &str) -> Option<(f64, f64)> {
    let mut total_kb: Option<f64> = None;
    let mut avail_kb: Option<f64> = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let key = parts.next()?;
        let value: f64 = parts.next()?.parse().ok()?;
        match key {
            "MemTotal:" => total_kb = Some(value),
            "MemAvailable:" => avail_kb = Some(value),
            _ => {}
        }
    }
    let total = total_kb?;
    let avail = avail_kb.unwrap_or(total);
    Some((total / 1024.0 / 1024.0, avail / 1024.0 / 1024.0))
}

fn detect_nvidia_gpu() -> Option<(String, u64, u64)> {
    let mut cmd = std::process::Command::new("nvidia-smi");
    cmd.args(["--query-gpu=name,memory.total,memory.free", "--format=csv,noheader,nounits"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // std::process::Command 没有内建超时；nvidia-smi 通常 < 300ms。用线程外超时保护整体探测。
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_nvidia_smi(&text)
}

pub fn parse_nvidia_smi(text: &str) -> Option<(String, u64, u64)> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let mut parts = line.split(',').map(str::trim);
    let name = parts.next()?.to_string();
    let total = parts.next()?.parse::<f64>().ok()?.round() as u64;
    let free = parts.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(total as f64).round() as u64;
    if name.is_empty() || total == 0 {
        return None;
    }
    Some((name, total, free))
}

/// 根据硬件给出推荐的模型参数。
pub fn recommended_params(hw: &HardwareInfo) -> ModelParams {
    let vram = hw.vram_total_mib.unwrap_or(0);
    let ram = hw.ram_total_gib;
    let (context_budget, max_tokens) = if vram >= 16_000 {
        (32_768u32, 4_096u32)
    } else if vram >= 7_500 {
        (16_384, 2_048)
    } else if vram >= 6_000 {
        (12_288, 2_048)
    } else if vram >= 4_000 {
        (8_192, 1_536)
    } else if vram > 0 {
        (4_096, 1_024)
    } else if ram >= 64.0 {
        (16_384, 2_048)
    } else if ram >= 32.0 {
        (8_192, 1_536)
    } else if ram >= 16.0 {
        (4_096, 1_024)
    } else {
        (2_048, 512)
    };
    ModelParams {
        auto: true,
        temperature: 0.7,
        top_p: 0.9,
        top_k: 40,
        max_tokens,
        context_budget,
        reasoning_effort: "auto".to_string(),
        reasoning_budget: 0,
    }
}

/// 解释推荐档位（用于参数弹层与 toast）。
pub fn recommendation_reason(hw: &HardwareInfo) -> String {
    let rec = recommended_params(hw);
    let tier = if let Some(total) = hw.vram_total_mib.filter(|v| *v > 0) {
        format!("显存 {:.1} GiB", total as f64 / 1024.0)
    } else if hw.ram_total_gib > 0.0 {
        format!("内存 {:.1} GiB（无 NVIDIA GPU）", hw.ram_total_gib)
    } else {
        "默认档位".to_string()
    };
    format!(
        "{tier} → 上下文预算 {}、最大输出 {} tokens、温度 {:.2}、top_p {:.2}、top_k {}",
        rec.context_budget, rec.max_tokens, rec.temperature, rec.top_p, rec.top_k
    )
}

/// 合并策略：硬件探测不到 GPU 时，可回退到 Strata /v1/status 报告的 GPU 信息。
pub fn merge_strata_gpu(
    hw: &HardwareInfo,
    gpu: Option<&str>,
    total_mib: Option<f64>,
    used_mib: Option<f64>,
) -> HardwareInfo {
    let mut merged = hw.clone();
    if merged.gpu_name.is_none()
        && let Some(name) = gpu.filter(|g| !g.trim().is_empty())
    {
        merged.gpu_name = Some(name.to_string());
        if let Some(total) = total_mib.filter(|v| *v > 0.0) {
            merged.vram_total_mib = Some(total.round() as u64);
        }
        if let (Some(total), Some(used)) = (total_mib, used_mib) {
            merged.vram_free_mib = Some((total - used).max(0.0).round() as u64);
        }
        if !merged.source.contains("strata") {
            merged.source.push_str(" + strata");
        }
    }
    merged
}

/// 估算文本 token 数：CJK/非 ASCII 字符约 1 token，ASCII 约 4 字符 1 token。
pub fn estimate_tokens(text: &str) -> usize {
    let mut ascii = 0usize;
    let mut wide = 0usize;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii += 1;
        } else {
            wide += 1;
        }
    }
    wide + ascii.div_ceil(4)
}

/// 检查 nvidia-smi 是否能在限定时间内完成（供测试/诊断使用）。
pub async fn nvidia_smi_available() -> bool {
    let fut = Command::new("nvidia-smi")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    matches!(timeout(Duration::from_secs(2), fut).await, Ok(Ok(status)) if status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_meminfo_and_nvidia_smi() {
        let mem = "MemTotal:       32768 kB\nMemFree:        1000 kB\nMemAvailable:   16384 kB\n";
        let (total, avail) = parse_meminfo(mem).unwrap();
        assert!((total - 0.03125).abs() < 0.001);
        assert!((avail - 0.015625).abs() < 0.001);
        let gpu = parse_nvidia_smi("NVIDIA GeForce RTX 4060 Laptop GPU, 8188, 613\n").unwrap();
        assert_eq!(gpu.0, "NVIDIA GeForce RTX 4060 Laptop GPU");
        assert_eq!(gpu.1, 8188);
        assert_eq!(gpu.2, 613);
        assert!(parse_nvidia_smi("").is_none());
    }

    #[test]
    fn recommendation_scales_with_vram_and_ram() {
        let big = HardwareInfo { vram_total_mib: Some(24_576), ram_total_gib: 64.0, ..Default::default() };
        let r = recommended_params(&big);
        assert_eq!(r.context_budget, 32_768);
        assert_eq!(r.max_tokens, 4_096);
        assert!(r.auto);

        let mid = HardwareInfo { vram_total_mib: Some(8_188), ram_total_gib: 30.8, ..Default::default() };
        let r = recommended_params(&mid);
        assert_eq!(r.context_budget, 16_384);
        assert_eq!(r.max_tokens, 2_048);

        let cpu_only = HardwareInfo { ram_total_gib: 16.0, ..Default::default() };
        let r = recommended_params(&cpu_only);
        assert_eq!(r.context_budget, 4_096);
        assert_eq!(r.max_tokens, 1_024);

        let reason = recommendation_reason(&mid);
        assert!(reason.contains("16,384") || reason.contains("16384"));
    }

    #[test]
    fn merges_strata_gpu_when_local_detection_missing() {
        let hw = HardwareInfo { ram_total_gib: 16.0, ..Default::default() };
        let merged = merge_strata_gpu(&hw, Some("AMD Radeon"), Some(16_384.0), Some(1_024.0));
        assert_eq!(merged.gpu_name.as_deref(), Some("AMD Radeon"));
        assert_eq!(merged.vram_total_mib, Some(16_384));
        assert_eq!(merged.vram_free_mib, Some(15_360));
        assert_eq!(recommended_params(&merged).context_budget, 32_768);
    }

    #[test]
    fn estimates_tokens_for_cjk_and_ascii() {
        assert_eq!(estimate_tokens("hello world"), 3);
        assert_eq!(estimate_tokens("你好世界"), 4);
        assert_eq!(estimate_tokens(""), 0);
    }
}
