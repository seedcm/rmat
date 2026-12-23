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
    /// CPU 温度（摄氏度，来自 hwmon/thermal_zone）。
    pub cpu_temp_c: Option<f32>,
    /// 硬盘温度（摄氏度，取检测到的 NVMe/drivetemp 等磁盘传感器的最高值）。
    pub disk_temp_c: Option<f32>,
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
            || self.cpu_temp_c.is_some()
            || self.disk_temp_c.is_some()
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

    // CPU 与硬盘温度：优先 hwmon（coretemp/k10temp/nvme/drivetemp），缺失时回退 thermal_zone。
    let hwmon = read_hwmon_sensors();
    m.cpu_temp_c = pick_cpu_temp(&hwmon);
    m.disk_temp_c = pick_disk_temp(&hwmon);
    if m.cpu_temp_c.is_none() || m.disk_temp_c.is_none() {
        let zones = read_thermal_zones();
        if m.cpu_temp_c.is_none() {
            m.cpu_temp_c = pick_cpu_thermal_zone(&zones);
        }
        if m.disk_temp_c.is_none() {
            m.disk_temp_c = pick_disk_thermal_zone(&zones);
        }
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

/// 温度传感器来源类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensorKind {
    Cpu,
    Disk,
    Other,
}

/// 一条 hwmon 温度读数。
#[derive(Debug, Clone, PartialEq)]
pub struct HwmonSensor {
    pub name: String,
    pub index: u32,
    pub label: Option<String>,
    pub temp_c: f32,
}

/// 解析 sysfs 的毫摄氏度温度文件内容（过滤明显无效值）。
pub fn parse_temp_input(raw: &str) -> Option<f32> {
    let millis: f64 = raw.trim().parse().ok()?;
    let c = millis / 1000.0;
    if c.is_finite() && c > 0.0 && c < 150.0 { Some(c as f32) } else { None }
}

/// 按 hwmon 名称归类：CPU 封装/核心传感器与磁盘传感器。
pub fn classify_hwmon_name(name: &str) -> SensorKind {
    let n = name.trim().to_ascii_lowercase();
    if n.contains("nvme") || n.contains("drivetemp") || n.contains("ssd") || n.contains("disk") {
        return SensorKind::Disk;
    }
    if n.contains("k10temp")
        || n.contains("zenpower")
        || n.contains("coretemp")
        || n.contains("cpu_thermal")
        || n.contains("cpu-thermal")
        || n.contains("soc_thermal")
        || n.contains("soc-thermal")
        || n.contains("x86_pkg_temp")
        || n == "cpu"
    {
        return SensorKind::Cpu;
    }
    SensorKind::Other
}

/// 从 hwmon 传感器中选出 CPU 温度：
/// 优先 CPU 传感器里带 Package / Tctl / Tdie / Tccd / CPU / SoC 标签的读数，否则取所有 CPU 温度的最大值。
pub fn pick_cpu_temp(sensors: &[HwmonSensor]) -> Option<f32> {
    let cpu: Vec<&HwmonSensor> =
        sensors.iter().filter(|s| classify_hwmon_name(&s.name) == SensorKind::Cpu).collect();
    if cpu.is_empty() {
        return None;
    }
    let preferred: Vec<f32> = cpu
        .iter()
        .filter(|s| {
            let label = s.label.as_deref().unwrap_or("").to_ascii_lowercase();
            ["package", "tctl", "tdie", "tccd", "cpu", "soc"].iter().any(|k| label.contains(k))
        })
        .map(|s| s.temp_c)
        .collect();
    let values: Vec<f32> =
        if preferred.is_empty() { cpu.iter().map(|s| s.temp_c).collect() } else { preferred };
    values.into_iter().reduce(f32::max)
}

/// 从 hwmon 传感器中选出硬盘温度：
/// 优先每个磁盘的 Composite 标签（NVMe）或 temp1 无标签读数（drivetemp），多个磁盘取最高值。
pub fn pick_disk_temp(sensors: &[HwmonSensor]) -> Option<f32> {
    let disk: Vec<&HwmonSensor> =
        sensors.iter().filter(|s| classify_hwmon_name(&s.name) == SensorKind::Disk).collect();
    if disk.is_empty() {
        return None;
    }
    let preferred: Vec<f32> = disk
        .iter()
        .filter(|s| {
            let label = s.label.as_deref().unwrap_or("").to_ascii_lowercase();
            label.contains("composite") || (label.is_empty() && s.index == 1)
        })
        .map(|s| s.temp_c)
        .collect();
    let values: Vec<f32> =
        if preferred.is_empty() { disk.iter().map(|s| s.temp_c).collect() } else { preferred };
    values.into_iter().reduce(f32::max)
}

/// 从 thermal_zone 列表（类型, 摄氏度）选出 CPU 温度回退：x86_pkg_temp 优先，其次含 cpu/soc/package/tcpu，最后 acpitz。
pub fn pick_cpu_thermal_zone(zones: &[(String, f32)]) -> Option<f32> {
    fn pick(zones: &[(String, f32)], predicate: impl Fn(&str) -> bool) -> Option<f32> {
        zones
            .iter()
            .filter(|(kind, temp)| *temp > 0.0 && *temp < 150.0 && predicate(&kind.to_ascii_lowercase()))
            .map(|(_, temp)| *temp)
            .reduce(f32::max)
    }
    pick(zones, |k| k.contains("x86_pkg_temp"))
        .or_else(|| pick(zones, |k| k.contains("cpu") || k.contains("soc") || k.contains("package")))
        .or_else(|| pick(zones, |k| k == "acpitz"))
}

/// thermal_zone 中的磁盘温度回退（少数平台会暴露 nvme/disk 类型温区）。
pub fn pick_disk_thermal_zone(zones: &[(String, f32)]) -> Option<f32> {
    zones
        .iter()
        .filter(|(kind, temp)| {
            let k = kind.to_ascii_lowercase();
            *temp > 0.0 && *temp < 150.0 && (k.contains("nvme") || k.contains("disk") || k.contains("ssd"))
        })
        .map(|(_, temp)| *temp)
        .reduce(f32::max)
}

/// 读取 /sys/class/hwmon 下所有有效温度传感器。
pub fn read_hwmon_sensors() -> Vec<HwmonSensor> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir("/sys/class/hwmon") else { return out };
    for entry in entries.flatten() {
        let dir = entry.path();
        let name = match std::fs::read_to_string(dir.join("name")) {
            Ok(s) => s.trim().to_string(),
            Err(_) => continue,
        };
        if name.is_empty() {
            continue;
        }
        let Ok(files) = std::fs::read_dir(&dir) else { continue };
        for file in files.flatten() {
            let file_name = file.file_name();
            let Some(fname) = file_name.to_str() else { continue };
            let Some(stem) = fname.strip_suffix("_input") else { continue };
            let Some(num) = stem.strip_prefix("temp") else { continue };
            let Ok(index) = num.parse::<u32>() else { continue };
            let Ok(raw) = std::fs::read_to_string(file.path()) else { continue };
            let Some(temp_c) = parse_temp_input(&raw) else { continue };
            let label = std::fs::read_to_string(dir.join(format!("temp{index}_label")))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            out.push(HwmonSensor { name: name.clone(), index, label, temp_c });
        }
    }
    out
}

/// 读取 /sys/class/thermal 下所有有效温区（类型, 摄氏度）。
pub fn read_thermal_zones() -> Vec<(String, f32)> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir("/sys/class/thermal") else { return out };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !entry.file_name().to_string_lossy().starts_with("thermal_zone") {
            continue;
        }
        let Ok(kind) = std::fs::read_to_string(dir.join("type")) else { continue };
        let Ok(raw) = std::fs::read_to_string(dir.join("temp")) else { continue };
        if let Some(temp) = parse_temp_input(&raw) {
            out.push((kind.trim().to_string(), temp));
        }
    }
    out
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
    fn parses_and_classifies_temperature_sensors() {
        assert_eq!(parse_temp_input("53000\n"), Some(53.0));
        assert_eq!(parse_temp_input("27800"), Some(27.8));
        assert_eq!(parse_temp_input("0"), None);
        assert_eq!(parse_temp_input("-5000"), None);
        assert_eq!(parse_temp_input("200000"), None);
        assert_eq!(parse_temp_input("bad"), None);
        assert_eq!(classify_hwmon_name("coretemp"), SensorKind::Cpu);
        assert_eq!(classify_hwmon_name("k10temp"), SensorKind::Cpu);
        assert_eq!(classify_hwmon_name("cpu_thermal"), SensorKind::Cpu);
        assert_eq!(classify_hwmon_name("nvme"), SensorKind::Disk);
        assert_eq!(classify_hwmon_name("drivetemp"), SensorKind::Disk);
        assert_eq!(classify_hwmon_name("acpitz"), SensorKind::Other);
        assert_eq!(classify_hwmon_name("iwlwifi_1"), SensorKind::Other);
    }

    #[test]
    fn picks_cpu_and_disk_temperatures() {
        let s = |name: &str, index: u32, label: Option<&str>, temp: f32| HwmonSensor {
            name: name.to_string(),
            index,
            label: label.map(ToString::to_string),
            temp_c: temp,
        };
        let cpu = vec![
            s("coretemp", 1, Some("Package id 0"), 53.0),
            s("coretemp", 2, Some("Core 0"), 50.0),
            s("coretemp", 3, Some("Core 1"), 66.0),
            s("acpitz", 1, None, 90.0),
        ];
        assert_eq!(pick_cpu_temp(&cpu), Some(53.0));
        let amd = vec![s("k10temp", 1, Some("Tctl"), 64.5), s("k10temp", 3, Some("Tccd1"), 61.0)];
        assert_eq!(pick_cpu_temp(&amd), Some(64.5));
        let unlabeled = vec![s("cpu_thermal", 1, None, 42.0), s("cpu_thermal", 2, None, 46.0)];
        assert_eq!(pick_cpu_temp(&unlabeled), Some(46.0));
        assert_eq!(pick_cpu_temp(&[]), None);

        let disks = vec![
            s("nvme", 1, Some("Composite"), 38.85),
            s("nvme", 2, Some("Sensor 1"), 38.85),
            s("nvme", 3, Some("Sensor 2"), 36.85),
            s("nvme", 1, Some("Composite"), 22.85),
            s("nvme", 2, Some("Sensor 1"), 50.0),
        ];
        assert!((pick_disk_temp(&disks).unwrap() - 38.85).abs() < 0.01);
        let drivetemp = vec![s("drivetemp", 1, None, 35.0), s("drivetemp", 2, None, 40.0)];
        assert_eq!(pick_disk_temp(&drivetemp), Some(35.0));
        assert_eq!(pick_disk_temp(&cpu), None);

        let zones = vec![
            ("acpitz".to_string(), 27.8),
            ("iwlwifi_1".to_string(), 44.0),
            ("TCPU".to_string(), 52.0),
            ("x86_pkg_temp".to_string(), 53.0),
        ];
        assert_eq!(pick_cpu_thermal_zone(&zones), Some(53.0));
        assert_eq!(pick_cpu_thermal_zone(&[("acpitz".to_string(), 27.8)]), Some(27.8));
        assert_eq!(pick_cpu_thermal_zone(&[("iwlwifi_1".to_string(), 44.0)]), None);
        assert_eq!(
            pick_disk_thermal_zone(&[("nvme".to_string(), 41.0), ("acpitz".to_string(), 60.0)]),
            Some(41.0)
        );
    }

    #[test]
    fn formats_gib_humanly() {
        assert_eq!(format_gib(512.0), "512G");
        assert_eq!(format_gib(32.5), "32.5G");
        assert_eq!(format_gib(2048.0), "2.0T");
    }
}
