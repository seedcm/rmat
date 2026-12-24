//! 模型执行完成提示音：优先使用系统声音主题/播放器，失败时回退终端响铃。
//! 可用环境变量 RMAT_NO_SOUND=1 关闭实际播放，RMAT_SOUND_COMMAND 自定义播放命令（测试/自定义）。

use std::io::Write;
use std::process::{Command, Stdio};

fn spawn_reaped(mut cmd: Command) -> bool {
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    match cmd.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

pub fn play_completion_sound() {
    if cfg!(test) || std::env::var_os("RMAT_NO_SOUND").is_some() {
        return;
    }
    if let Ok(custom) = std::env::var("RMAT_SOUND_COMMAND") {
        let custom = custom.trim().to_string();
        if !custom.is_empty() {
            let mut cmd = Command::new("sh");
            cmd.arg("-c").arg(custom);
            spawn_reaped(cmd);
            return;
        }
    }
    let mut canberra = Command::new("canberra-gtk-play");
    canberra.arg("-i").arg("complete");
    if spawn_reaped(canberra) {
        return;
    }
    const SOUND_FILES: &[&str] = &[
        "/usr/share/sounds/freedesktop/stereo/complete.oga",
        "/usr/share/sounds/freedesktop/stereo/message-new-instant.oga",
        "/usr/share/sounds/freedesktop/stereo/bell.oga",
    ];
    for file in SOUND_FILES {
        let file = *file;
        if !std::path::Path::new(file).exists() {
            continue;
        }
        for (program, args) in [
            ("paplay", vec![file]),
            ("pw-play", vec![file]),
            ("ffplay", vec!["-nodisp", "-autoexit", "-loglevel", "quiet", file]),
            ("aplay", vec![file]),
        ] {
            let mut cmd = Command::new(program);
            cmd.args(args);
            if spawn_reaped(cmd) {
                return;
            }
        }
    }
    let mut canberra = Command::new("canberra-gtk-play");
    canberra.arg("-i").arg("message-new-instant");
    if spawn_reaped(canberra) {
        return;
    }
    #[cfg(unix)]
    if let Ok(mut tty) = std::fs::OpenOptions::new().write(true).open("/dev/tty") {
        let _ = tty.write_all(b"\x07");
        let _ = tty.flush();
    }
}
