//! 实时系统硬件使用率采样：CPU、内存、磁盘与 NVIDIA GPU（nvidia-smi）。

use std::time::Duration;

use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuTimes {
    /// 汇总后的 CPU 时间片总数。
    pub total: u64,
    /// 空闲（idle + iowait）时间片。
    pub idle: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SystemMetrics {
    pub cpu_usage_pct: Option<f32>,
    pub cpu_cores: usize,
    pub ram_used_gib: f64,
    pub ram_total_gib: f64,
    pub ram_usage_pct: Option<f32>,
    pub gpu_name: Option<String>,
    pub gpu_util_pct: Option<f32>,
    pub vram_used_mib: Option<u64>,
    pub vram_total_mib: Option<u64>,
    pub gpu_temp_c: Option<f32>,
    pub disk_label: String,
    pub disk_used_gib: f64,
    pub disk_total_gib: f64,
    pub disk_usage_pct: Option<f32>,
}

impl SystemMetrics {
    pub fn has_any(&self) -> bool {
        self.cpu_usage_pct.is_some()
            || self.ram_total_gib > 0.0
            || self.disk_total_gib > 0.0
            || self.gpu_util_pct.is_some()
            || self.vram_total_mib.is_some()
    }
}

/// 启动后台采样循环：每约 1 秒发送一次快照，直到接收端关闭或任务被中止。
pub fn spawn_monitor(tx: UnboundedSender<SystemMetrics>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut prev: Option<CpuTimes> = None;
        loop {
            let metrics = collect(&mut prev).await;
            if tx.send(metrics).is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1000)).await;
        }
    })
}

/// 采样一次。首次调用 CPU 使用率为 None（需要两次 /proc/stat 差分），后续为真实值。
pub async fn collect(prev_cpu: &mut Option<CpuTimes>) -> SystemMetrics {
    let mut m = SystemMetrics {
        cpu_cores: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        ..Default::default()
    };

    if let Some(now) = read_cpu_times() {
        if let Some(prev) = *prev_cpu {
            m.cpu_usage_pct = cpu_usage_pct(prev, now);
        }
        *prev_cpu = Some(now);
    }

    if let Some((used, total)) = read_memory_gib() {
        m.ram_used_gib = used;
        m.ram_total_gib = total;
        if total > 0.0 {
            m.ram_usage_pct = Some(((used / total) * 100.0).clamp(0.0, 100.0) as f32);
        }
    }

    if let Some((label, used, total)) = read_disk_gib() {
        m.disk_label = label;
        m.disk_used_gib = used;
        m.disk_total_gib = total;
        if total > 0.0 {
            m.disk_usage_pct = Some(((used / total) * 100.0).clamp(0.0, 100.0) as f32);
        }
    }

    if let Some(gpu) = read_gpu_metrics().await {
        m.gpu_name = gpu.name;
        m.gpu_util_pct = gpu.util_pct;
        m.vram_used_mib = gpu.vram_used_mib;
        m.vram_total_mib = gpu.vram_total_mib;
        m.gpu_temp_c = gpu.temp_c;
    }
    m
}

pub fn parse_cpu_times(line: &str) -> Option<CpuTimes> {
    let mut parts = line.split_whitespace();
    if parts.next()? != "cpu" {
        return None;
    }
    let values: Vec<u64> = parts.filter_map(|p| p.parse::<u64>().ok()).collect();
    if values.len() < 4 {
        return None;
    }
    let total: u64 = values.iter().sum();
    // user nice system idle iowait irq softirq steal guest guest_nice
    let idle = values.get(3).copied().unwrap_or(0) + values.get(4).copied().unwrap_or(0);
    Some(CpuTimes { total, idle })
}

pub fn cpu_usage_pct(prev: CpuTimes, now: CpuTimes) -> Option<f32> {
    let total_delta = now.total.checked_sub(prev.total)?;
    if total_delta == 0 {
        return None;
    }
    let idle_delta = now.idle.saturating_sub(prev.idle).min(total_delta);
    let busy = total_delta.saturating_sub(idle_delta);
    Some(((busy as f64 / total_delta as f64) * 100.0).clamp(0.0, 100.0) as f32)
}

pub fn read_cpu_times() -> Option<CpuTimes> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    parse_cpu_times(text.lines().next()?)
}

/// 返回 (used_gib, total_gib)。
pub fn parse_meminfo(text: &str) -> Option<(f64, f64)> {
    let mut total_kb = None;
    let mut avail_kb = None;
    let mut free_kb = None;
    let mut buffers_kb = 0u64;
    let mut cached_kb = 0u64;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let value = parts.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        match key {
            "MemTotal:" => total_kb = Some(value),
            "MemAvailable:" => avail_kb = Some(value),
            "MemFree:" => free_kb = Some(value),
            "Buffers:" => buffers_kb = value,
            "Cached:" => cached_kb = value,
            _ => {}
        }
    }
    let total = total_kb?;
    let avail = avail_kb.or_else(|| free_kb.map(|f| f + buffers_kb + cached_kb)).unwrap_or(0);
    let used = total.saturating_sub(avail);
    const GIB: f64 = 1024.0 * 1024.0;
    Some((used as f64 / GIB, total as f64 / GIB))
}

pub fn read_memory_gib() -> Option<(f64, f64)> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    parse_meminfo(&text)
}

#[derive(Debug, Clone, PartialEq)]
pub struct GpuSample {
    pub name: Option<String>,
    pub util_pct: Option<f32>,
    pub vram_used_mib: Option<u64>,
    pub vram_total_mib: Option<u64>,
    pub temp_c: Option<f32>,
}

/// 解析 `nvidia-smi --query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu --format=csv,noheader,nounits` 的一行输出。
pub fn parse_nvidia_smi_line(line: &str) -> Option<GpuSample> {
    let parts: Vec<&str> = line.split(',').map(str::trim).collect();
    if parts.len() < 5 {
        return None;
    }
    let n = parts.len();
    let numeric = &parts[n - 4..];
    let name = {
        let joined = parts[..n - 4].join(", ");
        let trimmed = joined.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    };
    let util_pct = numeric[0].parse::<f32>().ok().map(|v| v.clamp(0.0, 100.0));
    let vram_used_mib = numeric[1].parse::<u64>().ok();
    let vram_total_mib = numeric[2].parse::<u64>().ok();
    let temp_c = numeric[3].parse::<f32>().ok();
    if name.is_none() && util_pct.is_none() && vram_used_mib.is_none() && temp_c.is_none() {
        return None;
    }
    Some(GpuSample { name, util_pct, vram_used_mib, vram_total_mib, temp_c })
}

pub async fn read_gpu_metrics() -> Option<GpuSample> {
    let mut cmd = tokio::process::Command::new("nvidia-smi");
    cmd.args([
        "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu",
        "--format=csv,noheader,nounits",
    ])
    .stdin(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    let output = tokio::time::timeout(Duration::from_millis(1500), cmd.output()).await.ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines().find_map(parse_nvidia_smi_line)
}

#[cfg(unix)]
pub fn read_disk_gib() -> Option<(String, f64, f64)> {
    use std::ffi::CString;

    fn statvfs_for(path: &str) -> Option<(u64, u64, u64)> {
        let c = CString::new(path).ok()?;
        let mut buf: libc::statvfs = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::statvfs(c.as_ptr(), &mut buf) };
        if rc != 0 {
            return None;
        }
        let frsize = if buf.f_frsize > 0 { buf.f_frsize as u64 } else { buf.f_bsize as u64 };
        Some((buf.f_blocks as u64, buf.f_bfree as u64, frsize))
    }

    let home = std::env::var("HOME").ok().filter(|h| std::path::Path::new(h).exists());
    let (path, label) = match &home {
        Some(h) => (h.as_str(), "~"),
        None => ("/", "/"),
    };
    let (blocks, bfree, frsize) = statvfs_for(path).or_else(|| statvfs_for("/"))?;
    let total = blocks.saturating_mul(frsize);
    let free = bfree.saturating_mul(frsize);
    let used = total.saturating_sub(free);
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    Some((label.to_string(), used as f64 / GIB, total as f64 / GIB))
}

#[cfg(not(unix))]
pub fn read_disk_gib() -> Option<(String, f64, f64)> {
    None
}

pub fn format_gib(value: f64) -> String {
    if value >= 1024.0 {
        format!("{:.1}T", value / 1024.0)
    } else if value >= 100.0 {
        format!("{:.0}G", value)
    } else {
        format!("{:.1}G", value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_cpu_usage_from_ticks() {
        let prev = parse_cpu_times("cpu  100 0 100 800 0 0 0 0 0 0").unwrap();
        assert_eq!(prev.total, 1000);
        assert_eq!(prev.idle, 800);
        let now = parse_cpu_times("cpu  150 0 150 900 0 0 0 0 0 0").unwrap();
        let pct = cpu_usage_pct(prev, now).unwrap();
        // 总增量 200，空闲增量 100 → 忙 100 → 50%
        assert!((pct - 50.0).abs() < 0.01);
        assert_eq!(cpu_usage_pct(prev, prev), None);
        assert!(parse_cpu_times("intr 1 2 3").is_none());
        assert!(parse_cpu_times("cpu 1 2").is_none());
    }

    #[test]
    fn parses_meminfo_with_and_without_available() {
        let text = "MemTotal:       32768000 kB\nMemFree:         1000000 kB\nMemAvailable:   16384000 kB\nBuffers: 100 kB\nCached: 200 kB\n";
        let (used, total) = parse_meminfo(text).unwrap();
        assert_eq!(total, 31.25);
        assert_eq!(used, 15.625);
        let text2 = "MemTotal: 1048576 kB\nMemFree: 524288 kB\nBuffers: 262144 kB\nCached: 0 kB\n";
        let (used2, total2) = parse_meminfo(text2).unwrap();
        assert_eq!(total2, 1.0);
        assert_eq!(used2, 0.25);
        assert!(parse_meminfo("nothing").is_none());
    }

    #[test]
    fn parses_nvidia_smi_csv_line() {
        let sample = parse_nvidia_smi_line("NVIDIA GeForce RTX 4060 Laptop GPU, 23, 1200, 8188, 48").unwrap();
        assert_eq!(sample.name.as_deref(), Some("NVIDIA GeForce RTX 4060 Laptop GPU"));
        assert_eq!(sample.util_pct, Some(23.0));
        assert_eq!(sample.vram_used_mib, Some(1200));
        assert_eq!(sample.vram_total_mib, Some(8188));
        assert_eq!(sample.temp_c, Some(48.0));
        let na = parse_nvidia_smi_line("GPU, [N/A], [N/A], [N/A], [N/A]").unwrap();
        assert_eq!(na.name.as_deref(), Some("GPU"));
        assert!(na.util_pct.is_none());
        assert!(parse_nvidia_smi_line("bad").is_none());
    }

    #[test]
    fn formats_gib_humanly() {
        assert_eq!(format_gib(512.0), "512G");
        assert_eq!(format_gib(32.5), "32.5G");
        assert_eq!(format_gib(2048.0), "2.0T");
    }
}
