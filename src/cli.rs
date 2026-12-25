//! 命令行入口：默认进入 TUI，另提供 doctor / login / ask 子命令。

use std::io::{self, Write};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use clap::{Parser, Subcommand};
use reqwest::Client;

use crate::config::*;
use crate::dsh::*;
use crate::hardware;
use crate::model::{ChatTurn, Message, Role};
use crate::openai::{ChatStreamItem, EndpointFlavor, OpenAiEndpoint, RequestParams, stream_chat};
use crate::providers;
use crate::strata;
use crate::tui;

#[derive(Parser, Debug)]
#[command(
    name = "rmat",
    version,
    about = "RMAT (RUST-MY-AI-TUI) — 本地与在线模型统一 AI 工作台前端",
    long_about = "RMAT (RUST-MY-AI-TUI) 是一个 Rust 编写的终端 AI 前端：\n• 连接本地模型（Strata / 本机 OpenAI 兼容服务）与在线模型（DSH / OpenAI 兼容提供方），不内置模型推理引擎\n• 多模型并发运行与独立项目/会话/记录，Ctrl+Tab 切换；Agent 工具与 MCP、附件/语音/上传、上下文管理、真实终端与导出\n• 直接运行 rmat 进入 TUI；doctor / login / ask 用于诊断、登录与脚本化调用。"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// 显示环境、Strata 与在线 DSH 的诊断信息
    Doctor,
    /// 登录在线 DSH 并保存凭据（0600）；--local 自动启动本机 dsh web 并复用 dst/dsh 的 ~/.dsh 登录
    Login {
        /// 本机 DSH 一键连接：自动启动本机 dsh web 并复用 dst/dsh 在 ~/.dsh 的登录凭据（无需 --url/--token）
        #[arg(long)]
        local: bool,
        /// DSH Web 地址，例如 https://dsh.example.com 或 http://127.0.0.1:39123（非 --local 时必填）
        #[arg(long)]
        url: Option<String>,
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
        Some(Commands::Login { local, url, username, password, token }) => {
            login(&paths, local, url, username, password, token).await
        }
        Some(Commands::Ask { backend, model, session, prompt }) => {
            ask(&paths, backend, model, session, prompt).await
        }
    }
}

fn build_http() -> Client {
    Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .user_agent(format!("rmat/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_else(|_| Client::new())
}

fn nonempty(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

async fn login(
    paths: &Paths,
    local: bool,
    url: Option<String>,
    username: String,
    password: String,
    token: Option<String>,
) -> Result<()> {
    paths.ensure()?;
    if local {
        let previous = load_account(&paths.credentials_file())?;
        let connected =
            crate::dsh_local::local_dsh_connect(previous.as_ref(), paths).await.map_err(|e| anyhow!(e))?;
        let account = connected.account;
        save_account(&paths.credentials_file(), &account)?;
        println!("✔ 本机 DSH 登录成功并已保存凭据（0600）：{}", paths.credentials_file().display());
        println!(
            "  本机 dsh web：{}（PID {}，{}）",
            account.url,
            account.local_pid.unwrap_or(0),
            if connected.reused { "复用已运行实例" } else { "已启动" }
        );
        println!("  API 令牌：{}", mask_secret(&account.token));
        println!(
            "  远端会话：{} 个；可用模型：{} 个（{} 个提供方）",
            connected.verify.session_count, connected.verify.model_count, connected.verify.provider_count
        );
        if let Some(default) = &connected.verify.default_model {
            println!("  默认模型：{}", default.display());
        }
        println!(
            "  提示：复用 dst/dsh 的 ~/.dsh 登录凭据；在 TUI 中按 F4 模型选择或 F6 控制台连接在线 DSH，或 rmat ask --backend dsh ...；TUI /logout 会停止本机 dsh web。"
        );
        return Ok(());
    }
    let url = url.ok_or_else(|| {
        anyhow!(
            "缺少 --url：请提供 DSH Web 地址，或使用 rmat login --local 自动连接本机 DSH（复用 dst/dsh 登录）"
        )
    })?;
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
        ..Default::default()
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
        "  提示：在 TUI 中按 F4 模型选择或 F6 控制台连接在线 DSH，或设置 config.toml 的 [general].default_backend = \"dsh\"。"
    );
    Ok(())
}

async fn doctor(paths: &Paths) -> Result<()> {
    let config = Config::load(&paths.config_file())?;
    let http = build_http();
    println!("RMAT (RUST-MY-AI-TUI) v{} 诊断", env!("CARGO_PKG_VERSION"));
    println!("  配置文件：{}", paths.config_file().display());
    println!("  凭据文件：{}", paths.credentials_file().display());
    println!("  数据目录：{}", paths.data_dir.display());
    println!("  默认后端：{}", config.general.default_backend.label());
    println!("  凭据加密：AES-256-GCM（rmat-enc:v1）；主密钥托管：{}", crate::secret::key_backend_hint());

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
                    doctor_extras(&config, &http, &discovery.effective_base_url).await;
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
                    if let Ok(account_info) =
                        tokio::time::timeout(Duration::from_secs(15), client.account_info()).await
                    {
                        if account_info.signed_in {
                            let identity = match (&account_info.profile_name, &account_info.contact) {
                                (Some(name), Some(contact)) => format!("{name} · {contact}"),
                                (Some(name), None) => name.clone(),
                                (None, Some(contact)) => format!("{contact}（未设置昵称）"),
                                (None, None) => "已登录（未读取到昵称/联系方式）".to_string(),
                            };
                            println!(
                                "  DSH 账号：{}；充值钱包 {}；赠送钱包 {}",
                                identity,
                                format_wallets(&account_info.normal_wallets),
                                format_wallets(&account_info.bonus_wallets)
                            );
                        }
                        if let Some(note) = &account_info.note {
                            println!("  账号余额说明：{note}");
                        }
                    }
                }
                Ok(Err(e)) => println!("  连接：✖ {}", e),
                Err(_) => println!("  连接：✖ 超时"),
            }
        }
        None => println!(
            "  凭据：未登录（在 TUI 输入 /login 后按 Ctrl+L 本机一键连接，或运行 rmat login --local；也可手动 rmat login --url ... --token ...）"
        ),
    }

    println!();
    doctor_extras(&config, &http, &discovery.effective_base_url).await;
    println!();
    doctor_sessions(paths)
}

fn format_wallets(wallets: &[DshWallet]) -> String {
    if wallets.is_empty() {
        "—".to_string()
    } else {
        wallets
            .iter()
            .map(|w| format!("{} {}", crate::util::format_amount(&w.balance), w.currency))
            .collect::<Vec<_>>()
            .join(" / ")
    }
}

async fn doctor_extras(config: &Config, http: &Client, strata_base_url: &str) {
    println!();
    println!("[硬件与模型参数]");
    let hw = hardware::detect().await;
    println!(
        "  硬件：{}（来源：{}）",
        hw.summary(),
        if hw.source.is_empty() { "未知" } else { hw.source.as_str() }
    );
    let rec = hardware::recommended_params(&hw);
    let effective = if config.params.auto { rec.clone() } else { config.params.clone() };
    println!(
        "  模式：{}    当前生效：{}",
        if config.params.auto { "自动调参（按硬件推荐）" } else { "手动参数" },
        effective.summary()
    );
    if config.params.auto {
        println!("  推荐依据：{}", hardware::recommendation_reason(&hw));
    } else {
        println!("  硬件推荐（按 A 可恢复）：{}", rec.summary());
    }

    println!();
    println!("[权限控制]");
    println!("  当前范围：{}", crate::permissions::summary(&config.permissions));
    println!(
        "  DSH 权限预设：{} · 审批策略：{} · 工作区范围：{}",
        crate::permissions::preset_label(&config.permissions.dsh_preset),
        config.permissions.approval_label(),
        if config.permissions.workspace.trim().is_empty() {
            "服务端默认".to_string()
        } else {
            config.permissions.workspace.trim().to_string()
        }
    );
    println!(
        "  允许的工具类别：写入/修改 {} · 执行命令 {} · 网络访问 {} · 其他 {}",
        if config.permissions.allow_write { "允许" } else { "禁止" },
        if config.permissions.allow_exec { "允许" } else { "禁止" },
        if config.permissions.allow_network { "允许" } else { "禁止" },
        if config.permissions.allow_other { "允许" } else { "禁止" }
    );
    println!(
        "  说明：权限预设与审批在在线 DSH 会话生效；本地 Strata / 自定义提供方的本地工具（写入/修改文件与执行命令）同样按审批策略与工具类别开关弹窗请求权限。"
    );

    println!();
    println!("[模型提供方]");
    let discovery = providers::discover_all(&config.providers, http, &[strata_base_url.to_string()]).await;
    if discovery.states.is_empty() {
        println!("  未发现自定义模型提供方（可在 config.toml 的 [[providers]] 中添加在线或本地模型）");
    }
    for p in &discovery.states {
        let model = p.effective_model(None).unwrap_or_else(|| "未选择".to_string());
        println!(
            "  {}（{}） · {} · {} · {} · 默认模型 {}",
            p.name(),
            p.id(),
            p.config.kind.label(),
            p.source.label(),
            p.config.base_url,
            model
        );
        println!(
            "    状态：{}；模型：{}",
            p.status_line(),
            if p.models.is_empty() {
                "—".to_string()
            } else {
                p.models.iter().map(|m| m.id.clone()).collect::<Vec<_>>().join(", ")
            }
        );
        if p.config.kind == ProviderKind::Online {
            println!("    API key：{}", p.config.masked_api_key());
        }
    }
    for note in &discovery.notes {
        println!("  提示：{note}");
    }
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
    println!(
        "提示：直接运行 rmat 进入 TUI；本地聊天需要先启动 Strata 服务（TUI 内按 F6 控制台选择 Strata 后按 S）。"
    );
    Ok(())
}

async fn effective_cli_params(config: &Config) -> ModelParams {
    let mut params = if config.params.auto {
        let hw = hardware::detect().await;
        hardware::recommended_params(&hw)
    } else {
        config.params.clone()
    };
    params.clamp();
    params
}

fn openai_params_for(params: &ModelParams, flavor: EndpointFlavor) -> RequestParams {
    match flavor {
        EndpointFlavor::Strata => RequestParams {
            temperature: Some(params.temperature),
            top_p: Some(params.top_p),
            top_k: (params.top_k > 0).then_some(params.top_k),
            max_tokens: Some(params.max_tokens),
            reasoning_effort: params.effective_reasoning_effort().map(ToString::to_string),
            reasoning_budget_tokens: (params.reasoning_budget > 0).then_some(params.reasoning_budget),
        },
        EndpointFlavor::OpenAiCompatible => RequestParams {
            temperature: Some(params.temperature),
            top_p: Some(params.top_p),
            top_k: None,
            max_tokens: Some(params.max_tokens),
            reasoning_effort: None,
            reasoning_budget_tokens: None,
        },
    }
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
        Some(b) => BackendKind::parse(&b)
            .ok_or_else(|| anyhow!("未知后端：{b}（可选 strata / dsh / provider:<id>）"))?,
        None => config.general.default_backend.clone(),
    };
    let prompt = prompt.join(" ");
    if prompt.trim().is_empty() {
        bail!("问题不能为空");
    }
    let model = nonempty(model);
    match backend {
        BackendKind::Strata => ask_local(&config, model, &prompt).await,
        BackendKind::Dsh => ask_dsh(paths, &config, model, nonempty(session), &prompt).await,
        BackendKind::Provider(id) => ask_provider(&config, &id, model, &prompt).await,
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
    let params = effective_cli_params(config).await;
    let endpoint = OpenAiEndpoint {
        base_url: discovery.effective_base_url.clone(),
        api_key,
        model,
        timeout_secs: config.strata.request_timeout_secs,
        label: "本地 Strata".to_string(),
        flavor: EndpointFlavor::Strata,
        params: openai_params_for(&params, EndpointFlavor::Strata),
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

async fn ask_provider(
    config: &Config,
    provider_id: &str,
    model_arg: Option<String>,
    prompt: &str,
) -> Result<()> {
    let http = build_http();
    let discovery = providers::discover_all(&config.providers, &http, &[]).await;
    let Some(state) = discovery.states.into_iter().find(|p| p.id() == provider_id) else {
        bail!(
            "未找到模型提供方 {provider_id}：请检查 config.toml 的 [[providers]]，或在 TUI 中按 F4 模型选择 / F6 控制台查看可用提供方"
        );
    };
    if !state.reachable {
        bail!(
            "模型提供方 {} 当前不可用：{}",
            state.name(),
            state.error.clone().unwrap_or_else(|| "连接失败".to_string())
        );
    }
    let model = model_arg
        .or_else(|| state.config.default_model.trim().not_empty())
        .or_else(|| state.models.first().map(|m| m.id.clone()))
        .ok_or_else(|| anyhow!("模型提供方 {} 没有可用模型，请检查配置或网络", state.name()))?;
    let base_url = normalize_v1_base(&state.config.base_url)?;
    let params = effective_cli_params(config).await;
    let endpoint = OpenAiEndpoint {
        base_url,
        api_key: state.api_key(),
        model,
        timeout_secs: config.strata.request_timeout_secs,
        label: state.name(),
        flavor: EndpointFlavor::OpenAiCompatible,
        params: openai_params_for(&params, EndpointFlavor::OpenAiCompatible),
    };
    let turns = vec![ChatTurn { role: "user".to_string(), content: prompt.to_string() }];
    let mut stdout = io::stdout();
    let outcome = stream_chat(&http, &endpoint, &turns, |item| {
        if let ChatStreamItem::Content(delta) = item
            && !delta.is_empty()
        {
            let _ = stdout.write_all(delta.as_bytes());
            let _ = stdout.flush();
        }
    })
    .await
    .map_err(|e| anyhow!(e))?;
    if !outcome.content.is_empty() {
        println!();
    } else if !outcome.reasoning.is_empty() {
        eprintln!("（模型只返回了思考内容，没有正文）");
    } else {
        eprintln!("（模型没有返回内容）");
    }
    Ok(())
}

trait NonEmptyExt {
    fn not_empty(&self) -> Option<String>;
}

impl NonEmptyExt for str {
    fn not_empty(&self) -> Option<String> {
        let trimmed = self.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }
}

async fn ask_dsh(
    paths: &Paths,
    config: &Config,
    model_arg: Option<String>,
    session: Option<String>,
    prompt: &str,
) -> Result<()> {
    let account = load_account(&paths.credentials_file())?.ok_or_else(|| {
        anyhow!("尚未登录在线 DSH：请先运行 rmat login --local（复用 dst/dsh 登录）或 rmat login --url ... --token ...，或在 TUI 中使用 /login（Ctrl+L 本机连接）")
    })?;
    let client =
        DshClient::new(&account, config.dsh.request_timeout_secs).map_err(|e| anyhow!(e.to_string()))?;
    client.verify_login().await.map_err(|e| anyhow!(e.to_string()))?;

    let explicit_model = model_arg.as_deref().and_then(DshModelSelection::parse_config);
    if model_arg.is_some() && explicit_model.is_none() {
        bail!("--model 需要 provider/model 形式，例如 strata-local/qwen4-35b-a3b-compact");
    }
    let configured = DshModelSelection::parse_config(&config.dsh.model);
    let workspace = if !config.permissions.workspace.trim().is_empty() {
        config.permissions.workspace.trim().to_string()
    } else {
        config.dsh.default_cwd.clone()
    };
    let sid = match &session {
        Some(sid) => sid.clone(),
        None => {
            let created =
                client.create_session(Some(workspace.as_str())).await.map_err(|e| anyhow!(e.to_string()))?;
            let selection = explicit_model.clone().or(configured);
            if let Some(sel) = selection {
                client.select_model(&created.session_id, &sel).await.map_err(|e| anyhow!(e.to_string()))?;
            }
            created.session_id
        }
    };
    let preset = config.permissions.dsh_preset.trim();
    if !preset.is_empty() {
        client
            .set_permission_preset(&sid, preset)
            .await
            .map_err(|e| anyhow!("设置 DSH 权限预设失败：{e}"))?;
    }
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
