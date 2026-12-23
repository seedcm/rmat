# MT (AI-TUI) 架构说明（v0.2）

## 1. 设计目标

- **本地优先**：默认后端是本地 Strata；只有主动登录 DSH、切换到在线模型提供方或显式配置远程提供方后才会访问远端。
- **控制面而非重复造轮子**：MT 不内嵌推理引擎或模型权重；驱动本机 Strata，并把任何 OpenAI 兼容服务（在线或本地）视为可插拔提供方。
- **资源自适应**：启动时探测硬件并按显存档位推荐模型参数，写入配置；用户可随时手动覆盖。
- **可回看**：所有后端的会话在本地持久化（DSH 会话额外保留远端来源），带预览的历史浏览器随时可查看。
- **单二进制 TUI**：Rust 2024，`ratatui` + `crossterm` 渲染，`tokio` 驱动异步请求、子进程与轮询。

## 2. 模块一览

```
src/
├── main.rs        入口：clap 解析 → cli::run
├── cli.rs         TUI 启动与 doctor / login / ask 子命令
├── tui.rs         终端初始化、EventStream + mpsc + tick 循环、清理
├── app.rs         状态结构、构造、硬件/参数、提供方、Strata、会话、DSH、历史、模型选择器、命令
├── app/
│   ├── keys.rs    所有键位处理与 9 个弹层的交互
│   └── events.rs  AppEvent 处理（后台任务回传的结果）
├── hardware.rs    CPU/内存/nvidia-smi 探测、参数推荐、显存回退、token 估算
├── providers.rs   OpenAI 兼容提供方探测、自动发现、模型合并、余额查询与解析
├── config.rs      配置、路径、DshAccount、BackendKind（strata/dsh/provider:<id>）、ModelParams、ProviderConfig
├── theme.rs       aurora / ember / mono 三套配色
├── model.rs       Message / MessageStats / TokenTotals、DSH 事件→消息、上下文预算裁剪
├── session.rs     会话持久化（backend 标记、DSH 缓存 remote_id）、输入历史
├── strata.rs      Strata CLI 发现、/v1 探测、runtime start/stop/restart/verify
├── openai.rs      OpenAI 兼容流式客户端：SSE 解析、请求参数构造、stream_options 重试
├── dsh.rs         DSH /connect 握手、RPC 信封、session/* 与 account/*、轮询与用量解析
├── input.rs       多行 Unicode 安全输入编辑器
├── util.rs        折行、截断、标题清理、金额与 token 格式
└── ui/
    ├── mod.rs     主布局：侧栏、头部、左右分栏对话区、输入区、状态栏、命令菜单
    └── overlays.rs 帮助/登录/Strata/历史/模型/DSH/参数/用量余额/后端提供方
```

## 3. 后端模型

`BackendKind` 有三类：

- `Strata`：内置本地 Strata，使用 `local_session` 作为会话。
- `Dsh`：内置在线 DSH，使用 `dsh_messages` 并在本地缓存 `LocalStore` 中同步一份。
- `Provider(id)`：自定义 OpenAI 兼容提供方（在线或本地），与 Strata 一样复用 `local_session`，但按 `provider:<id>` 隔离会话文件（`Session.backend`）。

切换非 DSH 后端时：保存当前会话 → 若内存会话已属于目标后端则沿用（例如从 DSH 切回）→ 否则从存储加载该后端最近的会话或新建；`local_generating` 期间禁止切换以避免丢失进行中的流。

## 4. 运行时与事件循环

- `tui.rs` 用 `tokio::select!` 同时等待键盘/粘贴（`EventStream`）、`AppEvent` 与 120ms tick；每轮最多绘制一次。
- 所有 I/O 在后台任务中执行，通过 `AppEvent` 回到状态机。
- 序号防陈旧：本地流 `local_seq`、DSH 连接 `dsh_connect_seq`、DSH 回合 `dsh_turn_seq`、DSH 会话载入按 `session_id`；账号余额查询亦携带连接序号。
- 取消：`Esc`/`Ctrl+C` 直接 `abort()` 任务；DSH 取消额外调用 `session/cancel` 并重新载入会话。

## 5. 关键数据流

### 5.1 硬件与参数

- 启动：`spawn_hardware_detect` → `hardware::detect()`（`/proc/meminfo`、`/proc/cpuinfo`、`nvidia-smi`）→ `HardwareDetected`。
- 若 `[params].auto = true`：`apply_hardware_info` 调用 `recommended_params` 并写回配置，toast 提示推荐依据。
- 若 Strata `/v1/status` 提供 GPU 信息而本地 `nvidia-smi` 没探测到，`merge_strata_gpu_if_needed` 合并后重新推荐（仅一次）。
- `F7` 修改任意项会设置 `auto = false` 并持久化；`A` 重新推荐并恢复自动模式。
- 发送请求时：`OpenAiEndpoint.params` 由 `ModelParams` 生成。`RequestParams` 对 Strata 携带 temperature/top_p/top_k/max_tokens/reasoning_effort/reasoning_budget_tokens；对通用提供方仅 temperature/top_p/max_tokens。`history_to_turns_budget` 以 `上下文预算 − max_tokens` 为 prompt 历史预算保留最近消息。

### 5.2 OpenAI 兼容对话（Strata 与提供方）

1. `send_openai_like` 根据当前后端构造 `OpenAiEndpoint`（label、flavor、params、base_url、api_key、model）。
2. 追加用户消息与 pending 助手消息并保存会话；后台任务调用 `openai::stream_chat`。
3. `stream_chat` 构造请求体：`build_request_body` 写入参数；通用提供方遇 400/422 且错误体提及 `stream_options` 时去掉该字段重试一次。
4. `SseParser` 按字节换行切分（UTF-8 跨分片安全），`ChatCollector` 汇总 content/reasoning/usage；`LocalStream/LocalDone` 更新消息统计并保存。
5. 错误被映射为中文可行动提示（401/403、402/余额不足、404、上下文超限、连接失败）。

### 5.3 提供方发现与余额

- `providers::discover_all`：先校验 `[[providers]]` 配置（id 合法、URL 合法、enabled），再加入 `DEEPSEEK_API_KEY` 对应的 DeepSeek 官方候选与四个本机预设（Ollama 11434、LM Studio 1234、vLLM 8000、llama.cpp 8080）；与 Strata 或已配置提供方相同的地址会被排除。并发探测 `GET {base}/models`（3s 超时）。
- 自动发现的本机服务仅在可达时加入；环境变量 DeepSeek 即使报错也保留以便排查；已配置提供方总是显示，错误原因写入 `ProviderState.error`。
- 余额：`fetch_balance` 对本地提供方直接返回 Unsupported；对在线提供方使用 `balance_url` 或 DeepSeek 自动 `/user/balance`；解析 DeepSeek `balance_infos` 或简化 JSON；结果通过 `ProviderBalance` 事件写回 `provider_balances`。
- `F2` 根据 `backend_entries` 展示 Strata、DSH 与所有提供方；`R` 触发 Strata 探测与提供方重新发现。

### 5.4 历史聊天记录与 DSH 缓存

- `Session.backend` 记录所属后端；旧数据缺省为 strata。`SessionStore::list_sessions` 读出全部带对话的会话。
- DSH：`Session::dsh_cache` 以远端 `sessionId` 为本地文件 id 保存标题、模型、消息；在 `DshLoaded`、每次 `DshTurnUpdate`、`DshTurnFinished`、`DshCancelDone`、`DshSessionsRefreshed` 时更新缓存。
- `F3`：`rebuild_history_entries` 合并本地缓存与远端 DSH 列表（在线时）：远端存在且已缓存的取远端标题/时间并保留本地预览；未缓存的标记 `remote_only`；本地有缓存但远端不存在（或离线）的标注「仅本地缓存/离线可查看」。
- 打开：Strata/提供方走 `switch_backend_internal` + `load_local_session`；DSH 已连接走远端载入，未连接但已缓存则直接载入 `dsh_messages` 为离线只读视图（保持 `dsh_active_session`，重新登录时自动从远端刷新）。
- 右侧预览由 `build_preview_lines` 生成（角色、正文、工具摘要、思考摘要、token 统计），`PgUp/PgDn` 滚动，选中变化时重置。

### 5.5 用量与余额

- `session_token_totals`：DSH 优先取当前会话的远端累计 tokenUsage；否则对当前消息的 `MessageStats` 求和。
- `MessageStats` 扩展 cache_read/cache_write；`stats_from_dsh_usage` 把 DSH 互斥计数（input/output/cacheRead/cacheWrite/total）映射为 prompt（含缓存）/completion/total/cache 字段；`TokenTotals` 提供合计与缓存命中率。
- `F8` 打开时触发：`Dsh` → `spawn_dsh_account_refresh`（`DshClient::account_info`：getState → getProfile → getBalance）；`Provider(online)` → `refresh_provider_balance`；`R` 重新触发。
- DSH 账号客户端元数据 `{version, locale, timezoneOffsetSeconds}` 随 getProfile/getBalance 发送。

### 5.6 Strata 控制面（与 v0.1 相同）

`discover`（version → profile list --json → runtime start --plan --json）→ 确定有效地址 → `probe`（models + status）。操作映射到 `strata runtime start/stop/restart/verify --json`。运行时由 Strata 托管，MT 退出不停止。

## 6. 渲染：左右分栏

- 根布局：侧栏（宽度 ≥112 且高度 ≥24，可 Ctrl+B 切换）+ 主区（头部 3 行、对话区弹性、输入框动态 1–6 行、状态栏 1 行）。
- 对话区：空会话绘制欢迎页（含提供方、硬件与参数、快捷提示）。有消息且内容宽度 ≥78 时左右分栏：
  - 左栏宽度 = 60%（最小 46，右栏至少 30），标题「执行过程与结果」，边框 accent，使用 `TranscriptMode::ProcessOnly`：跳过 reasoning 块，只绘制用户/系统、助手模型与统计、工具调用、正文与错误。
  - 右栏标题「思考过程」，边框 purple，使用 `TranscriptMode::ThinkingOnly`：只为带 reasoning 的助手消息生成块（徽标、模型、时间、思考中动画、斜体正文），`Ctrl+O` 隐藏时显示占位说明。
  - 两栏各自按距底部行数保存滚动（`scroll` / `think_scroll`），渲染时独立裁剪；`PgUp/PgDn` 控制左栏，`Ctrl+PgUp/PgDn` 控制右栏。
  - 窄屏退化为 `TranscriptMode::Combined` 单栏（含 reasoning 块）。
- Markdown 子集：标题、列表、引用、分隔线、围栏代码块、行内加粗与代码。
- 输入框：高度由 `layout_input` 折行决定；仅无弹层时显示输入光标；登录弹层自行定位光标。
- 弹层：统一居中圆角边框 + Clear，高度随内容收缩（历史/模型/后端/用量）或固定适屏（帮助/登录/DSH/Strata/参数），底部固定按键提示。

## 7. 持久化

| 路径 | 内容 | 权限 |
| --- | --- | --- |
| `~/.config/mt/config.toml` | 配置（含 [params]、[[providers]]） | 0600 原子写 |
| `~/.config/mt/dsh_account.toml` | DSH 地址、用户名、密码、令牌 | 0600 原子写 |
| `~/.local/share/mt/sessions/<id>.json` | 所有后端会话（DSH 缓存用远端 id） | 0600 |
| `~/.local/share/mt/input_history.json` | 最近 200 条输入 | 0600 |

## 8. 测试策略

- 单元测试 58 个：工具函数（折行/截断/标题/金额/token 格式）、输入编辑器、配置序列化与 BackendKind 解析、凭据与提供方 key 脱敏、ModelParams clamp、硬件档位与合并、SSE 解析/跨分片 UTF-8、请求体参数、DSH 信封/事件/用量/钱包/目录/默认模型回退、提供方探测与余额解析、TokenTotals、上下文预算裁剪、App 参数调整/提供方会话隔离/历史条目/命令菜单等。
- 集成测试 7 个（进程内 HTTP Mock）：本地流式与参数透传 + 探测 + 鉴权提示；DSH Basic Auth/握手/列表/错误认证；DSH 回合轮询/cancel；DSH 账号资料与钱包；提供方探测与余额（成功/坏 key/无 key/本地）；stream_options 自动重试；假 strata CLI 控制面。
- 实时联调：Strata mock 引擎、demo-mock.py、本机 dsh web（模型指向 Mock）与 tmux 抓屏，覆盖登录、DSH 对话、分栏、用量余额、历史缓存/离线查看、参数面板、F2 选择器与自定义 online/local 提供方。
