//! 输入框语音输入：系统/外接麦克风录音 + 系统配置的转写后端（Superwhisper / Whisper CLI / 自定义命令）。
//! Alt+← 开始/停止录音；录音期间定时生成 WAV 快照转写并实时写入输入框。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::Value;

use super::*;

pub struct VoiceState {
    pub recording: bool,
    pub processing: bool,
    pub backend_label: String,
    pub recorder_label: String,
    pub raw_path: PathBuf,
    pub work_dir: PathBuf,
    pub seq: u64,
    pub partial_inflight: bool,
    pub partial_text: String,
    pub join_prefix: String,
    pub last_partial: Instant,
    pub started_at: Instant,
    pub processing_started_at: Option<Instant>,
    pub key_release_mode: bool,
    pub last_error: Option<String>,
    child: Option<Child>,
}

impl VoiceState {
    pub fn new(paths: &Paths) -> Self {
        Self {
            recording: false,
            processing: false,
            backend_label: String::new(),
            recorder_label: String::new(),
            raw_path: PathBuf::new(),
            work_dir: paths.data_dir.join("voice"),
            seq: 0,
            partial_inflight: false,
            partial_text: String::new(),
            join_prefix: String::new(),
            last_partial: Instant::now(),
            started_at: Instant::now(),
            processing_started_at: None,
            key_release_mode: false,
            last_error: None,
            child: None,
        }
    }

    fn set_key_release_mode(&mut self, enabled: bool) {
        if self.key_release_mode == enabled {
            return;
        }
        use crossterm::event::{
            KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
        };
        use std::io::IsTerminal;
        if std::io::stdout().is_terminal() {
            if enabled {
                let _ = crossterm::execute!(
                    std::io::stdout(),
                    PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::REPORT_EVENT_TYPES)
                );
            } else {
                let _ = crossterm::execute!(std::io::stdout(), PopKeyboardEnhancementFlags);
            }
        }
        self.key_release_mode = enabled;
    }

    fn stop_recorder(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn cleanup_work_dir(&self) {
        if self.work_dir.exists() {
            let _ = std::fs::remove_dir_all(&self.work_dir);
        }
    }

    pub fn shutdown(&mut self) {
        self.set_key_release_mode(false);
        self.stop_recorder();
        self.recording = false;
        self.processing = false;
        self.processing_started_at = None;
        self.partial_inflight = false;
        self.cleanup_work_dir();
    }
}

impl Drop for VoiceState {
    fn drop(&mut self) {
        self.set_key_release_mode(false);
        self.stop_recorder();
        if !self.raw_path.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.raw_path);
        }
        self.cleanup_work_dir();
    }
}

fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0)).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

fn command_exists(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.contains('/') || trimmed.contains('\\') {
        return executable(Path::new(trimmed));
    }
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| executable(&dir.join(trimmed))))
        .unwrap_or(false)
}

fn shell_quote_arg(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

fn shell_command(script: &str) -> Command {
    #[cfg(windows)]
    {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(script);
        c
    }
    #[cfg(not(windows))]
    {
        let mut c = Command::new("sh");
        c.arg("-c").arg(script);
        c
    }
}

fn fill_template(template: &str, audio: &Path, cfg: &VoiceConfig) -> String {
    let audio_q = shell_quote_arg(&audio.to_string_lossy());
    let model_q = shell_quote_arg(&cfg.model);
    template
        .replace("{audio}", &audio_q)
        .replace("{output}", &audio_q)
        .replace("{language}", &cfg.language)
        .replace("{model}", &model_q)
        .replace("{sample_rate}", &cfg.sample_rate.to_string())
        .replace("{channels}", &cfg.channels.to_string())
}

struct Recorder {
    program: String,
    args: Vec<String>,
    shell: bool,
    label: String,
}

fn detect_recorder(cfg: &VoiceConfig, raw_path: &Path) -> Result<Recorder, String> {
    let rate = cfg.sample_rate.to_string();
    let channels = cfg.channels.to_string();
    let out = raw_path.to_string_lossy().to_string();
    if !cfg.record_command.trim().is_empty() {
        let script = fill_template(cfg.record_command.trim(), raw_path, cfg);
        return Ok(Recorder {
            program: shell_name(),
            args: vec![script],
            shell: true,
            label: "自定义录音命令".to_string(),
        });
    }
    let device = cfg.device.trim();
    if command_exists("arecord") {
        let mut args = vec![
            "-q".to_string(),
            "-f".to_string(),
            "S16_LE".to_string(),
            "-r".to_string(),
            rate,
            "-c".to_string(),
            channels,
            "-t".to_string(),
            "raw".to_string(),
        ];
        if !device.is_empty() {
            args.push("-D".to_string());
            args.push(device.to_string());
        }
        args.push(out);
        return Ok(Recorder {
            program: "arecord".to_string(),
            args,
            shell: false,
            label: "arecord".to_string(),
        });
    }
    if command_exists("pw-record") {
        let mut args = vec![
            "--format".to_string(),
            "s16".to_string(),
            "--rate".to_string(),
            rate,
            "--channels".to_string(),
            channels,
        ];
        if !device.is_empty() {
            args.push("--target".to_string());
            args.push(device.to_string());
        }
        args.push(out);
        return Ok(Recorder {
            program: "pw-record".to_string(),
            args,
            shell: false,
            label: "pw-record".to_string(),
        });
    }
    if command_exists("ffmpeg") {
        let input = if device.is_empty() { "default".to_string() } else { device.to_string() };
        let args = vec![
            "-hide_banner".to_string(),
            "-loglevel".to_string(),
            "error".to_string(),
            "-f".to_string(),
            "alsa".to_string(),
            "-i".to_string(),
            input,
            "-ar".to_string(),
            rate,
            "-ac".to_string(),
            channels,
            "-f".to_string(),
            "s16le".to_string(),
            "-y".to_string(),
            out,
        ];
        return Ok(Recorder {
            program: "ffmpeg".to_string(),
            args,
            shell: false,
            label: "ffmpeg".to_string(),
        });
    }
    Err("未找到可用的录音工具：请安装 arecord / pw-record / ffmpeg，或在 [voice].record_command 配置录音命令"
        .to_string())
}

fn shell_name() -> String {
    #[cfg(windows)]
    {
        "cmd".to_string()
    }
    #[cfg(not(windows))]
    {
        "sh".to_string()
    }
}

enum SttBackend {
    Superwhisper,
    WhisperCli { program: String },
    WhisperPython,
    Command(String),
}

fn detect_stt(cfg: &VoiceConfig) -> Result<(SttBackend, String), String> {
    let backend = cfg.backend.trim().to_ascii_lowercase();
    let custom = !cfg.command.trim().is_empty();
    match backend.as_str() {
        "superwhisper" => {
            if command_exists("superwhisper") {
                Ok((SttBackend::Superwhisper, "Superwhisper".to_string()))
            } else {
                Err("未找到 superwhisper CLI：请安装/启动 Superwhisper，或配置 [voice].command".to_string())
            }
        }
        "command" => {
            if custom {
                Ok((SttBackend::Command(cfg.command.clone()), "自定义转写命令".to_string()))
            } else {
                Err("已设置 [voice].backend = command，但 [voice].command 为空".to_string())
            }
        }
        "whisper" => detect_whisper(cfg),
        "" | "auto" => {
            if custom {
                Ok((SttBackend::Command(cfg.command.clone()), "自定义转写命令".to_string()))
            } else if command_exists("superwhisper") {
                Ok((SttBackend::Superwhisper, "Superwhisper".to_string()))
            } else {
                detect_whisper(cfg)
            }
        }
        other => Err(format!(
            "未知语音转写后端 [voice].backend = {other}（支持 auto / superwhisper / whisper / command）"
        )),
    }
}

fn detect_whisper(cfg: &VoiceConfig) -> Result<(SttBackend, String), String> {
    let model = cfg.model.trim();
    if model.is_empty() {
        return Err(
            "未找到可用的语音转写程序：可启动/安装 Superwhisper，或安装 whisper-cli/whisper 并在 [voice].model 配置模型路径，或配置 [voice].command"
                .to_string(),
        );
    }
    if command_exists("whisper-cli") {
        return Ok((
            SttBackend::WhisperCli { program: "whisper-cli".to_string() },
            "whisper-cli".to_string(),
        ));
    }
    if command_exists("whisper") {
        return Ok((SttBackend::WhisperPython, "whisper".to_string()));
    }
    if !cfg.command.trim().is_empty() {
        return Ok((SttBackend::Command(cfg.command.clone()), "自定义转写命令".to_string()));
    }
    Err("未找到 whisper-cli 或 whisper：请安装对应工具，或配置 [voice].command".to_string())
}

fn write_wav_from_raw(raw: &Path, wav: &Path, sample_rate: u32, channels: u16) -> Result<u64, String> {
    let data = std::fs::read(raw).map_err(|e| format!("读取录音文件失败：{e}"))?;
    let data_len = (data.len() & !1) as u32;
    let channels = channels.max(1);
    let bits = 16u16;
    let block_align = channels.saturating_mul(bits / 8);
    let byte_rate = sample_rate.saturating_mul(block_align as u32);
    let mut file = std::fs::File::create(wav).map_err(|e| format!("创建 WAV 失败：{e}"))?;
    let mut header = Vec::with_capacity(44);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&(36u32.saturating_add(data_len)).to_le_bytes());
    header.extend_from_slice(b"WAVE");
    header.extend_from_slice(b"fmt ");
    header.extend_from_slice(&16u32.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&channels.to_le_bytes());
    header.extend_from_slice(&sample_rate.to_le_bytes());
    header.extend_from_slice(&byte_rate.to_le_bytes());
    header.extend_from_slice(&block_align.to_le_bytes());
    header.extend_from_slice(&bits.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data_len.to_le_bytes());
    file.write_all(&header).map_err(|e| format!("写入 WAV 头失败：{e}"))?;
    file.write_all(&data[..data_len as usize]).map_err(|e| format!("写入 WAV 数据失败：{e}"))?;
    file.flush().map_err(|e| format!("刷新 WAV 失败：{e}"))?;
    Ok(data_len as u64)
}

async fn run_command_output(
    program: &str,
    args: &[String],
    shell_script: Option<&str>,
    timeout: Duration,
) -> Result<(bool, String, String), String> {
    let mut cmd = if let Some(script) = shell_script {
        let (shell, flag) = if cfg!(windows) {
            ("cmd".to_string(), "/C".to_string())
        } else {
            ("sh".to_string(), "-c".to_string())
        };
        let mut c = tokio::process::Command::new(shell);
        c.arg(flag).arg(script);
        c
    } else {
        let mut c = tokio::process::Command::new(program);
        c.args(args);
        c
    };
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    match tokio::time::timeout(timeout, cmd.output()).await {
        Err(_) => Err(format!("外部转写命令超时（{}s）：{program}", timeout.as_secs())),
        Ok(Err(err)) => Err(format!("启动外部转写命令失败（{program}）：{err}")),
        Ok(Ok(out)) => Ok((
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )),
    }
}

async fn superwhisper_load_models() -> Result<(), String> {
    let args = vec!["models".to_string(), "load".to_string()];
    let _ = run_command_output("superwhisper", &args, None, Duration::from_secs(35)).await?;
    Ok(())
}

async fn transcribe_superwhisper(wav: &Path, cfg: &VoiceConfig) -> Result<String, String> {
    let deadline = Duration::from_secs(cfg.timeout_secs.clamp(10, 300));
    let mut loaded_retry = false;
    loop {
        let args = vec!["transcribe".to_string(), wav.to_string_lossy().to_string()];
        let (queued, stdout, stderr) =
            run_command_output("superwhisper", &args, None, Duration::from_secs(12)).await?;
        let val: Value = serde_json::from_str(stdout.trim()).unwrap_or(Value::Null);
        if let Some(err) = val.get("error").and_then(Value::as_str) {
            if !loaded_retry
                && (err.contains("Not ready") || err.contains("unloaded") || err.contains("warming"))
            {
                superwhisper_load_models().await.ok();
                tokio::time::sleep(Duration::from_millis(500)).await;
                loaded_retry = true;
                continue;
            }
            return Err(format!("Superwhisper 转写失败：{err}"));
        }
        if let Some(text) = val.get("text").and_then(Value::as_str) {
            return Ok(text.trim().to_string());
        }
        let session_id = val.get("session_id").and_then(Value::as_i64);
        let Some(session_id) = session_id else {
            if !queued && !stderr.trim().is_empty() {
                return Err(format!("Superwhisper 转写失败：{}", stderr.trim()));
            }
            return Ok(stdout.trim().to_string());
        };
        let wait_deadline = Instant::now() + deadline;
        loop {
            if Instant::now() >= wait_deadline {
                return Err("Superwhisper 转写超时".to_string());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            let read_args = vec!["read".to_string()];
            let (_, read_out, _) =
                run_command_output("superwhisper", &read_args, None, Duration::from_secs(6)).await?;
            let read_val: Value = serde_json::from_str(read_out.trim()).unwrap_or(Value::Null);
            if read_val.is_null() {
                continue;
            }
            let sid = read_val.get("session_id").and_then(Value::as_i64);
            if sid.is_some() && sid != Some(session_id) {
                continue;
            }
            if let Some(err) = read_val.get("error").and_then(Value::as_str) {
                if !loaded_retry && (err.contains("Not ready") || err.contains("unloaded")) {
                    superwhisper_load_models().await.ok();
                    loaded_retry = true;
                    break;
                }
                return Err(format!("Superwhisper 转写失败：{err}"));
            }
            if let Some(text) = read_val.get("text").and_then(Value::as_str) {
                return Ok(text.trim().to_string());
            }
            if let Some(raw) = read_val.get("raw").and_then(Value::as_str) {
                return Ok(raw.trim().to_string());
            }
        }
    }
}

async fn transcribe_audio(wav: &Path, cfg: &VoiceConfig) -> Result<String, String> {
    let (backend, _label) = detect_stt(cfg)?;
    let timeout = Duration::from_secs(cfg.timeout_secs.clamp(10, 300));
    let language = if cfg.language.trim().is_empty() { "auto" } else { cfg.language.trim() };
    match backend {
        SttBackend::Superwhisper => transcribe_superwhisper(wav, cfg).await,
        SttBackend::WhisperCli { program } => {
            let args = vec![
                "-m".to_string(),
                cfg.model.trim().to_string(),
                "-f".to_string(),
                wav.to_string_lossy().to_string(),
                "-l".to_string(),
                language.to_string(),
                "-nt".to_string(),
            ];
            let (ok, stdout, stderr) = run_command_output(&program, &args, None, timeout).await?;
            if !ok {
                return Err(format!("{program} 转写失败：{}", stderr.trim()));
            }
            Ok(stdout.trim().to_string())
        }
        SttBackend::WhisperPython => {
            let out_dir = wav.parent().unwrap_or_else(|| Path::new("/tmp")).join("whisper-out");
            let _ = std::fs::create_dir_all(&out_dir);
            let args = vec![
                wav.to_string_lossy().to_string(),
                "--model".to_string(),
                cfg.model.trim().to_string(),
                "--language".to_string(),
                language.to_string(),
                "--output_format".to_string(),
                "txt".to_string(),
                "--output_dir".to_string(),
                out_dir.to_string_lossy().to_string(),
                "--fp16".to_string(),
                "False".to_string(),
            ];
            let (ok, stdout, stderr) = run_command_output("whisper", &args, None, timeout).await?;
            if !ok {
                return Err(format!("whisper 转写失败：{}", stderr.trim()));
            }
            let stem = wav.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let txt = out_dir.join(format!("{stem}.txt"));
            if let Ok(text) = std::fs::read_to_string(&txt) {
                return Ok(text.trim().to_string());
            }
            Ok(stdout.trim().to_string())
        }
        SttBackend::Command(template) => {
            let script = fill_template(&template, wav, cfg);
            let (ok, stdout, stderr) = run_command_output("sh", &[], Some(&script), timeout).await?;
            if !ok {
                return Err(format!("语音转写命令失败：{}", stderr.trim()));
            }
            Ok(stdout.trim().to_string())
        }
    }
}

impl App {
    /// Alt/方向键释放事件：按住 Alt+← 录音时松开 Alt（或 ←）立即结束采集并转写。
    pub(crate) fn handle_voice_key_release(&mut self, key: &KeyEvent) {
        if !self.voice.recording {
            return;
        }
        use crossterm::event::ModifierKeyCode;
        let stop =
            matches!(key.code, KeyCode::Modifier(ModifierKeyCode::LeftAlt | ModifierKeyCode::RightAlt))
                || key.modifiers.contains(KeyModifiers::ALT)
                || key.code == KeyCode::Left;
        if stop {
            self.stop_voice_recording();
        }
    }
}

impl App {
    pub(crate) fn voice_tick(&mut self) {
        if !self.voice.recording {
            return;
        }
        if let Some(child) = self.voice.child.as_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            self.voice.child = None;
            self.voice.recording = false;
            self.voice.partial_inflight = false;
            self.toast(ToastLevel::Warn, format!("录音进程已退出（{status}）；按 Alt+← 重新开始"));
            return;
        }
        let cfg = &self.config.voice;
        let interval = Duration::from_millis(cfg.partial_interval_ms.clamp(500, 10_000));
        if cfg.partial_interval_ms == 0
            || self.voice.partial_inflight
            || self.voice.last_partial.elapsed() < interval
        {
            return;
        }
        let min_bytes = (cfg.sample_rate as u64)
            .saturating_mul(cfg.channels.max(1) as u64)
            .saturating_mul(2)
            .saturating_div(4);
        let len = std::fs::metadata(&self.voice.raw_path).map(|m| m.len()).unwrap_or(0);
        if len < min_bytes.max(2) {
            return;
        }
        let wav =
            self.voice.work_dir.join(format!("partial-{}-{}.wav", self.voice.seq, uuid::Uuid::new_v4()));
        if let Err(err) = write_wav_from_raw(&self.voice.raw_path, &wav, cfg.sample_rate, cfg.channels) {
            self.voice.last_partial = Instant::now();
            self.voice.last_error = Some(err);
            return;
        }
        self.voice.partial_inflight = true;
        self.voice.last_partial = Instant::now();
        let seq = self.voice.seq;
        let tx = self.tx.clone();
        let cfg = cfg.clone();
        tokio::spawn(async move {
            let result = transcribe_audio(&wav, &cfg).await;
            let _ = tokio::fs::remove_file(&wav).await;
            let _ = tx.send(AppEvent::VoicePartial { seq, result });
        });
    }

    pub(crate) fn start_voice_recording(&mut self) {
        let cfg = self.config.voice.clone();
        if !cfg.enabled {
            self.toast(ToastLevel::Warn, "语音输入已禁用：请在 config.toml 的 [voice].enabled = true");
            return;
        }
        if self.voice.recording {
            self.stop_voice_recording();
            return;
        }
        if self.voice.processing {
            self.cancel_voice_recording();
            return;
        }
        let (_, backend_label) = match detect_stt(&cfg) {
            Ok(v) => v,
            Err(err) => {
                self.toast(ToastLevel::Error, err);
                return;
            }
        };
        let _ = std::fs::remove_dir_all(&self.voice.work_dir);
        if let Err(err) = std::fs::create_dir_all(&self.voice.work_dir) {
            self.toast(ToastLevel::Error, format!("创建语音临时目录失败：{err}"));
            return;
        }
        let raw_path = self.voice.work_dir.join(format!("recording-{}.raw", uuid::Uuid::new_v4()));
        let recorder = match detect_recorder(&cfg, &raw_path) {
            Ok(r) => r,
            Err(err) => {
                self.toast(ToastLevel::Error, err);
                return;
            }
        };
        let mut cmd = if recorder.shell {
            shell_command(recorder.args.first().map(String::as_str).unwrap_or(""))
        } else {
            let mut c = Command::new(&recorder.program);
            c.args(&recorder.args);
            c
        };
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                self.toast(ToastLevel::Error, format!("启动录音失败（{}）：{err}", recorder.label));
                return;
            }
        };
        self.voice.child = Some(child);
        self.voice.recording = true;
        self.voice.processing = false;
        self.voice.processing_started_at = None;
        self.voice.set_key_release_mode(true);
        self.voice.raw_path = raw_path;
        self.voice.recorder_label = recorder.label;
        self.voice.backend_label = backend_label;
        self.voice.seq = self.voice.seq.saturating_add(1);
        self.voice.partial_inflight = false;
        self.voice.partial_text.clear();
        self.voice.last_error = None;
        self.voice.join_prefix = if self.editor.text.is_empty() {
            String::new()
        } else if self.editor.text.ends_with(char::is_whitespace) {
            self.editor.text.clone()
        } else {
            format!("{} ", self.editor.text)
        };
        self.voice.last_partial = Instant::now();
        self.voice.started_at = Instant::now();
        self.toast(
            ToastLevel::Info,
            format!(
                "🎙 录音中（{} · {}）：按住 Alt+← 松开结束（或再按 Alt+←）；Esc 取消",
                self.voice.recorder_label, self.voice.backend_label
            ),
        );
    }

    pub(crate) fn stop_voice_recording(&mut self) {
        if !self.voice.recording {
            return;
        }
        self.voice.stop_recorder();
        self.voice.recording = false;
        self.voice.set_key_release_mode(false);
        self.voice.partial_inflight = false;
        let cfg = self.config.voice.clone();
        let raw = self.voice.raw_path.clone();
        let len = std::fs::metadata(&raw).map(|m| m.len()).unwrap_or(0);
        let min_bytes =
            (cfg.sample_rate as u64).saturating_mul(cfg.channels.max(1) as u64).saturating_mul(2) / 10;
        if len < min_bytes.max(2) {
            let _ = std::fs::remove_file(&raw);
            self.editor.set_text(self.voice.join_prefix.trim_end().to_string());
            self.menu_selected = 0;
            self.toast(ToastLevel::Warn, "录音时间过短，未进行转写");
            return;
        }
        let wav = self.voice.work_dir.join(format!("final-{}.wav", self.voice.seq));
        if let Err(err) = write_wav_from_raw(&raw, &wav, cfg.sample_rate, cfg.channels) {
            self.toast(ToastLevel::Error, err);
            return;
        }
        let _ = std::fs::remove_file(&raw);
        self.voice.seq = self.voice.seq.saturating_add(1);
        self.voice.processing = true;
        self.voice.processing_started_at = Some(Instant::now());
        let seq = self.voice.seq;
        let tx = self.tx.clone();
        self.toast(ToastLevel::Info, "🎙 已停止录音，正在转写…");
        tokio::spawn(async move {
            let result = transcribe_audio(&wav, &cfg).await;
            let _ = tokio::fs::remove_file(&wav).await;
            let _ = tx.send(AppEvent::VoiceDone { seq, result });
        });
    }

    pub(crate) fn cancel_voice_recording(&mut self) {
        if !self.voice.recording && !self.voice.processing {
            return;
        }
        self.voice.stop_recorder();
        self.voice.set_key_release_mode(false);
        self.voice.seq = self.voice.seq.saturating_add(1);
        self.voice.recording = false;
        self.voice.processing = false;
        self.voice.processing_started_at = None;
        self.voice.partial_inflight = false;
        self.voice.partial_text.clear();
        self.editor.set_text(self.voice.join_prefix.trim_end().to_string());
        self.menu_selected = 0;
        let _ = std::fs::remove_file(&self.voice.raw_path);
        self.toast(ToastLevel::Info, "已取消语音输入");
    }

    fn apply_voice_transcript(&mut self, transcript: &str) {
        let text = transcript.trim();
        if text.is_empty() {
            return;
        }
        self.editor.set_text(format!("{}{}", self.voice.join_prefix, text));
        self.menu_selected = 0;
    }

    pub(crate) fn handle_voice_partial(&mut self, seq: u64, result: Result<String, String>) {
        if seq != self.voice.seq || !self.voice.recording {
            return;
        }
        self.voice.partial_inflight = false;
        self.voice.last_partial = Instant::now();
        match result {
            Ok(text) => {
                self.voice.partial_text = text.clone();
                self.apply_voice_transcript(&text);
            }
            Err(err) => {
                self.voice.last_error = Some(err);
            }
        }
    }

    pub(crate) fn handle_voice_done(&mut self, seq: u64, result: Result<String, String>) {
        if seq != self.voice.seq || !self.voice.processing {
            return;
        }
        self.voice.processing = false;
        self.voice.processing_started_at = None;
        self.voice.partial_inflight = false;
        match result {
            Ok(text) => {
                let trimmed = text.trim().to_string();
                if trimmed.is_empty() {
                    self.editor.set_text(self.voice.join_prefix.trim_end().to_string());
                    self.menu_selected = 0;
                    self.toast(ToastLevel::Warn, "未识别到语音内容");
                } else {
                    self.apply_voice_transcript(&trimmed);
                    self.toast(
                        ToastLevel::Success,
                        format!(
                            "语音转写完成（{} · {} 字），已写入输入框",
                            self.voice.backend_label,
                            trimmed.chars().count()
                        ),
                    );
                }
                self.voice.partial_text.clear();
            }
            Err(err) => {
                self.toast(ToastLevel::Error, format!("语音转写失败：{}", truncate_display(&err, 100)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_template_and_wav_snapshot_work() {
        let root = std::env::temp_dir().join(format!("rmat-voice-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let cfg = VoiceConfig { model: "/tmp/model.bin".into(), language: "zh".into(), ..Default::default() };
        let filled = fill_template(
            "stt --audio {audio} --lang {language} --model {model}",
            Path::new("/tmp/a.wav"),
            &cfg,
        );
        assert!(filled.contains("--audio '/tmp/a.wav'"));
        assert!(filled.contains("--lang zh"));
        assert!(filled.contains("--model '/tmp/model.bin'"));
        let raw = root.join("a.raw");
        std::fs::write(&raw, vec![1u8, 2, 3, 4]).unwrap();
        let wav = root.join("a.wav");
        let n = write_wav_from_raw(&raw, &wav, 16000, 1).unwrap();
        assert_eq!(n, 4);
        let bytes = std::fs::read(&wav).unwrap();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(bytes.len(), 48);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn releasing_alt_or_left_stops_recording() {
        use crossterm::event::{KeyEventKind, ModifierKeyCode};
        let root = std::env::temp_dir().join(format!("rmat-voice-release-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(paths, Config::default(), tx);
        // 按住期间的 Repeat 事件不得提前结束录音
        app.voice.recording = true;
        app.voice.join_prefix = "保留前缀".into();
        app.editor.set_text("保留前缀");
        app.voice.raw_path = root.join("missing.raw");
        app.handle_key(KeyEvent::new_with_kind(KeyCode::Left, KeyModifiers::ALT, KeyEventKind::Repeat));
        assert!(app.voice.recording, "Repeat 事件不应误停止录音");
        for (code, mods) in [
            (KeyCode::Modifier(ModifierKeyCode::LeftAlt), KeyModifiers::NONE),
            (KeyCode::Left, KeyModifiers::ALT),
        ] {
            app.voice.recording = true;
            app.voice.join_prefix = "保留前缀".into();
            app.editor.set_text("保留前缀");
            app.voice.raw_path = root.join("missing.raw");
            app.handle_key(KeyEvent::new_with_kind(code, mods, KeyEventKind::Release));
            assert!(!app.voice.recording, "松开 Alt 或 ← 应结束录音");
            assert_eq!(app.editor.text, "保留前缀");
        }
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn voice_recording_partial_and_final_transcribe_with_custom_commands() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let root = std::env::temp_dir().join(format!("rmat-voice-e2e-{}", uuid::Uuid::new_v4()));
        let paths = Paths::for_test(&root);
        paths.ensure().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let config = Config {
            voice: VoiceConfig {
                backend: "command".into(),
                command: "printf '语音测试'".into(),
                record_command: "dd if=/dev/zero of={output} bs=3200 count=8 2>/dev/null; sleep 2".into(),
                partial_interval_ms: 500,
                timeout_secs: 10,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut app = App::new(paths, config, tx);
        app.handle_editor_key(KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
        assert!(app.voice.recording);
        // 等待实时分片转写更新输入框
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got_partial = false;
        while Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(60)).await;
            app.on_tick();
            while let Ok(event) = rx.try_recv() {
                match event {
                    AppEvent::VoicePartial { seq, result } => {
                        app.handle_voice_partial(seq, result);
                        got_partial = true;
                    }
                    AppEvent::VoiceDone { seq, result } => app.handle_voice_done(seq, result),
                    _ => {}
                }
            }
            if got_partial && app.editor.text.contains("语音测试") {
                break;
            }
        }
        assert!(got_partial, "应收到实时转写结果");
        assert!(app.editor.text.contains("语音测试"));
        // 停止录音并等待最终转写
        app.handle_editor_key(KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
        assert!(app.voice.processing || !app.voice.recording);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && app.voice.processing {
            tokio::time::sleep(Duration::from_millis(60)).await;
            while let Ok(event) = rx.try_recv() {
                match event {
                    AppEvent::VoicePartial { seq, result } => app.handle_voice_partial(seq, result),
                    AppEvent::VoiceDone { seq, result } => app.handle_voice_done(seq, result),
                    _ => {}
                }
            }
        }
        assert!(!app.voice.recording);
        assert!(!app.voice.processing, "最终转写应完成");
        assert!(app.editor.text.contains("语音测试"));
        app.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
}
