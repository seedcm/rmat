# MT (AI-TUI) 架构说明

## 1. 设计目标

- **本地优先**：默认后端是本地 Strata。没有用户主动登录并切换时，MT 不会连接任何在线服务；本地推理只访问本机 Strata 的 OpenAI 兼容接口。
- **控制面而非重复造轮子**：MT 不内嵌推理引擎或模型权重。它驱动本机已安装的 Strata（Terminal / Desktop 均可），包括探测、启动、停止、重启与校验。
- **忠实的在线 DSH 客户端**：MT 按 DSH Web 实际的 `/connect` + Connection RPC 协议工作，而不是把在线 DSH 当成普通 OpenAI 接口。
- **单二进制 TUI**：Rust 2024 编写，`ratatui` + `crossterm` 渲染，`tokio` 驱动异步请求与后台任务。

## 2. 模块一览

```
src/
├── main.rs        程序入口：clap 解析 → cli::run
├── lib.rs         库入口（供集成测试与文档）
├── cli.rs         doctor / login / ask 子命令与默认 TUI 分发
├── tui.rs         终端初始化、EventStream + mpsc + tick 事件循环、清理
├── app.rs         应用状态机：输入、命令、弹层、任务派发与事件处理
├── input.rs       多行输入编辑器（Unicode 光标、历史、粘贴规整）
├── config.rs      config.toml、路径、DshAccount 凭据、URL 规整、原子写入
├── theme.rs       aurora / ember / mono 三套配色
├── model.rs       Message / ChatTurn、DSH 事件 → 消息转换、标题
├── session.rs     本地会话 JSON 持久化与输入历史
├── strata.rs      Strata CLI 发现、/v1 探测、runtime 操作与摘要
├── openai.rs      本地 Strata 的 OpenAI 兼容流式客户端 + SSE 解析
├── dsh.rs         在线 DSH 握手、RPC 信封、会话/模型/轮询逻辑
├── util.rs        显示宽度折行、截断、spinner、相对时间
└── ui/
    ├── mod.rs     主布局：侧栏、头部、对话区、输入框、状态栏、命令菜单
    └── overlays.rs 帮助 / 登录 / Strata / 会话 / 模型 / DSH 六个弹层
```

## 3. 运行时结构

```
                 ┌──────────────────────────────┐
 终端键盘/粘贴 ──►│ EventStream (crossterm)      │──┐
                 └──────────────────────────────┘  │
                                                   ▼
 ┌──────────────┐   mpsc::UnboundedSender   ┌────────────────┐   ui::draw   ┌────────────┐
 │ 后台任务      │ ────────────────────────► │  App 状态机     │ ───────────► │  Terminal  │
 │ 本地 SSE 流   │                           │  editor/弹层    │              │  ratatui   │
 │ Strata 探测/操作│ ◄──────────────────────── │  会话/后端状态   │              └────────────┘
 │ DSH 连接/轮询 │   序列号校验丢弃过期事件     └────────────────┘
 └──────────────┘
        ▲ 120ms tick：spinner、toast 过期、周期性 Strata 探测
```

- `tui.rs` 的事件循环用 `tokio::select!` 同时等待终端事件、应用事件和 120ms tick；每轮循环最多绘制一次屏幕。
- 所有网络与子进程操作都在 `tokio::spawn` 的后台任务中执行，通过 `AppEvent` 回到状态机，UI 永不阻塞在 I/O 上。
- 每个可取消任务都有 **序号（sequence）**：
  - 本地流：`local_seq`；取消或新请求时自增，旧任务的 `LocalStream/LocalDone` 被忽略。
  - DSH 连接：`dsh_connect_seq`；重新登录或退出登录后旧握手结果被忽略。
  - DSH 回合：`dsh_turn_seq`；取消后旧轮询的 `DshTurnUpdate/DshTurnFinished` 被忽略。
  - DSH 会话载入按 `session_id == dsh_active_session` 校验。
- 取消：本地流与 DSH 轮询任务持有 `JoinHandle`，`Esc` / `Ctrl+C` 直接 `abort()`；DSH 取消还会异步调用 `session/cancel` 并重新载入会话快照。

## 4. 关键数据流

### 4.1 本地 Strata 对话

1. 用户按 Enter → `App::handle_enter` → `send_local`。
2. 追加用户消息与一条 `pending` 助手占位消息，保存本地会话。
3. 后台任务调用 `openai::stream_chat`：`POST {base}/chat/completions`，`stream=true` + `stream_options.include_usage`。
4. `SseParser` 在字节层面按换行切分（UTF-8 多字节字符跨网络分片安全），`ChatCollector` 汇总 `content` / `reasoning_content` / `usage`。
5. `LocalStream` 增量追加到对应助手消息；`LocalDone` 写入 token、速度、耗时，清除 `pending`，保存会话并刷新侧栏。
6. 错误（连接失败、401/403、上下文超限等）转成中文提示；连接错误附带“按 F4 启动 Strata”的引导。

### 4.2 Strata 控制面

- 启动时 `strata::discover` 依次调用：
  - `strata --version`
  - `strata profile list --json`（失败则扫描 `~/.config/strata/profiles/*.json`）
  - `strata runtime start --profile <p> --plan --json`（只读规划，从中得到 host/port/model）
- 有效地址优先级：`[strata].base_url` > profile 规划地址 > `http://127.0.0.1:8080/v1`。
- `strata::probe` 请求 `GET /v1/models` 与 `GET /v1/status`，得到可达性、模型、上下文、GPU/显存、内存、运行时长、请求数等遥测。
- 启动/停止/重启/校验分别映射到：
  - `strata runtime start --profile <p> --wait <start_timeout_secs> --json`
  - `strata runtime stop --profile <p> --wait 30 --json`
  - `strata runtime restart --profile <p> --wait 30 --startup-wait <start_timeout_secs> --json`
  - `strata runtime verify --profile <p> --wait 30 --load --json`
- 运行时作为后台服务由 Strata 自己托管；MT 退出不会自动停止它（可在控制台按 X 或运行 `strata runtime stop`）。
- 周期性探测每 4 秒一次；操作进行中暂停探测，操作结束后立刻探测。

### 4.3 在线 DSH

详见 [DSH-PROTOCOL.md](DSH-PROTOCOL.md)。要点：

- `DshClient::new` 创建 **禁止自动重定向** 的 HTTP 客户端：`/connect` 的 302 必须由 MT 自己读取 `Set-Cookie`，否则跟随跳转到 `/api/remote.mux` 会得到 401。
- Cookie 握手后缓存在内存；RPC 遇到 401/403 会清空 Cookie 并重新握手一次。
- 发送后不依赖 WebSocket 流：以 `poll_interval_ms` 轮询 `session/state`，在 `cursor` 变化时拉取 `session/events` 并重建消息列表，直到回合空闲且 `cursor` 超过基线。
- 新会话在发送第一条消息时创建；若选中的模型不同于服务端默认模型，会先调用 `session/selectModel`。

## 5. 状态与持久化

| 路径 | 内容 | 权限 |
| --- | --- | --- |
| `~/.config/mt/config.toml` | 用户配置 | 0600（原子写入） |
| `~/.config/mt/dsh_account.toml` | 在线 DSH 地址、用户名、密码、API 令牌 | 0600（原子写入） |
| `~/.local/share/mt/sessions/<uuid>.json` | 本地 Strata 会话与消息 | 0600 |
| `~/.local/share/mt/input_history.json` | 最近 200 条输入历史 | 0600 |

- 可用 `MT_CONFIG_DIR`、`MT_DATA_DIR` 覆盖目录（测试与多实例隔离）。
- `DshAccount` 自定义 `Debug`，密码与令牌只显示 `<redacted>`；UI 与 doctor 只显示掩码令牌。
- 原子写入通过同目录临时文件 + `rename` 完成，避免中断时留下半截文件。

## 6. 渲染管线

- 根节点按宽度决定是否显示 28 列侧栏（`>=108` 列且 `>=24` 行）。
- 输入框高度由多行输入的实际折行数决定（1–6 行），光标坐标由 `layout_input` 计算并交给终端光标。
- 对话区自行按显示宽度折行并生成 `Vec<Line>`，再按 `scroll`（距底部行数）切片渲染；不依赖 `Paragraph` 的滚动，保证“距底部”语义稳定。
- 轻量 Markdown 渲染支持：标题、无序/有序列表、引用、分隔线、围栏代码块、行内加粗与代码。
- 角色样式：用户消息左侧强调条；助手消息包含模型、思考过程（Ctrl+O 折叠）、工具调用摘要、统计信息与错误提示；系统提示使用 ⓘ。
- 六个弹层使用统一的居中圆角边框与 `Clear`，底部固定一行按键提示；列表类弹层高度随内容收缩并自动滚动选中项。

## 7. 错误处理原则

- 面向用户的消息是中文、可行动：指出失败阶段（连接、认证、协议、上下文），并给出下一步（检查令牌、按 F4、按 F6、按 Esc 取消等）。
- 不把秘密写入错误：HTTP 错误体截断到 180 字符；`Debug` 已脱敏。
- 过期/乱序事件通过序号丢弃，而不是依赖取消的时序。
- 本地会话/配置保存失败只提示，不崩溃。

## 8. 测试策略

- **单元测试（38 个）**：输入编辑器、Unicode 折行、SSE 解析与跨块 UTF-8、DSH 信封/事件/目录解析、OpenAI 错误映射、配置与凭据权限、会话存储、命令菜单匹配等。
- **集成测试（4 个，进程内 HTTP Mock）**：
  - 本地 SSE 流式对话 + `/v1/models` + `/v1/status` 探测 + 缺失 API key 提示。
  - DSH `/connect`（带 HTTP Basic Auth）+ Cookie + `session/modelCatalog` + `session/list`，以及错误令牌/密码。
  - DSH `run_prompt_turn` 轮询到完成、prompt 参数校验与 `session/cancel`。
  - 使用可执行的假 `strata` 脚本验证发现流程与 runtime 启停/校验/失败摘要。
- **实时联调**：在开发机上用 `strata serve --engine mock` 与本地 `dsh --profile web --patch ...`（模型提供方指向该 mock）完成 CLI 与 tmux TUI 全链路验证，包括登录弹层提交、对话、模型列表与会话列表。
