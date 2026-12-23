use clap::Parser;
use mt_ai_tui::cli::{Cli, run};

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if let Err(err) = run(cli).await {
        eprintln!("mt: {err:#}");
        std::process::exit(1);
    }
}
