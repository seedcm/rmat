//! 命令行入口：默认进入 TUI，另提供 doctor / login / ask 子命令。

use std::io::{self, Write};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use clap::{Parser, Subcommand};
use reqwest::Client;

use crate::config::*;
use crate::dsh::*;
use crate::model::{ChatTurn, Message, Role};
use crate::openai::{ChatStreamItem, OpenAiEndpoint, stream_chat};
use crate::strata;
use crate::tui;

#[derive(Parser, Debug)]
#[command(
    name = "mt",
    version,
    about = "MT (AI-TUI) — 本地 Strata + 在线 DSH 的终端 AI 工作台",
    long_about = "MT (AI-TUI) 是一个 Rust 编写的终端 AI 工作台：\n• 内置 Strata 本地推理控制面（启动/停止/校验、流式对话、完全本地运行）\n• 可连接在线 DSH（用户名/密码 HTTP Basic Auth + API 令牌，经 /connect 与 /api/session/* Remote）\n• 直接运行 mt 进入 TUI；doctor / login / ask 用于诊断、登录与脚本化调用。"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// 显示环境、Strata 与在线 DSH 的诊断信息
    Doctor,
    /// 非交互式登录在线 DSH 并保存凭据（0600）
    Login {
        /// DSH Web 地址，例如 https://dsh.example.com 或 http://127.0.0.1:39123
        #[arg(long)]
        url: String,
        /// HTTP Basic Auth 用户名（可选）
        #[arg(long, default_value = "")]
        username: String,
        /// HTTP Basic Auth 密码（可选；TUI 登录更安全，不会进入 shell 历史）
        #[arg(long, default_value = "")]
        password: String,
        /// API 令牌（DSH Web Token）；省略时读取环境变量 DSH_API_TOKEN 或 DSH_WEB_TOKEN
        #[arg(long)]
        token: Option<String>,
    },
    /// 单次提问并打印回复（本地 Strata 流式输出；在线 DSH 等待回合完成）
    Ask {
        /// 后端：strata（本地，默认）或 dsh（在线）；默认取配置
        #[arg(long)]
        backend: Option<String>,
        /// 模型覆盖：本地为模型名；在线为 provider/model[@effort]
        #[arg(long)]
        model: Option<String>,
        /// 在线 DSH 的已有会话 ID；省略则创建新会话
        #[arg(long)]
        session: Option<String>,
        /// 问题文本
        #[arg(required = true, trailing_var_arg = true)]
        prompt: Vec<String>,
    },
}

pub async fn run(cli: Cli) -> Result<()> {
    let paths = Paths::from_env();
    match cli.command {
        None => {
            let config = Config::load(&paths.config_file())?;
            tui::run(paths, config).await
        }
        Some(Commands::Doctor) => doctor(&paths).await,
        Some(Commands::Login { url, username, password, token }) => {
            login(&paths, url, username, password, token).await
        }
        Some(Commands::Ask { backend, model, session, prompt }) => {
            ask(&paths, backend, model, session, prompt).await
        }
    }
}

fn build_http() -> Client {
    Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .user_agent(format!("mt/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_else(|_| Client::new())
}

fn nonempty(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

async fn login(
    paths: &Paths,
    url: String,
    username: String,
    password: String,
    token: Option<String>,
) -> Result<()> {
    paths.ensure()?;
    let raw_token = token
        .or_else(|| std::env::var("DSH_API_TOKEN").ok())
        .or_else(|| std::env::var("DSH_WEB_TOKEN").ok())
        .unwrap_or_default();
    let (url, token) = parse_login_target(&url, &raw_token).map_err(|e| anyhow!(e))?;
    if token.trim().is_empty() {
        bail!("缺少 API 令牌：请传 --token，或设置环境变量 DSH_API_TOKEN / DSH_WEB_TOKEN");
    }
    let account = DshAccount {
        url: url.clone(),
        username: username.trim().to_string(),
        password,
        token: token.trim().to_string(),
        saved_at: now_millis(),
    };
    let client = DshClient::new(&account, 30).map_err(|e| anyhow!(e.to_string()))?;
    let verify = tokio::time::timeout(Duration::from_secs(25), client.verify_login())
        .await
        .map_err(|_| anyhow!("连接 DSH 超时"))?
        .map_err(|e| anyhow!(e.to_string()))?;
    save_account(&paths.credentials_file(), &account)?;
    // 记录地址作为下次 TUI 登录的预填；保留其余配置。
    let mut config = Config::load(&paths.config_file()).unwrap_or_default();
    config.dsh.url = url.clone();
    let _ = config.save(&paths.config_file());

    println!("✔ 登录成功并已保存凭据（0600）：{}", paths.credentials_file().display());
    println!("  服务器：{url}");
    println!(
        "  用户名：{}",
        if username.trim().is_empty() { "（未启用 Basic Auth）" } else { username.trim() }
    );
    println!("  API 令牌：{}", mask_secret(&account.token));
    println!(
        "  远端会话：{} 个；可用模型：{} 个（{} 个提供方）",
        verify.session_count, verify.model_count, verify.provider_count
    );
    if let Some(default) = &verify.default_model {
        println!("  默认模型：{}", default.display());
    }
    println!(
        "  提示：在 TUI 中按 F2 切换到在线 DSH，或设置 config.toml 的 [general].default_backend = \"dsh\"。"
    );
    Ok(())
}

async fn doctor(paths: &Paths) -> Result<()> {
    let config = Config::load(&paths.config_file())?;
    let http = build_http();
    println!("MT (AI-TUI) v{} 诊断", env!("CARGO_PKG_VERSION"));
    println!("  配置文件：{}", paths.config_file().display());
    println!("  凭据文件：{}", paths.credentials_file().display());
    println!("  数据目录：{}", paths.data_dir.display());
    println!("  默认后端：{}", config.general.default_backend.label());

    println!();
    println!("[本地 Strata]");
    let discovery = strata::discover(&config.strata, &http).await;
    println!(
        "  CLI：{}",
        if discovery.cli_installed {
            format!(
                "已找到（{}）",
                discovery.cli_version.clone().unwrap_or_else(|| config.strata.command.clone())
            )
        } else {
            format!("未找到命令 `{}`", config.strata.command)
        }
    );
    if let Some(note) = &discovery.note {
        println!("  备注：{note}");
    }
    println!(
        "  Profile：{}（共发现 {} 个）",
        discovery.profile.clone().unwrap_or_else(|| "无".to_string()),
        discovery.profiles.len()
    );
    println!("  有效地址：{}", discovery.effective_base_url);
    if let Some(model) = &discovery.plan_model {
        println!("  Profile 模型：{model}");
    }
    let api_key = config.strata_api_key();
    let status = strata::probe(&http, &discovery.effective_base_url, &api_key).await;
    if status.reachable {
        println!(
            "  服务：● 运行中；模型 {}；上下文 {}；引擎 {}",
            status.active_model.clone().unwrap_or_else(|| "?".to_string()),
            status.context_length.map(|c| c.to_string()).unwrap_or_else(|| "?".to_string()),
            status.engine.clone().unwrap_or_else(|| "未知".to_string())
        );
        if let Some(gpu) = &status.gpu {
            println!(
                "  GPU：{}（显存 {:.0}/{:.0} MiB）",
                gpu,
                status.vram_used_mib.unwrap_or(0.0),
                status.vram_total_mib.unwrap_or(0.0)
            );
        }
        println!("  模型列表：{}", status.models.iter().map(|m| m.id.clone()).collect::<Vec<_>>().join(", "));
    } else {
        println!("  服务：○ 不可达（{}）", status.error.clone().unwrap_or_else(|| "未知原因".to_string()));
    }

    println!();
    println!("[在线 DSH]");
    match load_account(&paths.credentials_file())? {
        Some(account) => {
            let auth = if account.username.is_empty() {
                "未启用 Basic Auth".to_string()
            } else {
                format!("用户 {}", account.username)
            };
            println!(
                "  凭据：已保存；地址 {}；{}；令牌 {}",
                account.display_url(),
                auth,
                account.masked_token()
            );
            let client = match DshClient::new(&account, 20) {
                Ok(c) => c,
                Err(e) => {
                    println!("  连接：✖ {}", e);
                    println!();
                    return doctor_sessions(paths);
                }
            };
            match tokio::time::timeout(Duration::from_secs(20), client.verify_login()).await {
                Ok(Ok(info)) => {
                    println!(
                        "  连接：● 成功；远端会话 {} 个；模型 {} 个（{} 个提供方）",
                        info.session_count, info.model_count, info.provider_count
                    );
                    if let Some(default) = &info.default_model {
                        println!("  默认模型：{}", default.display());
                    }
                    let chosen = DshModelSelection::parse_config(&config.dsh.model)
                        .or_else(|| info.default_model.clone());
                    if let Some(sel) = chosen {
                        println!("  新会话将使用：{}", sel.display());
                    }
                }
                Ok(Err(e)) => println!("  连接：✖ {}", e),
                Err(_) => println!("  连接：✖ 超时"),
            }
        }
        None => println!("  凭据：未登录（在 TUI 输入 /login，或运行 mt login）"),
    }

    println!();
    doctor_sessions(paths)
}

fn doctor_sessions(paths: &Paths) -> Result<()> {
    println!("[本地会话]");
    let store = crate::session::SessionStore::new(paths.sessions_dir());
    let sessions = store.list();
    println!("  已保存会话：{} 个", sessions.len());
    if let Some(first) = sessions.first() {
        println!("  最近会话：{}（{}）", first.title, crate::util::relative_time(first.updated_at));
    }
    println!();
    println!("提示：直接运行 mt 进入 TUI；本地聊天需要先启动 Strata 服务（TUI 内按 F4 再按 S）。");
    Ok(())
}

async fn ask(
    paths: &Paths,
    backend: Option<String>,
    model: Option<String>,
    session: Option<String>,
    prompt: Vec<String>,
) -> Result<()> {
    let config = Config::load(&paths.config_file())?;
    let backend = match backend {
        Some(b) => BackendKind::parse(&b).ok_or_else(|| anyhow!("未知后端：{b}（可选 strata / dsh）"))?,
        None => config.general.default_backend,
    };
    let prompt = prompt.join(" ");
    if prompt.trim().is_empty() {
        bail!("问题不能为空");
    }
    let model = nonempty(model);
    match backend {
        BackendKind::Strata => ask_local(&config, model, &prompt).await,
        BackendKind::Dsh => ask_dsh(paths, &config, model, nonempty(session), &prompt).await,
    }
}

async fn ask_local(config: &Config, model_arg: Option<String>, prompt: &str) -> Result<()> {
    let http = build_http();
    let discovery = strata::discover(&config.strata, &http).await;
    let api_key = config.strata_api_key();
    let status = strata::probe(&http, &discovery.effective_base_url, &api_key).await;
    if !status.reachable {
        bail!(
            "{}",
            status
                .error
                .unwrap_or_else(|| format!("无法连接本地 Strata 服务：{}", discovery.effective_base_url))
        );
    }
    let model = model_arg
        .or_else(|| nonempty(Some(config.strata.model.clone())))
        .or_else(|| status.active_model.clone())
        .or_else(|| discovery.plan_model.clone())
        .ok_or_else(|| anyhow!("无法确定本地模型：请传 --model，或在 config.toml 设置 [strata].model"))?;
    let endpoint = OpenAiEndpoint {
        base_url: discovery.effective_base_url.clone(),
        api_key,
        model,
        timeout_secs: config.strata.request_timeout_secs,
    };
    let turns = vec![ChatTurn { role: "user".to_string(), content: prompt.to_string() }];
    let mut printed_any = false;
    let mut stdout = io::stdout();
    let outcome = stream_chat(&http, &endpoint, &turns, |item| {
        if let ChatStreamItem::Content(delta) = item
            && !delta.is_empty()
        {
            printed_any = true;
            let _ = stdout.write_all(delta.as_bytes());
            let _ = stdout.flush();
        }
    })
    .await
    .map_err(|e| anyhow!(e))?;
    if printed_any || !outcome.content.is_empty() {
        println!();
    } else if !outcome.reasoning.is_empty() {
        eprintln!("（模型只返回了思考内容，没有正文；可在 TUI 中按 Ctrl+O 查看思考过程）");
    } else {
        eprintln!("（模型没有返回内容）");
    }
    Ok(())
}

async fn ask_dsh(
    paths: &Paths,
    config: &Config,
    model_arg: Option<String>,
    session: Option<String>,
    prompt: &str,
) -> Result<()> {
    let account = load_account(&paths.credentials_file())?.ok_or_else(|| {
        anyhow!("尚未登录在线 DSH：请先运行 mt login --url ... --token ...，或在 TUI 中使用 /login")
    })?;
    let client =
        DshClient::new(&account, config.dsh.request_timeout_secs).map_err(|e| anyhow!(e.to_string()))?;
    client.verify_login().await.map_err(|e| anyhow!(e.to_string()))?;

    let explicit_model = model_arg.as_deref().and_then(DshModelSelection::parse_config);
    if model_arg.is_some() && explicit_model.is_none() {
        bail!("--model 需要 provider/model 形式，例如 strata-local/qwen4-35b-a3b-compact");
    }
    let configured = DshModelSelection::parse_config(&config.dsh.model);
    let sid = match &session {
        Some(sid) => sid.clone(),
        None => {
            let created = client
                .create_session(Some(config.dsh.default_cwd.as_str()))
                .await
                .map_err(|e| anyhow!(e.to_string()))?;
            let selection = explicit_model.clone().or(configured);
            if let Some(sel) = selection {
                client.select_model(&created.session_id, &sel).await.map_err(|e| anyhow!(e.to_string()))?;
            }
            created.session_id
        }
    };
    if session.is_some()
        && let Some(sel) = explicit_model
    {
        client.select_model(&sid, &sel).await.map_err(|e| anyhow!(e.to_string()))?;
    }

    let poll = Duration::from_millis(config.dsh.poll_interval_ms.clamp(100, 5000));
    let wait = Duration::from_secs(config.dsh.wait_timeout_secs.clamp(30, 7200));
    let mut last_messages: Vec<Message> = Vec::new();
    let mut had_update = false;
    client
        .run_prompt_turn(&sid, prompt, poll, wait, |update| {
            had_update = true;
            last_messages = update.messages;
        })
        .await
        .map_err(|e| anyhow!(e.to_string()))?;

    if !had_update && let Ok(loaded) = client.load_session(&sid, 32).await {
        last_messages = loaded.messages;
    }
    let last_user_idx = last_messages.iter().rposition(|m| m.role == Role::User);
    let mut printed = false;
    for (idx, msg) in last_messages.iter().enumerate() {
        if msg.role == Role::Assistant
            && last_user_idx.is_none_or(|u| idx > u)
            && !msg.content.trim().is_empty()
        {
            if printed {
                println!();
            }
            println!("{}", msg.content.trim_end());
            printed = true;
        }
    }
    if !printed {
        let _ = paths;
        let _ = config;
        eprintln!("（DSH 回合已完成，但没有可显示的文本回复；会话 ID：{sid}）");
    }
    println!();
    println!("DSH 会话：{sid}");
    Ok(())
}
