use clap::Parser;
use mt_ai_tui::cli::{Cli, run};

#[tokio::main]
async fn main() {
    // 恢复 SIGPIPE 默认行为：当 stdout 管道被下游关闭（如 `mt ask ... | head`）时安静退出，而不是 panic。
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let cli = Cli::parse();
    if let Err(err) = run(cli).await {
        eprintln!("mt: {err:#}");
        std::process::exit(1);
    }
}
