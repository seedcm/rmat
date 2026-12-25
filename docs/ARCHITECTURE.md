# RMAT (RUST-MY-AI-TUI) 架构说明（v0.34.0）

## 1. 设计目标

- **本地优先**：默认后端是本地 Strata；只有主动登录 DSH、切换到在线模型提供方或显式配置远程提供方后才会访问远端。
- **控制面而非重复造轮子**：RMAT 不内嵌推理引擎或模型权重；驱动本机 Strata，并把任何 OpenAI 兼容服务（在线或本地）视为可插拔提供方。
- **模型前端而非推理后端**：RMAT 不内嵌推理引擎、模型权重或对外模型 API 服务；推理由外部本地运行时（Strata / Ollama / LM Studio / vLLM / llama.cpp）或在线服务（DSH / OpenAI 兼容提供方）完成。RMAT 负责连接端点、凭据管理、模型切换、会话/项目、Agent 工具与全部前端能力；`rmat-demo` 仅为开发演示 Mock。
- **多模型并发与独立工作区**：每个模型端点（Strata / DSH / 自定义提供方）拥有独立项目地址、会话 ID、消息/思考/工具/记录；模型状态右侧模型列表展示所有已连接/运行中模型，`Ctrl+Tab / Ctrl+Shift+Tab`、`Alt+. / Alt+,` 随时切换；切换时当前生成任务停放到工作区后台继续运行，后台完成写回所属模型会话；`/parallel` 广播任务分别写入各模型会话。
- **凭据安全**：在线模型服务器地址/API key、DSH 地址/用户名/密码/token、Strata 地址/API key、MCP URL/headers 使用 AES-256-GCM 字段级认证加密（随机 nonce + AAD + 完整性校验）；主密钥优先系统 Secret Service，再回退 systemd-creds(host+TPM2) 与 0600 keyfile；旧明文自动迁移；配置/凭据 0600 原子写。
- **单功能快捷键开关**：F1..F10、Alt+1..4、Alt+反引号、Alt+H、Alt+↑/↓、Shift+↑/↓、Alt+←/→ 等按一次打开/展开，再按一次关闭/收起；Esc 关闭弹层/取消语音；Alt+4 开关系统命令行。
- **资源自适应**：启动时探测硬件并按显存档位推荐模型参数，写入配置；用户可随时手动覆盖。
- **权限可控**：为在线 DSH 会话设定权限预设、审批策略、工具类别与工作区范围；权限预设通过主机 `/permission` 强制应用，审批请求在 RMAT 内弹出确认菜单。
- **可排队、可回看、可带走**：模型运行中可继续提交需求，按编号排队并自动续跑；历史会话与 DSH 缓存可预览、离线查看；当前会话可重命名并可导出到用户指定路径；侧栏实时展示本机硬件占用。

## 2. 模块一览

```
src/
├── main.rs        入口：SIGPIPE 处理、clap 解析 → cli::run
├── bin/rmat-demo.rs  Rust 实现的 Strata 兼容离线演示 Mock（/v1/models、/v1/status、SSE、/user/balance）
├── cli.rs         TUI 启动与 doctor / login / ask 子命令
├── tui.rs         终端初始化、EventStream + mpsc + tick 循环、清理
├── app.rs         App 状态、构造、硬件/参数、提供方、Strata、DSH、历史、命令入口
├── app/
│   ├── keys.rs    所有键位处理、输入编辑、快捷键开关/模型切换与 25 个弹层交互
│   ├── archive.rs      新会话 PRJ/UD 归档：目录解析、完整聊天/执行/思考/工具/PRJ 清单写入
│   ├── new_session_setup.rs 新会话保存位置面板：默认值、字段校验、PRJ/UD 创建与模型工作目录应用
│   ├── events.rs  AppEvent 处理（本地流/DSH/审批/导出/监控/重命名/语音/后台模型事件路由）
│   ├── queue.rs   排队、自动续跑、编辑/排序/删除、DSH 审批弹窗与回传
│   ├── perm.rs    权限弹层逻辑（预设、审批策略、工具类别、工作区）
│   ├── session_ops.rs  重命名当前会话与导出聊天记录
│   ├── project.rs      会话项目地址、项目分组与按项目筛选会话
│   ├── mouse.rs        鼠标点击聚焦、滚轮滚动窗格/输入框/弹层、输入框滚动条点击/拖动
│   ├── input_view.rs   输入框全屏/复原（Alt+Enter）、视口滚动状态与鼠标滚动条映射
│   ├── agent.rs        Agent 模式、编程助手命令与 MCP 状态/命令
│   ├── context.rs      附件上传（/attach 与 Alt+→ 暂存区）、上下文用量估算与自动/手动上下文压缩（/compact、/autocompact）
│   ├── catalog.rs     检测到的本地/在线模型清单、按模型参数覆盖与 token 用量汇总（F2 服务设置与旧面板共用）
│   ├── console.rs     旧 /console 面板（兼容；F2 服务设置统一管理模型参数与后端操作）
│   ├── services.rs    F2 服务设置统一面板：本地/在线服务列表、服务配置/启停/查找下载、模型列表/模型设置/权限/历史/用量与详情
│   ├── local_services.rs 本地模型服务检测/配置/启动/停止/重启/下载命令；硬盘本地模型实时监测与更换模型
│   ├── settings.rs    F12 系统设置：系统语言/主题配色/插件（MCP）/F1–F12 快捷键配置与去重/截断滚动开关
│   ├── models.rs       多模型并行运行、模型状态与实时 token 统计
│   ├── multi_model.rs  按模型隔离的项目/会话工作区、Ctrl+Tab/Alt+./Alt+, 切换、后台任务停放与事件路由
│   ├── conversation.rs 项目对话明细文件夹写入（conversation.md + round-NNN-*.md）
│   ├── selection.rs    思考/工具窗格选择、详情弹层与可配置聚焦快捷键（Shift+←/→ 已取消）
│   ├── thinking.rs     思考折叠、历史对话选择与定位高亮
│   ├── restore.rs      启动自动恢复与退出状态持久化
│   ├── terminal.rs     真实 PTY 系统终端（portable-pty + vt100、终端查询应答、按键编码、回滚、尺寸/生命周期）
│   ├── voice.rs        语音输入（Alt+← 按住录音/松开结束）：麦克风录音、WAV 快照、Superwhisper/Whisper/自定义命令实时与最终转写
│   ├── progress.rs     运行中过程进度与 ETA 估算（本地/DSH/后台/并行/工具/语音）
│   ├── quick_config.rs 服务设置快速连接：DeepSeek API Key 加密提供方 + DeepSeek 账号网页登录（startSignIn/轮询/授权后访问与模型可用性检测/仅通过显示已登录）
│   ├── network.rs      本地模型联网开关、系统密码 sudo 验证、联网门控与 web 工具异步执行
│   ├── history_delete.rs 历史会话/项目本地历史删除（F2 模型历史面板与旧 /history 共用；确认、文件/缓存清理、DSH 本地隐藏）
│   ├── input_history.rs 按模型工作区+会话隔离的输入历史/有效命令存储、切换同步与旧文件迁移
│   └── tools.rs        本地模型工具定义、执行、审批与工具回合状态
├── permissions.rs 工具类别分类、权限预设展示与范围判断
├── mcp.rs         MCP 客户端（stdio/HTTP JSON-RPC、tools/list 与 tools/call）
├── dsh_stream.rs  $events WebSocket 客户端、mux 帧与 waterfall 解析
├── sysmon.rs      CPU/GPU/显存/内存/磁盘与温度实时采样
├── export.rs      Markdown / JSON / TXT 导出、路径与权限处理
├── hardware.rs    CPU/内存/nvidia-smi 探测、参数推荐、显存回退
├── providers.rs   OpenAI 兼容提供方探测、自动发现、模型合并、余额查询
├── config.rs      配置、路径、DshAccount、BackendKind、ModelParams、ProviderConfig、PermissionsConfig
├── theme.rs       aurora / ember / mono 三套配色
├── model.rs       Message / MessageStats / TokenTotals / 需求计时、DSH 事件→消息、上下文预算裁剪
├── session.rs     会话持久化（项目 .rmat/sessions / 全局、迁移、DSH 缓存）、输入历史
├── strata.rs      Strata CLI 发现、/v1 探测、runtime start/stop/restart/verify
├── openai.rs      OpenAI 兼容流式客户端：SSE 解析、请求参数构造、stream_options 重试
├── dsh.rs         DSH /connect 握手、DSH 地址/Cookie 校验、RPC 信封、session/*、commands/execute、permissionPresets/*、account/*（含 startSignIn/cancelSignIn）
├── dsh_local.rs   本机 DSH 自动连接：启动 dsh web、解析横幅 URL/Token、复用/重启/停止本机实例与日志脱敏
├── input.rs       多行 Unicode 安全输入编辑器
├── util.rs        折行、截断、标题清理、金额与 token 格式、display_fit/空闲跑马灯
├── net.rs         本地模型联网工具：web_fetch（HTML 转文本）、web_search（DuckDuckGo 解析）
├── sound.rs       模型完成系统提示音（canberra/paplay/pw-play/ffplay/aplay 回退、终端铃）
└── ui/
    ├── mod.rs     主布局：侧栏（含实时监控）、头部、左右分栏对话区、排队固定区、输入区、状态栏、命令菜单
    └── overlays.rs 帮助/登录/Strata/历史/历史对话/项目会话/模型/DSH/参数/权限/队列/审批/退出确认/重命名/保存/用量余额/后端提供方
```

## 3. 后端模型

`BackendKind` 有三类：`Strata`（内置本地 Strata）、`Dsh`（内置在线 DSH）、`Provider(id)`（自定义 OpenAI 兼容在线/本地提供方）。Strata 与 Provider 共享 `local_session` 并按 `Session.backend` 隔离；DSH 使用 `dsh_messages` 并同步到本地缓存。切换后端在请求或队列未完成时被阻止（`block_if_pipeline_busy`）。

## 4. 运行时与事件循环

- `tui.rs` 用 `tokio::select!` 同时等待键盘/粘贴（`EventStream`）、`AppEvent` 与 120ms tick。
- 后台任务：
  - 本地流式请求、DSH 连接/回合、DSH 账号余额、提供方探测/余额、Strata 探测/操作；
  - 实时系统监控循环（`sysmon::spawn_monitor` → 转发为 `AppEvent::HardwareUsage`），约 1 秒一次；
  - DSH 审批事件流循环（`dsh_stream::run_event_stream` → `DshForwardFrame` → `AppEvent::DshForward`），断线 3 秒重连；
  - 导出任务（成功/失败通过 `AppEvent::Exported` 回报）。
- 序号防陈旧：本地流 `local_seq`、DSH 连接 `dsh_connect_seq`、DSH 回合 `dsh_turn_seq`、会话载入按 `session_id`、账号/权限/审批按连接序号或事件流 ready 的 `clientId`。
- `shutdown` 中止本地流、DSH 回合、监控、事件流任务并保存会话/输入历史。

## 5. 关键数据流

### 5.1 硬件与模型参数（v0.2）

- 启动：`spawn_hardware_detect` → `hardware::detect()` → `HardwareDetected`；`[params].auto = true` 时应用 `recommended_params` 并写回配置；Strata GPU 信息回退合并。
- `F7` 修改任意项设置 `auto = false`；`A` 重新推荐。
- 请求参数：`RequestParams` 对 Strata 发送 temperature/top_p/top_k/max_tokens/reasoning_effort/reasoning_budget_tokens；对通用提供方只发送 temperature/top_p/max_tokens。历史由 `history_to_turns_budget` 按上下文预算裁剪。

### 5.2 OpenAI 兼容对话

同 v0.2：构造 `OpenAiEndpoint` → 流式 `stream_chat`（通用提供方遇 `stream_options` 拒绝重试一次）→ `LocalStream/LocalDone` 更新消息与统计；错误映射为可行动中文提示。

### 5.3 提供方发现与余额

同 v0.2：配置 + 环境变量 DeepSeek + 本地预设（Ollama 11434 / LM Studio 1234 / vLLM 8000 / llama.cpp 8080）并发探测；余额由 `balance_url` 或 DeepSeek `/user/balance`；`F8` 汇总会话/缓存/远端 token 与账号钱包。

### 5.4 权限控制

- 权限配置：`Config.permissions` 为全局默认值；`Config.model_permissions: BTreeMap<String, PermissionsConfig>` 按当前模型工作区键（`active_model_key()`：`strata::<model>` / `dsh::<model>` / `provider:<id>::<model>`）保存独立权限；`Config::permissions_for_model(key)` 未命中时回退全局默认，`permissions_for_model_mut(key)` 首次修改时从全局默认复制；`Config::load` 对每个模型权限调用 `normalize()`。`App::current_permissions()` / `current_permissions_mut()` 按 `active_model_key()` 取当前模型权限；F9 只修改当前模型，全局 `[permissions]` 不变，切换模型自动切换对应权限。
- 快捷键配置：`UiConfig.pane_shortcuts: PaneShortcutsConfig { results, thinking, tools, terminal }`，默认 `alt+1/2/3/4`；`shortcut_matches` 解析 alt/ctrl/shift + 单字符/方向键/Home/End/PgUp/PgDn/Enter/Esc/Tab/F1–F12（要求修饰键精确匹配，Shift+数字不会聚焦），空值回退默认；`handle_editor_key` 匹配后切换焦点：同一窗格再次按相同快捷键回到 Input（Alt+4 开关系统命令行）；`Shift+←/→` 已取消。`handle_key` 优先处理模型切换（Ctrl+Tab / Ctrl+Shift+Tab、Alt+. / Alt+,、Alt+]）与单功能快捷键开关（当前弹层匹配再按关闭，否则可切换面板）。
- 权限目录：DSH 连接时 `DshClient::permission_catalog()` 调用 `permissionPresets/catalog`，解析为 `DshPermissionCatalog`；失败使用内置 read-only/workspace-write/danger-full-access 回退。会话当前权限从 `session/list` 的 `projections.values.permissions.currentValue` 解析到 `DshSessionSummary.permission`。
- 应用：`set_permission_preset` 调用 `commands/execute` 执行 `/permission <preset>`。
  - 在 F9 中切换预设：仅修改当前模型权限；当前模型为在线 DSH 时立即应用到当前 DSH 会话（有会话且已连接），成功后刷新会话列表；无会话/离线或当前模型非 DSH 时只保存到当前模型配置并提示切换到在线 DSH/新会话生效。
  - `send_dsh`：新会话在创建并选模型后应用当前模型的预设；已有会话若摘要权限与当前模型配置不一致则先应用；应用失败发送 `DshTurnFinished` 错误并中止本次执行（事件处理会把队列暂停）。工作区优先取当前模型权限的 `workspace`，否则 `dsh.default_cwd`；并行 DSH 目标与 `build_workspace_for_target` 也使用对应模型权限。
  - CLI `rmat ask --backend dsh` 同样应用工作区与预设。
- 工具类别：`permissions::classify_tool` 按名称启发式归为 Read / Write / Exec / Network / Other；`category_allowed` 检查开关（Read 恒允许）。`F9` 行 0 预设、行 1 审批策略、行 2–5 类别开关、行 6 工作区（Enter 编辑）。
- 本地模型工具：`classify_tool` 对 `list_dir/read_file` 归 Read（恒允许且不弹窗），`write_file/edit_file` 归 Write、`run_command` 归 Exec；本地工具在写入/命令前按当前模型权限 `app.current_permissions()` 的 `approval` 与类别开关处理（ask 弹窗、auto_allow 自动批准、auto_deny 自动拒绝）；审批队列/工具执行/并行 DSH 目标/多模型工作区构建与 `/status`、F9 弹层、主界面摘要均读取当前模型权限；DSH 审批与本地工具审批复用 `ApprovalQueue` 并以 `local_call_id` 区分。CLI `rmat ask/doctor` 仍使用全局 `[permissions]` 默认值。

### 5.5 需求队列与自动续跑

- 状态：`queue: Vec<QueueItem>`（id、text、backend、created_at）、`queue_selected`、`queue_paused`、`queue_editor`、`current_request_text`。
- 提交（`handle_enter`）：当 `active_generating() || !queue.is_empty()` 时调用 `enqueue_request`，否则直接发送。发送函数返回 `bool`，失败时恢复输入框内容，避免丢失。
- 调度（`queue.rs`）：
  - `enqueue_request` 追加到队尾；若空闲且未暂停则立即 `dispatch_next_queued`。
  - `dispatch_next_queued` 检查暂停/正在生成/后端一致/DSH 已连接且未载入/提供方存在；失败时保留队首并暂停队列；成功则弹出队首、记录 `current_request_text`、调用 `send_dsh` 或 `send_openai_like`；若同步失败则把项放回队首并暂停。
  - `on_request_finished` 在 `LocalDone` 与 `DshTurnFinished` 末尾调用，清除当前请求并在未暂停时自动派发下一条；DSH 权限预设失败会先暂停队列。
  - `cancel_local/cancel_dsh` 手动取消时调用 `pause_queue_for_cancel`，暂停后续请求；F10 的 P/R 恢复。
  - `block_if_pipeline_busy` 阻止切换后端、新建/打开/清空历史会话与退出 DSH 登录，保证队列后端上下文一致。
- 管理：固定区（UI 最多 4 行，随选择滚动）编号显示；主界面 `Alt+E` 编辑、`Alt+D` 删除当前选中项；F10 弹层支持查看全文、编辑（InputEditor 多行）、↑↓ 选择、K/J 排序、删除、暂停/恢复、立即执行。队列仅保存于内存。

### 5.6 DSH 审批确认（$events 事件流）

1. 连接：DSH 连接成功（`DshConnected`）后 `spawn_dsh_event_stream` 启动后台任务；`dsh_stream::pump_once` 通过独立 `/connect?token=…&interactions=answer`（`fresh_cookie`）获取只属于事件流的 Cookie 与 API Peer，再带该 Cookie（及可选 Basic Auth）连接 `ws(s)://{base}/api/remote.mux`。
2. 打开逻辑流：发送 `{"type":"open","streamId":…,"endpoint":"$events","payload":{"args":{}}}`；收到 mux `item` 帧后解析 `value`：
   - `{"type":"ready","clientId":…}` → `DshForwardFrame::Ready{client_id, cookie}`；App 保存 `dsh_forward_client_id` / `dsh_forward_cookie`。
   - `{"type":"waterfall","event":"approval/request","eventId","agentId","request"}` → 解析为审批请求。
   - `{"type":"cancel","eventId"}` → 移除对应待确认项。
3. 处理：`handle_approval_event` 提取 toolName/callId/reason/displayReason，`classify_tool` 分类。
   - 类别禁止 → 立即回传 rejected 并提示；
   - approval=auto_allow/auto_deny → 自动回传 allowed-once/rejected；
   - approval=ask → 入队 `approval_queue`（VecDeque），弹出 `OverlayKind::Confirm`，支持确认/拒绝/补充要求后重试；多条待确认依次显示。
4. 回传：`DshClient::resolve_forwarded_event` 使用**事件流 Peer 的 Cookie** 经 `rpc_with_cookie("$events/result")` 发送 `{"clientId","eventId","outcome"}`（主机要求结果必须来自事件流同一 Peer；沿用主 RPC Cookie 会得到 `gateway/interactions-forbidden`）。补充要求：拒绝当前操作，把「原请求 + 【补充要求】…」插入队列最前，当前回合结束时由队列自动重试。
5. 异常：事件流断开/重连失败发送 `Disconnected`；App 清理待确认弹窗与 Cookie，3 秒后重连；未知 waterfall（如 ask_user_question）由 RMAT 回传 `next` 委托其它 answerer，不阻塞主机。

### 5.7 系统监控

- `sysmon::spawn_monitor` 每秒采样并发送 `SystemMetrics`：
  - CPU 温度：`read_hwmon_sensors` 读取 `/sys/class/hwmon`（coretemp/k10temp/zenpower/cpu_thermal 等），优先 Package/Tctl/Tdie/Tccd/CPU/SoC 标签，否则取最高值；缺失时回退 `/sys/class/thermal`（x86_pkg_temp → cpu/soc/package → acpitz）；
  - 硬盘温度：`read_hwmon_sensors` 读取 NVMe（Composite 标签）或 drivetemp（temp1）等传感器，多盘取最高值；缺失时回退 thermal_zone 中 nvme/disk/ssd 类型；无传感器为 `None`（UI 显示 `—`）。
  - CPU：读取 `/proc/stat` 首行与上次差分计算使用率；
  - 内存：`/proc/meminfo`（MemAvailable 优先）；
  - 磁盘：Unix `statvfs`（主目录所在文件系统，label 为 `~` 或 `/`）；
  - GPU：异步 `nvidia-smi --query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu --format=csv,noheader,nounits`（1.5s 超时，解析 name/利用率/显存/温度）。
- `ui/mod.rs` 侧栏 Logo 下方绘制监控条（标签 + 方块进度条 + 数值，阈值变色）；CPU 与磁盘行右侧带温度列（`metric_row_temp`，≥70°C 琥珀、≥85°C 红、无传感器 `—`）；高度 <40 时 Logo 收缩为单行，监控区保留；窗口宽度/高度不足时侧栏隐藏（Ctrl+B 可切换）。

### 5.8 重命名与聊天导出

- 重命名（`app/session_ops.rs`）：`/rename [名称]` 直接调用 `rename_with_title` 或 `/rename` 打开 `OverlayKind::Rename`；本地会话更新 `Session.title` 并保存；DSH 在线调用 `session/rename`（事件 `DshRenameDone` 处理成功/回滚），离线只改缓存并提示。
- 导出（`/save [路径]` 或 `OverlayKind::Save`）：`export::resolve_export_path` 解析 ~/相对/绝对/目录/无扩展名路径；`export_chat_to_path` 按扩展名渲染 Markdown/JSON/纯文本并以 0600 原子写入；DSH 在线时任务先 `load_session(sid, 200)` 再导出，失败回退缓存；`Exported` 事件提示实际路径。
- 保存弹层字段：可编辑路径（InputEditor）、包含思考过程/工具调用摘要开关、保存按钮；支持粘贴、Ctrl+U、Ctrl+S。

### 5.9 历史聊天记录与 DSH 缓存

- 同 v0.2：`Session.backend` 区分后端；DSH 缓存以远端 session id 为本地 id；`F3` 支持预览、打开、新建、刷新；离线可打开缓存；DSH 载入 40 条/导出 200 条消息。
- **按当前模型隔离**：`rebuild_history_entries` 通过 `history_session_matches_active_model(backend, model)` 仅保留当前活动模型（`active_model_key()`）的会话：本地会话要求 backend 相同且 `session.model == active_model_id_for_history()`；DSH 缓存/远端按当前 DSH 模型匹配（忽略 `@effort`，旧会话 model 为空或无模型时归入当前 DSH 后端）；远端 DSH 列表仅当前后端为 DSH 时合并；未记录模型的旧会话归入同后端。新建项标题与详情带当前后端/模型；项目统计与项目筛选都基于当前模型的条目。
- **跟随模型/会话切换**：`refresh_history_entries_following_current()` 重建历史列表，并在 Sessions 弹层打开时优先选中当前会话（无 current 时保留原选中或新建项；保留当前 all-projects 范围）。`switch_to_model`、`switch_backend_internal`、`apply_picker_selection`（本地/提供方/DSH 模型）、`load_local_session`、`new_local_session`、`clear_local`、`new_dsh_session`、离线/在线 DSH 会话切换、`DshLoaded`、`DshSessionCreated`、`DshSelectModelDone` 均调用刷新；模型选择器切换本地/提供方模型时会把当前有内容会话按新模型保存后刷新范围，DSH 切换保存缓存并按新模型刷新；切换模型时清空项目筛选。

### 5.10 用量与余额

- 同 v0.2：`session_token_totals`/`dsh_remote_token_totals`/`cached_backend_token_totals`；`F8` 触发 DSH `account/*` 与提供方余额刷新；金额最多 4 位小数；token 使用 k/M/B。

### 5.11 Strata 控制面

- 同 v0.2：`discover`、`probe`、`runtime start/stop/restart/verify`；运行时由 Strata 托管。

### 5.12 退出确认（仅 /quit）

- 退出只能由命令行输入 `/quit`（命令菜单选择亦可）触发 `request_quit`；`Ctrl+Q` / `Ctrl+C` / `Ctrl+D` 均不再退出（前两者/空输入时提示使用 /quit；Ctrl+D 仅删除字符）。空闲且无队列/待审批时直接置 `should_quit`。
- 若模型正在运行（本地流或 DSH 回合）、队列非空或存在待确认审批：打开 `OverlayKind::Quit`（标题「退出 RMAT · 模型正在运行」），期间暂停队列（记录 `quit_prev_queue_paused`），防止当前请求结束后继续派发下一条；待确认审批只入队不抢占弹窗。选项：
  1. **停止模型并退出**（无运行模型时为清空队列并退出）：清空队列/审批；本地生成调用 `cancel_local` 标记为已取消后 `should_quit`；DSH 调用 `stop_dsh_for_exit`：中止本地轮询任务、保存缓存、异步请求 `session/cancel`（最多等待 2 秒），完成后发送 `AppEvent::QuitAfterStop` 再退出（`quit_waiting` 期间显示等待弹层）。
  2. **直接退出**：不发送取消请求，直接 `should_quit`；本地流在 `shutdown` 中止并标记中断，DSH 远端回合可能继续运行。
  3. **取消**：关闭弹层，恢复原队列暂停状态与待确认审批（必要时自动派发下一条）。
- `tui.rs` 检测到 `should_quit` 后调用 `App::shutdown` 退出；外部 shell 命令/kill 仍可结束进程（非应用内退出路径）。

### 5.13 项目地址与项目会话

- 数据：`Session.project_path`（本地会话与 DSH 缓存持久化，旧数据缺省为空）；App 维护 `dsh_project_path`（当前/待创建 DSH 会话项目）、`history_project_filter: Option<String>`（None=全部；Some(path) 精确筛选，Some("") 表示未设置项目）、`project_entries`（全部项目 + 各项目分组）、`projects_selected/scroll` 与 `projects_editor`。
- 设置：`/project <路径>` 调用 `set_current_project_path`（规整空白、非根路径去末尾 /）；本地会话更新 `local_session.project_path` 并在有内容时保存；DSH 更新 `dsh_project_path`，有活动会话时保存本地缓存；新 DSH 会话发送首条消息时若 `dsh_project_path` 非空则作为 `session/create` 的 `cwd`（否则回退 permissions.workspace/dsh.default_cwd）；已有 DSH 会话加载时从缓存或 summary.cwd 恢复项目；`DshSessionsRefreshed` 在项目为空时补入远端 cwd，不覆盖非空本地标记。
- 分组与筛选：`rebuild_history_entries` 先按当前模型隔离历史，再为每条 HistoryEntry 写入 `project_path`（本地缓存、DSH 缓存/远端 cwd、新建行），同时按当前模型的非 new 条目统计 `project_entries`（All 行 + 各项目 count/latest/current，当前项目若无会话也保留 count=0）；若 `history_project_filter` 为 Some，则 `history_entries` 仅保留精确匹配的非 new 条目。项目选择器标题显示「当前模型」。`open_history_overlay`（F2 当前模型+当前项目历史；旧 F3 历史）清空筛选；`open_model_sessions_overlay`（F3 模型会话）显示当前模型全部项目会话；项目选择器 Enter 调用 `open_history_overlay_for_project` 设置筛选（切回当前项目模式）；历史界面 P 调用 `open_project_overlay` 切换项目。
- 项目选择器（`OverlayKind::Projects`）：`draw_projects` 显示当前会话项目 + 编辑态 + 项目列表（truncate_path 保留路径末尾）；按键 ↑↓/PgUp/PgDn/Home/End 选择、Enter 查看筛选历史、E 编辑当前项目、S 设为当前项目、R 刷新（本地会话 + DSH 会话列表重建）、Esc 关闭。项目编辑态使用单行 InputEditor（禁止换行，支持粘贴）。
- 继承：`new_local_session` 继承当前 `local_session.project_path`；`new_dsh_session` 保留 `dsh_project_path`；`clear_local` 只清对话保留项目；`Session::dsh_cache` 空项目参数时保留已有缓存项目路径。
- UI：侧栏高度 ≥34 时显示「项目 · <当前项目或未设置>」（`truncate_path` 保留末尾）；历史预览显示 `项目：<路径>`；项目选择器列表显示会话数/最近时间/当前会话/筛选中；`/status` 输出当前项目。

### 5.14 思考折叠、历史对话定位与工具调用面板

- 状态：`app/thinking.rs` 维护 `expanded_thinking: HashSet<String>`（手动/历史定位展开的已完成思考消息 ID）、`highlight_thinking: Option<String>`、`think_scroll_to_focus: bool`、`pending_thinking_focus`（DSH 历史加载后待定位）、`rounds_entries/selected/scroll`。切换/新建/清空/加载会话时 `reset_thinking_view` 清空这些状态并重置滚动。
- 自动折叠：思考卡片以助手消息为单位，关联其前一条用户消息作为需求。本地消息 `pending` 期间实时展开；本地完成后 `LocalDone` 移除该消息的 expanded 标记，消息不再 pending → 折叠，只渲染需求行与「已折叠」状态。DSH 消息到达时已提交完成，默认折叠；合并模式只在 `pending` 或 expanded 时渲染思考正文。`Alt+T`（`toggle_thinking_fold`）在最近已完成/高亮思考项上切换 expanded 并设置高亮与滚动定位。
- 历史对话：`rebuild_rounds_entries` 将当前会话按用户需求分段，收集每段之后的思考助手消息 ID（及模型）；`open_rounds_overlay` 默认选中当前高亮所属需求或最后一轮；`apply_rounds_selection` 展开该需求全部思考项、设置 `highlight_thinking` 为第一个思考项、`think_scroll_to_focus=true`、显示思考窗格并关闭弹层。
- 历史会话定位：`apply_history_selection` 本地分支加载后调用 `focus_first_thinking_on_open`；DSH 在线分支重置视图并在 `DshLoaded` 事件中若 `pending_thinking_focus` 则定位第一条有 reasoning 的助手消息；离线 DSH 缓存分支直接定位；F3 普通打开清除项目筛选。定位后展开并高亮该卡片。
- 渲染：`build_thinking_transcript` 生成卡片行并返回高亮卡片起始行号；卡片头依次为标记、需求（多思考项标注 需求·i/n）、状态（思考中 / ▾已展开 / ▸已折叠 / ★高亮·展开 / ★高亮·折叠）、时间、模型；需求行按宽度折行；展开时渲染思考正文（前缀 │）或「正在思考…」；高亮卡片背景为 panel_alt 并填满整行。`draw_split_transcript` 在 `think_scroll_to_focus` 时按高亮起始行计算 `think_scroll`（top = min(highlight_start, max_scroll)），实现自动滚动到最开始思考项。
- 右栏分栏：右栏垂直拆分为上方思考窗格（Min 2）与下方工具面板（无工具 4 行；有工具按 `2*count+2` 动态 5–12 行，保留思考窗格空间）。工具面板始终渲染，空时显示「暂无工具调用」（生成中显示提示）。
- 工具模型：`ToolCallInfo`（`name/summary/is_error/call_id/status/args/output/started_at/finished_at`）与 `ToolCallStatus`（Running/WaitingApproval/Completed/Failed）；`messages_from_dsh_events` 解析 assistant tool-call 块（id/name/arguments）、tool/call（callId/name/arguments/time）、tool/result（toolCallId/isError/error.reason/content/time），合并到所属消息，孤立 tool/call 挂到最后助手消息。`collect_tool_views` 结合 `approval_queue` 匹配 call_id/工具名推导「等待审批」，回合已结束但状态仍为 Running 标记「未完成」；状态进度为等待审批 35%、执行中 65%、完成/失败 100%，耗时用事件时间戳与 `now_millis` 计算。`build_tool_lines` 每工具两行（名称/状态/进度条/百分比/耗时 + 参数与结果/错误摘要），`draw_tools_pane` 自动滚动到最新调用。
- UI 弹层：`OverlayKind::Rounds`（`draw_rounds`）为左右两栏历史对话选择器（左侧需求/时间/思考数/模型，右侧需求全文与首项思考节选），Enter 调用 `apply_rounds_selection`；`Alt+H` / `/rounds` 打开。帮助弹层新增「思考过程折叠、历史定位与工具调用」章节。

### 5.15 需求提交时间与总耗时

- 模型：`Message` 新增 `total_elapsed_ms: Option<u64>`（仅用户需求消息写入；旧数据缺省）。`RequestTiming { submitted_at, elapsed_ms, running }` 与 `request_timing / request_total_elapsed_ms` 统一计算展示：优先持久化值；进行中的最后一条用户需求按 `active_started_at`（或 created_at）到 `now_millis()` 实时计算；旧会话单助手使用 `stats.elapsed_ms`，步骤级会话使用该需求之后到下一需求前的助手/工具最大时间戳差。
- 提交与排队：`App.active_request_submitted_at` 记录当前请求原始提交时间（含排队等待）；`pending_submission_at` 由 `dispatch_next_queued` 在派发队列项时设为 `QueueItem.created_at`，`next_user_message` 消费并生成带原始提交时间的用户消息；普通提交使用 `now_millis()`。`QueueItem.created_at` 为入队提交时间，固定区与队列弹层实时显示已等待时长。
- 完成与取消：`LocalDone` 与 `DshTurnFinished` 调用 `record_request_elapsed` 将最后一个用户消息的 created_at 对齐提交时间并写入 total_elapsed_ms，同时清空 active 计时；`cancel_local` 立即记录；`cancel_dsh` 先记录并把 (提交时间, 耗时) 暂存 `pending_cancel_timing`，`DshCancelDone` 用服务器重新载入的消息替换后回填到最后一个用户消息；`DshTurnUpdate` 每次替换 dsh_messages 后把活跃需求的用户消息 created_at 对齐 active 提交时间，避免被服务器事件时间覆盖。
- 展示：`build_user_message` 头部显示 `提交于 MM-DD HH:MM:SS · 总耗时 X`（进行中标注「（进行中）」）；思考卡片头显示 HH:MM:SS 与总耗时；历史对话选择器左列/右侧预览、F3 历史预览显示提交时间与耗时；队列固定区每行右侧显示提交时间/等待（窄屏降级为仅时间），队列管理详情显示完整提交时间与已等待；Markdown/纯文本导出在用户需求前/后写入提交时间与总耗时，JSON 保留 created_at/total_elapsed_ms。时间格式 `format_clock_secs / format_timestamp_secs` 与耗时格式 `format_duration_ms` 位于 config.rs。

### 5.16 启动自动恢复、项目目录存储与文件保存

- 状态恢复：`Paths::workspace_file()` 指向数据目录 `workspace.json`（0600），`WorkspaceState { backend, local_session_id, local_project_path, dsh_session_id, dsh_project_path, dsh_title, updated_at }`。`app/restore.rs` 的 `build_restore_plan` 在 App::new 中读取状态并优先恢复保存的后台/会话/项目/DSH 缓存；若保存的是自定义提供方，则沿用 `pending_initial_provider` 在探测完成后切换并恢复；若提供方被禁用/不存在则回退。`save_workspace_state` 在 shutdown、保存本地会话/DSH 缓存、切换后端/会话、项目变更、DSH 创建/载入/重命名、离线打开历史等路径写入状态。
- 退出保存：`shutdown` 中止后台任务、记录当前请求截至退出的耗时（若仍在生成）、保存本地会话/DSH 缓存、输入历史与 `workspace.json`；直接退出后重启可恢复已知消息，DSH 连接后从远端刷新。DSH 从远端重新载入或轮询刷新消息时，`carry_user_request_timing` 按内容/顺序把本地提交时间与总耗时复制回新的用户消息，避免丢失计时；`DshLoaded / DshCancelDone / DshTurnUpdate` 均调用。
- 项目路径与目录：`config::real_project_path` 展开 `~`/相对路径、词法折叠 `./..`、解析软链接并返回系统真实绝对路径；设置时立即创建真实项目目录，界面/会话 JSON/`projects.json`/工作目录/本地工具统一使用该路径。`SessionStore` 的 `projects.json` 登记表记录真实项目根；`ensure_project` 创建 `<项目>/.rmat/sessions`；`save` 严格写入项目目录（未设置项目则全局 sessions）并清理旧项目/全局副本；`load / list_sessions / delete` 扫描全局 + 所有登记项目目录并按 ID 去重；`load_from_project` 支持按状态文件项目地址提示读取；`register_project` 登记真实路径。
- 导出项目约束：`export::resolve_export_path_in_project` 在项目已设置时创建项目根、默认 `<项目>/.rmat/exports`、相对路径基于项目根、绝对路径必须落在项目内；`lexical_normalize` + `ensure_export_within_project` 校验词法路径与最近已存在祖先的真实路径（防 ../ 与软链接逃逸）。未设置项目时复用原 `resolve_export_path`。`open_save_overlay / spawn_export` 使用当前会话项目地址。
- 项目变更：本地会话切换项目时 `save_local_session` 触发 `SessionStore::save` 迁移文件并删除旧副本；DSH 会话切换项目地址时禁止在运行/载入中修改，先 `save_dsh_cache` 保存旧项目缓存，再清空活动会话/dsh_messages，下一发送在新项目真实路径作为 cwd 创建新 DSH 会话（旧会话保留在历史）。`set_current_project_path` 先调用 `real_project_path(raw, true)` 创建真实目录并解析路径（失败则提示且不改项目），再校验 `ensure_project`。
- UI：`monitor_lines` 末尾新增「当前时间 MM-DD HH:MM:SS」实时行；思考窗格下方工具面板宽度沿用右栏宽度，高度按 `tool_views.len()*2+2` 自适应（空时 4 行），受右栏保留思考窗格最小高度（6 行或半高）约束，超出时内部滚动到最新。

### 5.17 窗格焦点、滚动、滚动条、内容统计与历史/命令弹层

- 焦点：`PaneFocus { Input, Results, Thinking, Tools, Terminal }`（默认 Input）；焦点切换使用 Alt+1/2/3/4（可配置）或鼠标点击（`Shift+←/→` 已取消，不切换焦点也不移动光标）；系统终端通过 Alt+4 或点击进入。焦点窗口边框高亮且标题带 ▶ 标记，输入框聚焦时标题同样带 ▶；三个内容窗口按 Esc 回到输入框（不清空输入/不取消生成），系统终端内 Esc 透传给 Shell，输入字符/回车/退格等编辑键自动回到输入框。
- 滚动/选择：焦点在 Results 时普通 ↑/↓ 调用 `scroll_focused_pane` 滚动；焦点在 Thinking/Tools 时 ↑/↓ 改为逐项选择光标（Enter 详情），PageUp/PageDown 仍可滚动对应窗格；焦点在 Terminal 时按键全部交给 PTY Shell（PageUp/PageDown 仅在普通屏幕滚动回滚缓冲）；`Alt+1/2/3/4` 可配置聚焦各窗口；焦点在输入框时 ↑/↓ 移动光标。PgUp/PgDn、Ctrl+PgUp/PgDn、Ctrl/Alt+Home/End 保留。
- 历史输入弹层：`OverlayKind::InputHistory`（`draw_input_history`）列出 `app.input_history_entries`（由 `history_input_records` 过滤出的历史用户输入文本，**不包含任何斜杠命令**，最新在前，左侧列表 + 右侧完整内容预览；预览可 PgUp/PgDn 滚动）；输入框焦点下 `Alt+↑`（或 `Shift+↑`）打开；↑↓ 选择、Enter 调用 `editor.set_text` 复制完整内容到输入框（不执行）、Esc 关闭。字段 `input_history_selected/scroll/preview_scroll`。
- 所有命令弹层：`OverlayKind::Commands`（`draw_commands`）列出全部 `COMMANDS`（usage/desc），↑↓/PgUp/PgDn/Home/End 选择，Enter 清空输入并以空参数执行选中命令（可打开其它弹层或执行动作），Esc 关闭；字段 `commands_selected/scroll`。
- 统计与滚动条：`render_scroll_pane` 裁剪尾部空行后以 `content_line_stats` 统计总行数与非空白字符数，标题为「base · 行 N · 字 M · X tok」；左窗格 token 为 `TokenTotals::from_messages(messages).total_tokens`，右窗格 token 为 `thinking_tokens`（带思考助手消息 `completion_tokens.or(total_tokens)` 之和）。`draw_scrollbar` 在右边框列绘制轨道与滑块（溢出时按 top/total/visible 计算位置，不足一屏显示完整滑块）；工具窗格溢出时同样绘制。工具高度仍按 `2*count+2` 自适应并受思考窗格最小高度约束。

### 5.18 系统终端（真实 PTY + vt100）

- 状态：`TerminalPane { started, exited: Option<Option<u32>>, scroll, cwd, cols, rows, pushed_error, parser: Option<vt100::Parser>, writer, master, child }`；依赖 `portable-pty`（分配 PTY、resize、spawn 子进程）与 `vt100`（解析终端屏幕、备用屏幕、光标、颜色与 4000 行回滚）。`Drop` 与 `App::shutdown` 杀死子 Shell 并释放 writer/master；启动失败信息经 `pushed_error` 提示。
- 启动：聚焦 Terminal 时由 `draw_terminal_pane` / `handle_terminal_key` 惰性调用 `ensure_terminal_started`；`TerminalPane::start` 选择当前系统登录 Shell（Unix 读取环境 `$SHELL` 并校验存在，回退 /bin/bash、/bin/zsh、/bin/sh，带 `-l`；Windows 使用 COMSPEC），设置 `TERM=xterm-256color`、`COLORTERM=truecolor` 与 cwd，打开 PTY（默认 24×80，绘制时改为窗格内尺寸），克隆 reader 并启动后台线程循环读取字节发送 `AppEvent::TerminalBytes`，EOF 后发送 `AppEvent::TerminalExit`。
- 事件与渲染：`handle_terminal_bytes` 把字节喂给 `vt100::Parser::process` 并维持回滚偏移；`handle_terminal_exit` 标记退出状态。`draw_terminal_pane` 聚焦时先 resize（`parser.set_size` + `master.resize` 触发 SIGWINCH），逐行逐列读取 `screen.cell`（跳过 wide continuation，保留宽字符、前景/背景 16/256/RGB、粗体/暗色/斜体/下划线/反显、隐藏光标与光标位置）；聚焦且未滚动时以反色块绘制光标；未启动显示占位说明；退出后标题显示退出码并提示 Enter 重启。终端按键/输出不写入会话文件，回滚不持久化。
- 输入与按键：焦点在 Terminal 时所有按键（含非 ASCII/IME 字符，即使附带 Ctrl/Alt/Shift 修饰）经 `handle_terminal_key` 交给 `encode_terminal_key`：Ctrl+字母转 ASCII 控制码（Ctrl+C=3、Ctrl+D=4、Ctrl+L=12 等），Enter=CR，Backspace=0x7f，Tab=TAB / Shift+Tab=ESC[Z，方向键按应用光标模式发送 ESC[A..D 或 ESC OA..D，Home/End/Delete/Insert/PageUp/PageDown/F1-F12 发送标准 xterm 序列，Alt+字符加 ESC 前缀，普通/中文 UTF-8 原样发送；焦点离开 Terminal 使用 Alt+1..4 或鼠标点击（Shift+←/→ 已取消），Esc 透传给 Shell。粘贴走 `paste_bytes`：bracketed paste 模式包裹 ESC[200~…ESC[201~，否则把换行转 CR；非 ASCII 直接写入 PTY。PageUp/PageDown 在普通屏幕（非备用屏幕）映射到 `scroll_by(±10)`（调整 `screen.set_scrollback`），备用屏幕/全屏程序时透传；鼠标滚轮同滚动回滚。
- 尺寸、cwd 与生命周期：`draw_wide_main` 左列 55% / 右列 45%；`draw_right_column` 在 `pane_focus == Terminal` 时用 `Clear` 后在整列右列绘制终端，失焦恢复三窗格默认分栏（Thinking/Tools 同样整列展开，Results 占满左列）。`sync_terminal_cwd` 在会话/项目切换时调用 `TerminalPane::set_cwd`：更新 cwd；若 Shell 已启动且未退出则发送 `cd -- <shell_quote(cwd)>`。Shell 退出后 `exited` 置位，聚焦按 Enter 调用 `restart_terminal` 重启。标题显示 shell 名、cwd 或已退出状态。

### 5.19 本地模型工具调用与真实项目路径

- 项目路径真实化：`config::real_project_path(raw, create)` 展开 `~`/相对路径、用 `normalize_path_lexically` 折叠 `.`/`..`，按需 `create_dir_all` 并 `canonicalize` 解析软链接，返回系统真实绝对路径；`App::set_current_project_path` 以 create=true 调用并保存/显示真实路径；`restore`、`SessionStore::read_session_file`、`remember_project`、`target_dir` 与 `ensure_project` 同样规整/规范化，项目目录在设置或恢复时自动创建，项目注册表只记录真实绝对路径。
- 协议扩展：`openai.rs` 新增 `ChatToolCall { id, name, arguments }`、`ChatOutcome.tool_calls`、`ChatCollector::merge_tool_calls` 累积 SSE `delta.tool_calls` 与非流式 `message.tool_calls`；`build_request_body_messages` 支持原始消息数组（assistant `tool_calls` / tool 角色）与 `tools`/`tool_choice=auto`；`stream_chat_messages` 在提供方以 HTTP 400/422 拒绝 tools 字段时自动去掉 tools 重试一次。
- 工具与状态：`app/tools.rs` 定义 6 个本地工具 `list_dir`/`read_file`/`write_file`/`edit_file`/`run_command`/`update_plan`；`send_openai_like` 在系统提示写入当前项目真实绝对路径与「必须调用工具真正写入磁盘」要求，并按 `agent_mode` 追加 Agent 自主规划/验证要求、列出已挂载 MCP 工具；以 `LocalToolTurn { endpoint, seq, api_messages, tools, pending_calls, current_call, iterations }` 保存工具回合上下文。本地工具路径经 `resolve_tool_path` 做词法 + 软链接 containment 检查，限制在项目真实目录内；普通模式最多 16 轮、Agent 模式 32 轮。
- 回合流转：`LocalDone` 收到 `tool_calls` 时为每个调用生成全局唯一 `local-<uuid>` ID、写入 `ToolCallInfo`（Running），把 assistant tool_call 消息写入 `api_messages`，随后 `process_next_local_tool` 逐个处理；Read 工具直接同步执行；Write/Exec 按审批策略请求审批（`ApprovalPrompt.local_call_id` 入队并弹出 Confirm，标题「本地模型工具审批」）；`run_command` 通过 `tokio::task::spawn_blocking` 执行并发送 `AppEvent::LocalToolDone`；结果写入 `ToolCallInfo` 与 tool 角色消息，全部完成后创建新的 pending assistant 并 `spawn_local_round` 继续下一轮，最多 `MAX_LOCAL_TOOL_ROUNDS=16` 轮。`cancel_local` 清理回合并把未完成工具标记 Failed。
- 审批交互：`resolve_front_approval` / `submit_approval_supplement` 对本地调用分别执行 `resolve_local_approval`（允许则该轮次执行并继续；拒绝/补充要求则把错误与补充文本作为 tool 结果回传模型调整重试，不插入队列）；`clear_pending_approvals` 只清理 DSH 审批，保留本地审批；本地审批完成/取消后清理 `local_call_id` 项。
- 项目存储：`SessionStore::target_dir` 对项目路径做 `canonicalize` 后写入 `<项目>/.rmat/sessions`；`read_session_file` 读到旧路径时也规整为真实路径；`projects.json` 只记录真实绝对路径。

### 5.20 中文输入法、粘贴与鼠标

- 终端查询应答：`TerminalPane::process` 在 `vt100` 解析输出后扫描本批次字节中的终端查询并由 `terminal_query_responses` 生成回复，通过 `send_bytes` 写回 PTY：`ESC[6n` → `ESC[row;colR`（crossterm/rtop 光标位置查询）、`ESC[?6n` → 私有 CPR、`ESC[5n` → `ESC[0n`、DA1 `ESC[c/`ESC[0c` → `ESC[?1;2c`、DA2 `ESC[>c/`ESC[>0c` → `ESC[>0;1;0c`、`ESC[18t` → `ESC[8;rows;colst`、Kitty 标志 `ESC[?u` → `ESC[?0u`、XTVERSION → RMAT。解决 rtop 等程序 “I/O error: cursor position could not be read” 及退出后 Shell 状态异常。
- IME：`tui.rs` 不再 Push/Pop `KeyboardEnhancementFlags`（CSI u），恢复传统 UTF-8 输入通道，避免 foot 等终端在中文输入法模式下把 IME 提交编码为扩展序列/仅释放事件而丢失；`handle_editor_key` 对非 ASCII `KeyCode::Char(c)` 无论是否带 Ctrl/Alt/Shift 修饰都直接插入当前输入框或系统命令行（命令行保持焦点，主输入框自动切回 Input）。bracketed paste 仍启用；`handle_paste` 对命令行把换行转空格。
- 鼠标捕获：`tui.rs` 启动时 `EnableBracketedPaste + EnableMouseCapture`，退出/失败清理时 `DisableMouseCapture` 后恢复；事件循环把 `Event::Mouse` 交给 `app::mouse::handle_mouse`。`UiRects`（results/thinking/tools/terminal/input/queue）在每帧 UI 绘制时登记；左键点击命中窗格/输入框切换 `PaneFocus`（终端聚焦自动展开，点击排队区打开 F10；输入框滚动条区域点击/拖动滚动；点击输入文本区恢复光标跟随）；滚轮命中输入框时滚动输入视口（±3 行），否则按指针命中的窗格滚动对应变量 ±3 行，弹层打开时按 `OverlayKind` 滚动 help/history_preview/picker/backend/projects/rounds/input_history_preview/commands 等字段。

### 5.21 Agent 模式、编程助手与 MCP

- Agent 模式：`app.agent_mode`（默认关闭）、`agent_plan: Vec<String>`；`/agent` 切换、`on/off/status` 控制、`/agent <任务>` 开启并提交；`max_local_tool_rounds` 返回普通 16 / Agent 32；`local_tool_system_prompt(root, agent_mode)` 在 Agent 模式追加 update_plan 规划、自主多步工具调用、构建/测试验证与报告要求；`update_plan` 工具归类为 Read（不弹窗）、解析 steps 并写入 `agent_plan`、输出计划文本；输入框标题显示 `· Agent N步`。`/code`、`/explain`、`/review`、`/fix`、`/test` 通过 `execute_coding_command` 包装提示并调用 `submit_command_prompt`（忙碌时入队）。
- MCP 配置：`McpServerConfig { name, enabled, transport("stdio"/"http"), command, args, env, url, headers }` 位于 `Config.mcp_servers`；`app.mcp_servers: Vec<McpServerState>` 保存每个服务器的 `McpStatus`、工具列表（`McpToolInfo { name, description, parameters }`）与错误；`App::startup` 调用 `refresh_mcp_servers` 并发执行 `mcp::discover_tools`，`AppEvent::McpDiscovered` 回填状态/工具并 toast。
- MCP 协议：`src/mcp.rs` 实现 `StdioClient`（子进程 stdin/stdout 换行 JSON-RPC，`initialize` → `notifications/initialized` → `tools/list` 分页 → `tools/call`，30 秒超时，kill_on_drop；每次发现/调用独立子进程）与 HTTP（POST JSON-RPC，JSON 或 SSE `data:` 解析，`Mcp-Session-Id` 会话头，自定义 headers，`Connection: close`）；`config::McpServerConfig` 在 `Config::load` 中 normalize 并过滤空名称。
- 工具注入与执行：`local_tools_with_mcp` 把 Ready 服务器的工具以 `mcp__<sanitized server>__<sanitized tool>`（≤64 字符）追加到本地工具列表；系统提示列出可用 MCP 工具；`find_mcp_tool` 按全名反查配置与原工具名；`local_tool_category` 用原工具名调用 `permissions::classify_tool`；本地工具循环对 MCP 工具按类别/审批策略处理（Read 自动允许，其他按 `ask/auto_allow/auto_deny`），批准后 `spawn_local_mcp_call` 异步执行并通过 `AppEvent::LocalToolDone` 回填工具面板与下一轮模型对话。
- MCP 管理命令：`/mcp`（状态/工具列表写入会话）、`refresh`、`call <server> <tool> [JSON]`（保留 JSON 原文，结果经 `AppEvent::McpCallDone` 写入系统消息）、`add`（解析 stdio/http 并写配置）、`remove/enable/disable`、`help`；`handle_mcp_discovered` / `handle_mcp_call_done` 在 `events.rs` 中分发；`/status` 输出 Agent 模式、计划步数与 MCP 状态。

### 5.22 附件上传、上下文用量与压缩

- 数据模型：`model.rs` 新增 `AttachmentKind { Image, Audio, File }` 与 `Attachment { id, kind, name, mime, size_bytes, path, data_base64, text }`；`Message.attachments: Vec<Attachment>`（serde default，旧会话兼容）。图片/音频/二进制以 base64 存储，文本类文件存储内联 `text`（上限 20 万字符），单文件上限 12 MiB、待发送最多 8 个。
- 附件命令与队列：`/attach <path>|list|clear|remove <N>`（别名 `/upload`）由 `app/context.rs` 实现；相对路径基于当前项目真实目录；输入框焦点 `Alt+→` 打开 `UploadPicker`（文件/图像/音频）→ `AttachPath` 路径输入面板（支持多行多个路径），`load_attachment_for_staging` 校验类型/`submit_attach_paths` 加入 `pending_attachments`；`pending_attachments` 在 `send_openai_like`/`send_dsh` 创建用户消息时取出并写入 `Message.attachments`；队列 `QueueItem.attachments` 保证忙碌时附件随排队请求派发/失败回滚；UI 输入框标题显示附件数量，用户消息下方显示 `📎` 摘要。
- 多模态请求：`Attachment::content_parts` 生成 `image_url`（data URL）、`input_audio`（mp3/wav base64+format）、`file`（filename+file_data data URL）或文本片段；`App::build_local_api_messages` 取代原 `history_to_turns_budget` 构造本地 API 消息，用户消息带附件时输出 content 数组（含附件元数据文本 part），保留最近消息预算、压缩摘要 system 消息与工具循环上下文；DSH 仍走文本接口（文本附件拼接正文，二进制仅拼附件说明）。
- 上下文用量：`App::context_usage() -> ContextUsage { used, configured }` 实时估算；`configured` 按本地 `effective_context_budget(model/server ctx)` 或 DSH `params.context_budget`；`used` = 系统提示 + 工具 schema（含 MCP） + 活跃消息内容/压缩摘要/工具调用/附件估算（图片/音频各 512）；`draw_header` 显示 `ctx 已用/设定 (百分比)`（70% 黄/90% 红）；`/context`（/ctx）输出详细用量；`/status` 同步输出。
- 上下文压缩配置：`ContextConfig { auto_compact: bool (默认 true), auto_compact_threshold: u8 (默认 80，clamp 30–95), keep_messages: usize (默认 6，clamp 2–40) }` 存于 `Config.context: [context]`，旧配置缺省自动补默认值，`Config::load` 调用 `ContextConfig::normalize()`；命令修改后 `persist_config()` 写回。
- 上下文压缩核心：`compact_messages_inner(keep, max_summary_chars)` 把较早消息压缩为 `【上下文压缩摘要】` 系统消息（用户需求/附件、助手结论、工具调用状态/摘要/参数/输出短摘要、旧摘要合并）；摘要构建循环丢弃更早摘要条目直到 `estimate_tokens(summary) < older_tokens`；新消息序列写入本地会话或 DSH 本地缓存并保存；本地 `build_local_api_messages` 仅把以该前缀开头的 System 消息作为 `system` 送入模型，普通提示与 `【自动压缩】` 提示不入模型上下文。
- 自动压缩（仅本地 Strata / 自定义提供方；DSH 远端管理上下文不自动压缩）：`App::maybe_auto_compact_local(prompt_budget)` 在 (a) `send_openai_like` 加入新用户消息后、构建 API 消息前，以及 (b) `handle_local_done` 最终成功回合（无待续工具）写入助手回复后调用；阈值 = `prompt_budget * auto_compact_threshold / 100`，`context_usage().used` 达到阈值且消息数 > 2 时按 `keep_messages` 压缩，仍超阈值则再以保留最近 2 条压缩一次；成功时 toast「自动压缩上下文：约 X → Y tokens」并 `push_system_notice("【自动压缩】…")`；自动压缩前后会保存会话/刷新用量。
- 手动命令：`/compact`（/compress）默认使用 `[context].keep_messages`，支持 `/compact N` / `/compact keep=N`（2–40，单次覆盖）、`/compact status`、`/compact auto ...`；仅 `!any_generating() && queue.is_empty()` 时执行，消息不足时提示；DSH 手动压缩仅本地显示/缓存历史；`/autocompact [on|off|toggle|threshold <30-95>|keep <2-40>|status]`（别名 `/auto-compact`）开关/调整/显示自动压缩配置并持久化；`/context` 输出自动压缩状态、阈值提示线与手动/自动命令提示。
- 导出：Markdown/纯文本在用户消息后列出附件摘要；JSON 导出保留完整附件字段。

### 5.22b 本地模型联网开关与联网工具

- 状态：`App.network_enabled: bool` 默认 false，仅本次会话有效（不写入 config.toml）；`App::shutdown` 强制置 false 并清除密码输入。密码弹层状态：`network_auth_editor: InputEditor`、`network_auth_error`、`network_auth_submitting`、`network_auth_task`、`network_auth_seq`、`network_auth_return: Option<OverlayKind>`；新增 `OverlayKind::NetworkAuth` 与 `AppEvent::NetworkAuthChecked { seq, result }`。
- 入口：命令 `/network [on|off|status]`（别名 `/net`；`/network on` 在未开启时弹出密码面板，已开启只提示；`off` 立即关闭；`toggle`）；F9 权限面板新增状态行与 `n` 键（`toggle_local_network_from_ui`，开启返回 F9，关闭立即生效）。`/network status` 输出当前状态、工具与限制说明。
- 系统密码验证：`network_auth_key` 遮罩输入（`•`，支持编辑/粘贴，忽略换行）；Enter 调用 `submit_network_auth`，密码立即从编辑器移出并经 stdin 写入 `verify_system_password_with("sudo", ["-S","-k","-v"], password)`（`tokio::task::spawn_blocking`，不经过 shell 参数/日志/磁盘）；`-k` 忽略已有 sudo 缓存，确保每次从关闭到开启都真正重新验证；成功发送 `NetworkAuthChecked{Ok}` → 设置 `network_enabled=true`、追加【本地联网】系统提示并 toast，返回来源弹层；失败停留在密码面板显示错误（密码清空可重试）；Esc 或 Ctrl+C 取消并中止任务/递增 seq 使迟到结果失效；密码不写入历史/不持久化。
- 工具暴露与系统提示：`local_tool_schemas()` 保持 6 个基础工具；新增 `local_network_tool_schemas()`（`web_search {query,max_results 1-10}`、`web_fetch {url,max_chars 500-40000}`）；`local_tools_with_mcp()` 仅当 `network_enabled` 时追加；`send_openai_like` 与 `context_usage()` 都追加 `local_network_prompt(network_enabled)` 以保持上下文估算与真实系统提示一致。
- 联网门控（`network_tool_block_reason`）：关闭时不暴露 web 工具；即使模型历史/幻觉调用 web_search/web_fetch 也在审批前拒绝；拒绝网络类 MCP 与 HTTP/SSE MCP 服务器工具；`run_command` 通过 `command_requires_network` 启发式阻止常见联网命令（curl/wget/http/ssh/scp/git clone/fetch/pull/push/pip/npm/cargo install/apt/pacman/docker pull 等及含 http(s)/ftp/ws URL 的命令）；`process_next_local_tool` 与 `resolve_local_approval` 均复查，审批等待期间关闭联网后确认也会拒绝；网页工具仍为 Network 类别并走 F9 权限/审批。
- 工具实现：`spawn_local_network_tool` 用 `tokio::spawn` + 共享 `reqwest::Client` 异步执行，结果经 `AppEvent::LocalToolDone` 走既有工具完成流程并写入工具面板；`web_fetch` 限制 http/https、20s 超时、最多 2 MiB 响应与最大字符数，HTML 去除 script/style/noscript/标签并解码实体转文本；`web_search` 依次尝试 DuckDuckGo HTML 与 Lite，解析 result__a/result-link 与 result__snippet/result-snippet、解码 uddg 跳转链接，最多 10 条，失败回退提示用 web_fetch；输出标注外部不可信数据。
- 测试：`net::tests`（HTML 转文本/实体解码、DuckDuckGo 解析、URL scheme 校验、本地 HTTP web_fetch）、`network::tests`（stdin 密码验证成功/失败/空密码、联网命令识别、默认关闭+密码事件才开启+F9/命令开关+工具列表条件）；共 173 个单元测试；live 实测见 README。

### 5.22c 暂存附件列表面板（Alt+U）与按模型权限隔离（F9）

- 暂存附件面板：新增 `OverlayKind::StagedAttachments`、`OverlayShortcut::StagedAttachments` 与 `App.staged_selected`；输入框焦点按 `Alt+U`（经 `overlay_shortcut_target` 也可再按关闭为开关）打开面板；`handle_staged_attachments_key` 支持 ↑↓/jk/Tab/Home/End 选择、`x/X/Delete/Backspace/d/D` 删除选中（`remove_selected_staged_attachment`）、`c/C` 清空全部（`clear_staged_attachments`）、Esc/Enter/q 关闭；仅操作 `pending_attachments` 暂存项，不删除磁盘文件；输入框标题在有待发送附件时显示 `· 附件 N · Alt+U 列表`；`draw_staged_attachments` 显示类型/名称/MIME/字节数/估算 token/路径，自动滚动并支持空列表提示；`/attach` 添加提示附带 Alt+U 指引。
- F9 按模型隔离：Config 新增 `model_permissions`（BTreeMap；TOML 表 `[model_permissions."<active_model_key>"]`），F9/perm.rs 的预设、审批策略、类别开关、工作区编辑全部改为 `current_permissions_mut()`（首次修改复制全局 `[permissions]` 默认值）；`current_permissions()` 供 F9 渲染、`/status`、主界面摘要、`send_dsh`、并行 DSH 目标、多模型工作区构建、本地工具权限/审批与 DSH 审批事件使用；F9 弹层标题显示 `权限控制 · 当前模型专用 · 后端 · 模型` 及「仅当前模型生效」说明。切换模型/提供方后自动读取该模型独立权限；其他模型与全局默认保持不变；模型权限随 `persist_config` 保存并在 `Config::load` 规整。
- 测试：`staged_attachments_panel_alt_u_lists_deletes_and_clears`、`f9_permissions_are_scoped_per_model_and_persisted`、更新后的 `permissions_overlay_cycles_presets_and_persists`；共 173 个单元测试；live 实测 Alt+U 面板列表/删除/清空且磁盘文件保留；F9 在 MockA 禁用写入只写入其 `model_permissions` 条目，切换 MockB 后显示并保留各自独立设置。

### 5.23 多模型并行运行与模型状态面板

- 状态结构：`ModelRun { id, backend, label, model, prompt, status: ModelRunStatus(Running/Completed/Failed), content, reasoning, prompt_tokens, completion_tokens, total_tokens, tok_per_sec, started_at, elapsed_ms, error, finished_at }`；`App.model_runs: Vec<ModelRun>`、`model_run_seq` 与 `model_run_tasks: HashMap<u64, JoinHandle<()>>`（shutdown 与 `/parallel stop` abort）。`ModelStatusEntry { label, model, state, detail, tone: ModelStatusTone, busy, connected }` 为面板/报告共用行模型。
- 并行启动：`/parallel <任务>`（别名 `/multi`/`/broadcast`）调用 `execute_parallel_command` → `collect_parallel_targets`：本地 Strata（reachable 或 Running，当前模型/参数/API key）、所有已启用且 reachable 且有可用模型的自定义提供方（各自 provider_choices/default 模型）、已连接在线 DSH（后台 `create_session` + 应用 `dsh_preset` + `select_model` + `run_prompt_turn` 独立会话）；不可用项进入 skipped 列表并在 toast 展示。每个目标创建 `ModelRun` 并 `tokio::spawn`，通过 `AppEvent::ModelRunStream`（OpenAI SSE 增量/usage）、`ModelRunUpdate`（DSH 轮询内容/用量）、`ModelRunDone` 回传；与主会话 `local_task`、队列互不占用，可与主生成/其他并行任务同时运行。
- 实时 token：后台流式运行在无 usage 时用 `estimate_tokens(content+reasoning)` 估算（UI 显示 ≈），Usage 到达后更新 in/out/total；tok/s 运行中按 完成估算或 usage / 已耗时实时计算，完成后使用最终 completion_tokens / elapsed。主会话 Strata/提供方/DSH 行读取当前 pending assistant 的 stats 或流式估算、`current_request_text`、`active_request_submitted_at` 与 `context_usage`。完成后 `handle_model_run_done` 计算最终耗时/token/tok/s、调用 `prune_model_runs`（保留所有运行中 + 最近 6 条完成/失败）并把结果（>6000 字符截断）作为系统消息 `push_system_notice` 写入当前会话，toast 通知。
- 状态面板：`draw_wide_main` 在头部与主体之间按 `app.model_status_entries()` 数量与终端高度动态分配 2–4 行（高度 = 行数 + 2，最少 3，最多保留主体 8 行）绘制 `draw_model_status_panel`；标题「模型状态 · 已连接 N · 运行中 M」；条目按 运行中 → 已连接 → 并行完成 → 失败 → 其余 排序，活跃并行任务优先展示；每行图标/状态/模型/详情（任务、实时 token、tok/s、耗时、ctx）；超出显示「… 其余 N 项（/parallel status 查看）」。报告命令 `/parallel status`、清理 `/parallel clear`、取消 `/parallel stop`；记录不持久化。

### 5.24 项目对话明细文件夹

- 路径：`App::conversation_detail_dir` 生成 `<项目真实路径>/.rmat/conversations/<安全化会话ID>/`；未设置项目地址时回退 `<数据目录>/conversations/<会话ID>/`；DSH 使用 `dsh_active_session` 与 `dsh_project_path`。`SessionStore::ensure_project` 创建项目时同时创建 `<项目>/.rmat/conversations`。
- 写入：`App::write_conversation_detail` 分组消息（每个 Role::User 开启一轮，后续 assistant/system 归入该轮，前置系统提示单列），清理目录内旧 `*.md` 后原子写入 `conversation.md`（完整元数据 + 逐轮索引 + 全部轮次）与 `round-NNN-<需求slug>.md`（每轮单独文件，0600 权限）。每轮记录用户需求/提交时间/总耗时/附件元数据（名称/类型/大小/路径，不含二进制）、助手模型与 token/耗时统计、完整 reasoning、每个工具调用的名称/状态/call_id/摘要/起止时间/耗时/参数/结果、执行结果、错误、系统提示（含压缩摘要）。
- 触发：`save_workspace_state` 末尾同步调用 `write_conversation_detail`（本地会话保存、DSH 缓存保存、项目/状态切换、工具执行、压缩上下文、退出等都会触发），`App::startup` 也主动写入；`/detail`（别名 `/details`/`/conversations`）立即写入并通过 `push_system_notice` 显示路径。无对话内容时不创建会话目录。上下文压缩后只反映压缩后的摘要与最近消息（旧逐轮 md 被清理）。单轮文件可用 `/attach` 作为文本附件导入模型。

### 5.25 窗格选择、详情弹层与可配置聚焦快捷键

- 配置：`UiConfig.pane_shortcuts: PaneShortcutsConfig { results, thinking, tools, terminal }`，默认 `alt+1/2/3/4`；`shortcut_matches` 解析 alt/ctrl/shift + 单字符/方向键/Home/End/PgUp/PgDn/Enter/Esc/Tab/F1–F12（要求修饰键精确匹配，Shift+数字不会聚焦），空值回退默认；`handle_editor_key` 在最前匹配后调用 `focus_pane`（Alt+2 自动显示被隐藏的思考窗格，并在宽屏自动展开聚焦窗口）。`Shift+←/→` 已取消（不再调用焦点循环）。
- 选择状态：`thinking_selected` / `tool_selected`、`think_scroll_to_selection` / `tool_scroll_to_selection`、`detail_scroll`、`thinking_detail_index` / `tool_detail_index`，在 `reset_thinking_view` 中重置。`thinking_item_ids` 按右侧思考项过滤规则（带 reasoning 或 pending 的 assistant），`tool_item_count` 统计活跃消息 tool_calls；`↑/↓` 在 Thinking/Tools 焦点下调用 `move_*_selection`（逐项移动、clamp、自动滚到选中），`Enter` 打开对应详情；Results 仍由 `scroll_focused_pane` 滚动；Terminal 按键透传给 PTY Shell；Thinking/Tools 的 PageUp/PageDown 也可滚动。
- 渲染：`build_thinking_transcript` 返回 `(lines, highlight_start, selected_start)`，焦点在 Thinking 时选中卡片使用 `❯` 标记、`◀ 选中` 与面板底色高亮，`draw_right_column` 根据 `selected_start` 调整 `think_scroll`；`build_tool_lines` 接收 `selected` 并在选中工具首行显示 `▶` 与高亮名称，`draw_tools_pane` 按 `tool_selected*2` 调整 `tool_scroll`。
- 详情弹层：`OverlayKind::ThinkingDetail` / `ToolDetail`（总弹层 25 个）由 `overlays::draw_thinking_detail` / `draw_tool_detail` 绘制；显示完整需求/思考/关联工具或工具状态/参数/输出/耗时等；`handle_detail_key` 支持 Esc 关闭、↑↓/j/k、PgUp/PgDn、Home/End 滚动，`detail_scroll` 在弹层内 clamp 回写。

### 5.26 输入框方向键、历史有效输入/命令面板、排队快捷面板与窗口纵向展开

- 输入框方向键与输入快捷键：`InputEditor::move_up/move_down` 按逻辑换行移动光标并尽量保持列位置（首/末行返回 false，单行不移动）；`handle_editor_up/down` 仅在编辑器非空时调用，不再调用 `history_prev/next` 或修改 `menu_selected`。`Shift+←/→` 已取消（直接忽略，不切换焦点/不移动光标）；`Shift+↑/↓` 仍打开历史输入记录/所有命令定义列表。输入框焦点下：`Alt+↑` 打开历史输入记录（`history_input_records`：仅用户输入文本，不含任何斜杠命令；`input_history_entries`），`Alt+↓` 打开历史有效命令（`valid_history_commands`：仅已注册有效斜杠命令，不含历史需求文本；`RecentCommands`，Enter 直接执行），`Alt+←` 开关语音输入（录音/转写中再按取消，Esc 取消恢复），`Alt+→` 开关上传面板（UploadPicker/AttachPath，再按关闭）；非输入框焦点不触发（系统终端内透传给 Shell）。`overlay_shortcut_target` / `overlay_matches_shortcut` 统一实现 F1..F10、?、Alt+反引号、Alt+H、Alt+↑/↓、Shift+↑/↓、Alt+→ 与当前弹层的开关/切换；`close_overlay_by_toggle` 清空 AttachPath 编辑与类型。
- 历史后台同步与 Alt+↑/↓（按模型+会话分范围）：`App.input_history_scopes: BTreeMap<String, Vec<String>>` 保存所有范围（键 `input_history_scope_key() = active_model_key() + "::" + 会话 ID`；本地取 `local_session.id`，DSH 取 `dsh_active_session` 或 `new` 占位）；存储 `data_dir/input_history_scopes.json`（0600 原子写）。启动 `init_input_history_scope` 加载映射并把旧版 `input_history.json`（仅当分范围文件不存在时）迁移到当前范围；`sync_input_history_scope` 在 `refresh_history_entries_following_current` / `push_history` 时保存旧范围 `editor.history` 并载入新范围；DSH `DshSessionCreated` 通过 `migrate_input_history_scope` 将 `::new` 占位历史迁移到真实 session id；`DshConnected` / `spawn_load_dsh_session` / 项目重置 / 删除当前历史会话也触发同步。`push_history` 先同步再 `InputEditor::push_history`（去重连续相同）并立即写回映射；`on_tick` 调用 `refresh_input_history_from_disk` 检查分范围文件 mtime 并更新当前范围；`shutdown` 持久化当前范围。`history_input_records` 仅保留非空且不以 / 开头的用户输入；`valid_history_commands` 仅保留以 / 开头且 `find_command` 可识别的有效命令；`Alt+↑/↓` 面板只展示当前范围并随模型/会话切换，`Shift+↑/↓` 保留兼容。
- 排队快捷面板与 b 绑定移动：`OverlayKind::QueueQuick`（总弹层 25 个）由 ``Alt+` `` 在 `handle_editor_key` 最前分支打开；字段 `queue_picker_selected/actions/action/move_mode/move_origin`。列表显示 `#执行序号` 并按从上到下执行；Enter 操作面板：`x/1` 取消移除、`a/3` 直接移到队尾、`b/2` 或选中「往上插队」进入 `move_mode`（记录 origin；↑/↓ 或 j/k 与相邻项 `swap` 并移动光标，可上可下任意行；Enter 确认保留当前位置；Esc 把当前项移回 origin 恢复原顺序）。确认/取消后同步 `queue_selected` 与固定区/F10 编号；空队列自动关闭。`dispatch_next_queued` 始终从 `queue.remove(0)` 取队首，保持 #1→#N 从上到下执行。
- 窗口展开与模型列表：`draw_wide_main` 左列 55% / 右列 45%；顶部一行左侧为「模型状态」、右侧同高齐平为「模型列表」（`draw_connected_models_pane`，宽度约 34% 随窗口等比放大（最小 30 列），显示已连接/运行中/当前模型与项目；模型列表为空时模型状态占满整行）；下方内容区再按 `Results` / 排队区 / 输入框布局；`pane_focus == Results` 时结果占满左列内容区并跳过排队区/输入框绘制；`draw_right_column` 对 `Terminal` / `Thinking`（且 show_reasoning）/ `Tools` 用 `Clear` 后在整列右列绘制对应窗格并清零其他 `ui_rects`，失焦后恢复三窗格默认分栏；思考绘制抽为 `draw_thinking_pane`。`configured_pane_shortcut` 精确匹配修饰键；`Alt+1..4` 为开关（再次按下收起回 Input）。侧栏底部 F1–F10 使用固定宽度两列网格（`sidebar_footer_key` 4 列 + `sidebar_footer_label` 6 列），F8 与其余行纵向对齐。命令菜单可见时输入框 ↑↓ 切换 `menu_selected`（选择命令），否则移动多行输入光标。

### 5.27 品牌 RMAT、路径迁移与全 Rust 实现

- 包名/可执行文件：Cargo 包与库为 `rmat`，主二进制 `rmat`，演示 Mock 为独立 Rust 二进制 `rmat-demo`（`src/bin/rmat-demo.rs`，std TcpListener + serde_json 实现 /v1/models、/v1/status、/v1/chat/completions 流式 SSE、/user/balance、/health；已移除原 Python 脚本）；CLI/clap/about/doctor/HTTP User-Agent/MCP clientInfo/导出标题/UI Logo（新 3 行 RMAT 字形）/欢迎页/徽标全部为 RMAT (RUST-MY-AI-TUI)。仓库代码除外部命令执行（系统 Shell/strata/nvidia-smi）外均为 Rust。
- 路径：`Paths::from_env` 默认 `~/.config/rmat` 与 `~/.local/share/rmat`，优先读取 `RMAT_CONFIG_DIR` / `RMAT_DATA_DIR`，兼容旧 `MT_CONFIG_DIR` / `MT_DATA_DIR`；首次启动若旧目录存在且新目录不存在则 fs::rename 迁移。项目目录统一为 `<项目>/.rmat/{sessions,conversations,exports}`；`session::migrate_legacy_project_dir` 在 `ensure_project`、`target_dir`、`load_from_project`、`conversation_detail_dir` 与导出解析时若只有旧 `.mt` 则原子重命名为 `.rmat`（两者并存时使用 `.rmat`）。权限/导出 containment 规则保持不变。

### 5.27b DSH 连接地址与协议校验

- `config::validate_dsh_server_url` / `parse_login_target` + `DshClient::new`：拒绝 `platform.deepseek.com`、`api.deepseek.com`、`chat.deepseek.com`、`www.deepseek.com`、`deepseek.com` 作为 DSH 地址，明确提示在线 DSH 是自建 `dsh web`，DeepSeek 官方 API 应配置 `[[providers]]`（`base_url=https://api.deepseek.com/v1` + `api_key`/`DEEPSEEK_API_KEY`）；`rmat login`、UI 登录与已保存凭据重连均生效。
- `/connect` 握手必须返回 `dsh-auth-*` 会话 Cookie（`has_dsh_auth_cookie`）；只有 WAF/网站 Cookie 时报“不是 DSH Web 服务”而不是继续调用 RPC。RPC 404/405 也附带 DSH 地址确认提示；避免把平台地址误用后只看到 `DSH session/modelCatalog 返回 HTTP 404`。

### 5.27c 本机 DSH 一键连接（复用 dst/dsh 登录）

- `src/dsh_local.rs`：`parse_web_banner` 解析 `dsh web: http://127.0.0.1:PORT/?token=...`；`local_dsh_connect` 优先用保存的 `local_managed` 凭据验证并复用仍存活的本机 dsh web，否则停止旧 PID（仅当 `/proc/<pid>/cmdline` 确认是 dsh web）并 `dsh web --no-open --host 127.0.0.1 --port 0` 启动新实例（独立进程组，stdout/stderr 写入 0600 `<data_dir>/dsh-web.log`），轮询日志横幅、校验 `session/modelCatalog` 等 RPC；失败时终止新进程并给出脱敏日志尾部。`stop_local_web` 只在 PID 仍指向 dsh web 时 SIGTERM/SIGKILL。
- 凭据：`DshAccount` 新增 `local_managed: bool` 与 `local_pid: Option<u32>`（url/token 照常 AES-256-GCM 加密，local 标记明文）；`dsh local_connect` 使用 `~/.dsh` 的 dst/dsh 登录凭据（由 dsh web 自身读取，RMAT 不读取/复制 `.credentials.yaml`）。成功连接后由 `DshConnected` 保存更新后的凭据。
- 入口：TUI 登录弹层 `Ctrl+L` → `App::submit_local_dsh_login` → `spawn_dsh_connect` 的 local 分支；`rmat login --local`；启动/重连已有 local 凭据自动复用或重启；`/logout` 停止本机 dsh web。`RMAT_DSH_BIN` 可覆盖 dsh 可执行文件路径；`dsh-web.log` 中的 token 通过 `redact_secrets` 脱敏后才进入错误信息。
- 测试：`parses_dsh_web_banner_and_token`、`dsh_log_tail_redacts_tokens_and_keys`；live 实测 `rmat login --local` 用真实 dst/dsh 凭据启动 dsh web，登录成功并二次复用同一 PID。

### 5.27d F2 快速连接（DeepSeek API Key / 账号网页登录）

- `ui/overlays.rs draw_backends` 将列表按「本地后端 / 在线后端 / 在线 DeepSeek 快捷连接」分区：DeepSeek API Key 与 DeepSeek 账号网页登录位于独立的在线 DeepSeek 快捷连接区，并支持 `F2` 后 `A` / `W`；`BackendEntry.action`（`BackendAction`）区分普通后端切换与快捷项；`BackendEntry.header` 标记不可选择的分类标题。
- **API Key**：`OverlayKind::DeepSeekKey`（`app/quick_config.rs`）单行掩码 `LoginField`；`submit_deepseek_key` 构造 id 为 `deepseek`（或空闲 `deepseek-N`）的在线提供方，`base_url` 固定 `https://api.deepseek.com/v1`（可用 `RMAT_DEEPSEEK_BASE_URL` 覆盖），调用 `providers::probe_provider` 验证并读取模型；成功后写入 `config.providers`、`Config::save`（AES-256-GCM 加密）、更新 `app.providers`、选默认模型并 `switch_backend_internal(Provider(id))`；失败在表单显示错误且不保存。事件 `AppEvent::ProviderQuickChecked`。
- **账号网页登录与授权后检测**：`OverlayKind::AccountAuth`；`start_account_web_login` 通过 `local_dsh_connect` 复用/启动本机 dsh web 并保存本地凭据，始终调用 `DshClient::start_account_sign_in`（RPC `account/startSignIn`，`callbackOrigin` = 本机 dsh web 源，`loginSource=web`），轮询 `account/getState` 的 `attempt.phase` / `authorizeUrl`，发送 `DshAccountAuthStarted` 后由 `util::open_url` 打开浏览器；回调成功后 `DshAccountAuthFinished` 保留授权弹层并进入检测流程（不再立即显示已登录）：`dsh_switch_after_connect=true` → `spawn_dsh_connect`；`DshConnected` 不再直接切换，而是调用 `spawn_deepseek_account_check(account_switch)` 后台检测并发送 `AppEvent::DeepSeekAccountChecked { seq, switch_after, result }`。
- **访问/运行能力检测**：`check_deepseek_account_access` 依次检查 `account/getState status=credential-stored`、`account/getProfile status=ready`（实际访问账号资料，检测凭据/授权有效）、刷新 `session/modelCatalog` 并用 `dsh::select_deepseek_account_model` 校验存在 `deepseek-account` 提供方（兼容 deepseek-account / DeepSeek 账号 命名）、模型非空、在 `routableProviders` 内（非空时）且 `failures` 不含该提供方；通过返回 `DeepSeekAccountAccess`（profile/contact/account_info/catalog/model/model_label）。结果状态 `App.deepseek_account_check: DeepSeekAccountCheckState { Unknown, Checking, LoggedIn{profile,contact,model}, Failed(reason) }`；只有 `LoggedIn` 时 UI 才显示「已登录」：侧栏 DSH 卡片第二行（已登录 · 身份/检测中/检测未通过）、F2 快捷项标题「DeepSeek 账号（已登录）」与详情、DSH 面板状态/账号登录行、F2 在线 DSH 详情。检测通过且来自网页授权时切到 DSH 并选择账号模型；失败/NotSignedIn 保留或重开 `AccountAuth` 弹层显示原因且不切换；普通 DSH 连接也后台检测，失败提示但不影响连接。`DshConnectFailed`（授权后）、`Esc` 关闭检测弹层、退出登录、`DshAccountLoaded` 未登录事件会重置/清理该状态；RPC 不支持账号接口（404/405）视为未登录而非失败。测试：`selects_deepseek_account_model_only_when_routable_and_healthy`、`deepseek_account_check_gates_logged_in_state_and_switching`。
- 测试：`parses_account_sign_in_attempt`、`f2_lists_deepseek_quick_actions_and_opens_key_form`；live 实测 mock OpenAI 探测→加密保存→切到 DeepSeek API→聊天；全新 DSH_HOME 生成浏览器授权链接并可取消；已登录 DSH 直接切到 `deepseek-account/deepseek-flash`。

### 5.27e 右上角余额显示与 /balance 刷新

- `App::header_balance_status()`：在线提供方读取 `provider_balances`（`provider_balance_summary`：Idle/Loading/Ready/Unsupported/Error），在线 DSH 连接后读取 `dsh_account_info`（`dsh_balance_summary`：充值钱包 + 赠送钱包，加载中显示查询中）；`draw_header` 在 ctx 后追加 `余额 ...` span（成功绿色、其他灰色）。本地 Strata / 本地提供方不显示。
- 自动刷新：`DshConnected` 与切换到已连接 DSH 调用 `app.spawn_dsh_account_refresh`；`switch_backend_internal` 切到在线提供方、`handle_providers_discovered` 补齐当前提供方余额、F2 API Key 快速连接成功后调用 `refresh_provider_balance`；`refresh_provider_balance` 对 Loading 去重并用 `Handle::try_current` 避免同步测试 panic。
- `/balance` 命令：`refresh_active_balance(true)` 设置 `balance_refresh_requested` 并刷新当前在线后端；`ProviderBalance` / `DshAccountLoaded` 事件到达时 toast 余额或错误/不可用原因；对本地后端/未连接 DSH 提示不可用。帮助/README/命令菜单同步新增 `/balance`。
- 测试：`balance_summary_formats_provider_and_dsh_wallets`、命令菜单方向键断言；live 实测 mock 在线提供方连接后头部显示 `余额 10 CNY`，`/balance` 刷新为 `余额 20.5 CNY` 并 toast。

### 5.27f 模型完成提示音（Alt+N 开关）

- 配置 `UiConfig.notification_sound: bool`（默认 true，未显式关闭时旧配置自动为 true；`Config::save` 持久化）。
- `App::play_completion_sound` 在提示音开启时调用 `sound::play_completion_sound`：`RMAT_NO_SOUND` 禁用、`RMAT_SOUND_COMMAND` 自定义；优先 `canberra-gtk-play -i complete`，其次 `paplay`/`pw-play`/`ffplay`/`aplay` 播放 `/usr/share/sounds/freedesktop/stereo/complete.oga`（再 message-new-instant），最终写 `/dev/tty` BEL；子进程独立线程 wait 回收，不阻塞 UI。
- 触发点：本地/Provider 主回合最终成功（无待执行工具；中断/失败/取消不响）、DSH 活跃回合 `DshTurnFinished` 成功、后台停放模型本地/DSH 完成成功；`Alt+N` 为全局开关，切换后 persist_config 并 toast 当前状态；`cfg(test)` 下不实际播放。
- 弹层同步增强：`draw_modal` 宽度按终端宽额外放大（最多 +140），高度对 ≥20 行的弹层随终端加高（最多 +24）；移除固定字符截断（历史标题/预览模型、审批 ID、重命名/保存标题、项目统计、轮次模型、附件名、帮助 usage）；列表宽度上限移除；F2 后端详情 2 行换行；未指定宽度的内容按剩余宽度动态截断。
- 测试：`alt_n_toggles_notification_sound_and_persists`；live 实测提示音命令触发/关闭/恢复与 config 持久化；F2/F3/F8 在 235 列宽屏弹层展开完整显示。

### 5.27g 截断文本空闲自动左滚（跑马灯）

- `App.idle_ticks`：`on_tick` 每 120ms tick 递增，`handle_key`/`handle_paste`/`handle_mouse` 任意输入（含鼠标移动）清零；`ui::draw` 通过 `marquee_phase_for(app)` 仅在 `marquee_enabled && overlay.is_none() && idle_ticks >= 10`（约 1.2s）时设置线程局部跑马灯相位 `idle_ticks - 10`，绘制结束后清除。**弹层打开期间（含 F2 服务设置、F3 模型会话、帮助、历史、新会话保存位置等）相位恒为 None，弹层内与背景窗格均静态省略号截断，避免设置/详情信息抖动（v0.34.0）。**
- `util::display_fit` 替代 UI 层的 `truncate_display`：非空闲时行为与原省略号截断一致（`truncate_display`）；空闲滚动时对超宽文本按周期（文本 + 4 空格间隔 + 4 列停留）返回左移后的显示窗口，保持原显示宽度并向左循环滚动，按显示列宽处理宽字符；主界面与 overlays 全部使用 `display_fit`，弹层打开时相位强制为空保持静态截断。
- 测试：`display_fit_marquees_only_when_phase_set`、`overlay_disables_marquee_to_prevent_info_jitter`；live 实测主界面空闲后头部/模型列表文本滚动、弹层打开期间 F2 模型详情整屏 8 秒 0 次变化、按 Down 立即复位。
- 注意：v0.34.0 起仅主界面（无弹层时）启用空闲跑马灯；任何弹层打开期间关闭，避免 F2 设置/详情信息抖动；任何键鼠操作都会复位空闲计时并恢复静态省略号。

### 5.27h F3 本地历史删除（x / X / 项目选择器 x）

- 确认状态：`HistoryDeleteTarget::{Conversation{id,title,backend,project_path,remote_only}, Project{path,count}}` 与 `App.history_delete`；新增 `OverlayKind::HistoryDelete`，确认面板（`draw_history_delete`）显示目标、将删除文件范围与不可恢复提示，`Enter` 确认、`Esc/q/n` 取消返回来源弹层。F3 选中具体会话 `x`，F3 `X` 删除当前筛选/选中会话关联项目，项目选择器 `x/X` 删除选中项目；「新建会话」「全部项目」不可删除，正在生成/后台运行的会话或项目阻止删除。
- 会话删除（`delete_conversation_local`）：`SessionStore::delete` 清理会话 JSON；`conversation_detail_path` 清理 `<项目>/.rmat/conversations/<id>/` 或全局 `conversations/<id>/`；移除 `model_workspace_links/model_spaces` 中相关引用；当前本地会话重置为同后端/模型/项目的空会话，当前 DSH 会话清除；DSH 会话加入持久化 tombstone（`deleted_remote_sessions.json`，`rebuild_history_entries` 过滤远端 DSH 会话），不删除 DSH 服务器历史。
- 项目删除（`delete_project_local`）：枚举该项目所有本地会话并删除 JSON/全局明细、递归删除项目 `.rmat/` 整个目录（sessions/conversations/exports）、`SessionStore::unregister_project` 清除 `projects.json` 登记；清理工作区/模型引用、DSH 本地缓存并 tombstone 同 cwd/会话；清除当前项目地址与筛选、重置当前会话；保留项目源码和 `.rmat` 之外文件。所有文件错误汇总到 toast。
- 测试：`f3_x_deletes_selected_conversation_local_files_after_confirm`、`project_x_deletes_project_rmat_and_keeps_source`；共 173 个单元测试；live 实测 F3 x 确认删除及项目选择器 x 删除 .rmat 且保留源码与清空 projects.json。

### 5.27i F1–F10 功能键分类整理（v0.28 旧版；v0.29 已重构为下方 5.33 的 F1–F12 体系）

- 底栏快捷键：F1 帮助、F2 后端（按本地/在线分类）、F3 历史、F4 本地（Strata 控制台）、F5 模型（全部模型）、F6 在线（DSH 控制台）、F7 参数、F8 用量、F9 权限、F10 队列；`sidebar_footer_row` 使用 F4「本地」/ F6「在线」标签，面板标题分别标注「本地后端控制台 · Strata」/「在线后端控制台 · DSH」。
- **F2 后端分类与去重**：`BackendEntry` 新增 `header`（不可选分类标题）；`rebuild_backend_entries` 按 本地后端（本地 Strata + 本地提供方）→ 在线后端（在线 DSH + 在线提供方）→ 在线 DeepSeek 快捷连接 顺序构建，每个后端只列一次；已配置 DeepSeek API Key 时快捷项标题改为「更新 DeepSeek API Key」，Strata/DSH 详情标注 F4/F6 控制台；`handle_backends_key` 的 ↑↓/PgUp/PgDn/Home/End 自动跳过标题（`selectable`），Enter 不作用于标题；`draw_backends` 按可变行高（标题 2 行、条目 3 行）渲染、滚动并保持选中项可见；`open_backend_overlay` 默认选当前后端或首个可选条目。
- **F4 / F6 控制台去重**：F4 `draw_strata` 改为本地后端控制台（仅本地运行时状态/启停/校验/刷新）；F6 `draw_dsh` 改为在线后端控制台（连接/账号/会话），移除 `handle_dsh_overlay_key` 与 footer 中重复的 `U`（用量统一由 F8 打开，F6 footer 显示 F8 用量余额）；后端切换统一走 F2。
- **F5 全部模型分类与跨后端切换**：`build_picker_entries` 不再只显示当前后端，而是按「本地模型 · Strata 内置推理」→ 本地提供方 →「在线模型 · DSH」（`dsh_catalog` 各组/模型，保持思考档位与 `dsh_selected_model` 当前档位）→ 在线提供方 顺序构建；每个提供方/模型组用 `HashSet` 对模型 id 去重；未连接 DSH 或目录为空时显示分类说明标题；当前标记按活动后端 + 模型（DSH 也匹配 provider/model）计算。`open_model_picker` 弹层标题改为「选择模型（全部模型 · 本地 / 在线分类）」，高度上限 52、宽度 98。``apply_picker_selection`：选择本地 Strata 模型或提供方模型时通过 `endpoint_key` 与 `switch_to_model` 切换对应模型工作区（必要时构造 `ConnectedModel` 并保留 `selected_local_model`/`provider_choices`/`default_model`/配置持久化）；DSH 选择在当前非 DSH 后端时先 `switch_backend_internal(Dsh)` 再设置模型/切换会话；提供方与 DSH 模型选择都会刷新历史范围、会话与输入历史。
- **F7 参数分类顺序与显示**：参数行重排为 温度(0) → top_p(1) → 最大输出(2) → 上下文预算(3) → top_k(4) → 思考强度(5) → 思考预算(6) → 自动调参(7)，同步更新 `adjust_param_row`、`set_param_boundary` 与 `handle_params_key` 的行映射（←→/PgUp/PgDn 统一按调整函数步进）；`draw_params` 顶部显示当前模型本地/在线徽标、后端与模型说明，按「通用参数（本地 Strata / 本地与在线提供方；DSH 服务端管理）」「本地 Strata 专属」「本地硬件自动调参」「在线参数说明（只读）」分区，行 hint 标注适用范围，在线提供方显示当前生效的温度/top_p/max_tokens/context_budget，在线 DSH 显示当前模型与思考档位只读说明并指向 F5/F6。
- 测试：`local_online_classification_for_backends_models_params_and_shortcuts`（F2 分区顺序、标题隔离与去重、F5 本地/在线模型顺序与跨后端切换、DSH 思考档位循环、F7 新参数顺序映射、F1–F10 对应弹层与 F6 U 移除）、更新 `f2_lists_deepseek_quick_actions_and_opens_key_form`；live tmux 抓屏核对底栏 F4 本地/F6 在线、F2 本地/在线/DeepSeek 快捷区、F5 全模型分类与模型条目、F7 当前在线模型与分区标题/在线说明、F6 在线控制台/登录弹层。

### 5.28 语音输入（Alt+←）与上传面板（Alt+→）

- 配置：`Config.voice: VoiceConfig { enabled, backend, command, record_command, device, model, language, partial_interval_ms, sample_rate, channels, timeout_secs }`（默认 auto/zh/1800ms/16000Hz/1ch/60s）；`Config::load` 调用 `VoiceConfig::normalize` 规整后端、语言、间隔与采样率。
- 语音状态与录音：`App.voice: VoiceState`（`src/app/voice.rs`）保存录制的子进程、原始 PCM 路径、工作目录 `Data_dir/voice`、序号、实时快照前缀 `join_prefix`、`partial_inflight`、`last_partial` 与 `processing_started_at`；录音器自动检测 `arecord` → `pw-record` → `ffmpeg`，或使用 `[voice].record_command`；默认系统输入，`device` 可指定外接设备。**按住 Alt+← 开始录音，松开 Alt（或 ←）结束采集并转写**：在 `start_voice_recording` 中立即 push `KeyboardEnhancementFlags::REPORT_EVENT_TYPES`（`VoiceState::set_key_release_mode` 记录状态，在停止/取消/退出时 pop；其他时间保持 legacy UTF-8 输入以兼容中文 IME），`App::handle_key` 忽略 `KeyEventKind::Repeat`（避免按住 Alt+← 的自动重复被误当成再次按下而提前停止），收到 `KeyEventKind::Release` 时调用 `handle_voice_key_release`（Alt 修饰键/LeftAlt/RightAlt 或 Left 键释放）→ `stop_voice_recording`；不支持按键释放的终端仍可用再次按 Alt+←（toggle）或 Esc（取消并恢复原输入）结束。输入框标题显示 `🎙 录音中 X.Xs · 松开 Alt 结束` / `🎙 转写中 X.Xs`。
- 实时与最终转写：`App::voice_tick` 在 120ms tick 中检查录音子进程存活，并按 `partial_interval_ms` 从当前原始 PCM 构造 RIFF/WAVE 快照（`write_wav_from_raw`），异步 `transcribe_audio` 通过 `tokio::process` 调用转写后端，发送 `AppEvent::VoicePartial { seq, result }` / `VoiceDone { seq, result }`；过期 seq 事件被忽略。停止时用完整录音生成 final WAV 做最终转写，成功用 `join_prefix + 文本` 更新输入框，空文本提示未识别到语音。
- 转写后端：`detect_stt` 按 `[voice].backend`（auto/superwhisper/whisper/command）选择：自定义 `command` 模板（`{audio} {language} {model}`，stdout 文本）、Superwhisper CLI（`superwhisper transcribe <wav>` 排队后轮询 `superwhisper read` 匹配 session_id；未加载模型时先执行 `superwhisper models load`；不带 `--insert`，不触发自动粘贴/剪贴板）、`whisper-cli`（`-m model -f wav -l lang -nt`）或 `whisper` Python CLI（输出 txt）。所有子进程带超时与 kill_on_drop，退出时 `VoiceState::shutdown/Drop` 终止录音并清理临时目录。
- 上传面板：`OverlayKind::UploadPicker`（`draw_upload_picker`）↑↓/j/k/Tab/1-3 选择 文件/图像/音频，Enter 进入 `OverlayKind::AttachPath`（`draw_attach_path`）；`attach_path_editor` 支持字符/粘贴/方向键/Home/End/Delete/Ctrl+U/K/W/A/E/C、Shift+Enter/Alt+Enter 换行；Enter 调用 `submit_attach_paths`，按行拆分路径、`load_attachment_for_staging` 校验扩展名类型（与所选类别一致）与 12 MiB/8 个限制，全部加入 `pending_attachments` 暂存区并关闭面板；失败保留面板并提示。附件类型/暂存区显示在输入框标题与两个面板底部。
- 事件与快捷键：`handle_editor_key` 的输入框 Alt+方向键分支处理 ↑ 历史输入记录（仅用户文本）/ ↓ 历史有效命令（仅有效斜杠命令）/ ← 语音（按住/松开或 toggle）/ → 上传；`Shift+←/→` 在 shift 分支直接 return 取消；`Shift+↑/↓` 保持不变。`handle_paste` 在 `AttachPath` 中写入 `attach_path_editor`。

### 5.29 多模型并发工作区与模型切换

- 模型键与工作区：`multi_model.rs` 定义 `endpoint_key(backend, model)` = `strata::<model>` / `dsh::<model>` / `provider:<id>::<model>`、`ModelWorkspace`、`ModelRuntime` 与 `ConnectedModel`；`App.model_spaces: HashMap<String, ModelWorkspace>` 缓存各模型本地 `Session` 快照、DSH 会话/缓存/项目与运行时。`App.model_workspace_links` 与 `WorkspaceState { active_model_key, model_workspaces: Vec<ModelWorkspaceState> }` 持久化各模型项目、会话 ID、DSH 会话/模型引用；会话正文仍保存在 `SessionStore`（项目 `.rmat/sessions` 或全局目录）。
- 模型列表与切换：`App.connected_models()` 汇总本地 Strata（已连接或已有工作区）、在线 DSH（已连接或已有工作区）、已启用可达/当前/已有工作区的自定义提供方，以及已保存但离线的工作区；`draw_connected_models_pane` 绘制在顶部模型状态右侧（同高齐平）。`Ctrl+Tab / Ctrl+Shift+Tab`、`Alt+. / Alt+,`、`Alt+]` 调用 `cycle_connected_model` → `switch_to_model`：`save_active_model_space` 先把当前模型会话/DSH 缓存/运行时（含未完成生成任务）存入其工作区并更新链接；再载入目标工作区（`build_workspace_for_target` 从链接/SessionStore/DSH 缓存恢复项目、会话、消息），切换 `backend/selected_local_model/provider_choices/dsh_selected_model`、重设滚动/思考视图并同步终端 cwd；切换不阻塞进行中的生成。
- 后台路由：活动序号 `active_local_seq` / `active_dsh_turn_seq` 区分活动与停放工作区；`LocalStream/LocalDone` 不匹配活动会话时由 `route_background_local_stream` / `handle_background_local_done` 更新停放工作区会话并持久化（后台返回交互式工具调用时跳过并标记错误）；`LocalToolDone` 仅活动序列处理。DSH `DshSessionCreated{turn_seq}`、`DshTurnUpdate`、`DshTurnFinished` 不匹配活动回合时路由到 `handle_background_dsh_*`，更新工作区消息、缓存与链接。切回停放模型时恢复其 runtime，活动事件继续使用原处理器与完整工具/Agent 循环。
- /parallel 集成：`start_parallel_runs` 为每个目标模型计算 `model_key` 并调用 `prepare_parallel_model_run` 在对应工作区追加用户需求 + 待完成助手消息；`ModelRun` 增加 `model_key` / `assistant_id`，流式/更新/完成通过 `model_space_run_stream/update/finish` 写入该模型会话；DSH 并行创建远端会话后发送 `ModelRunDshSession` 回填工作区会话 ID；无法定位工作区时回退当前会话系统消息。模型状态右侧模型列表的运行状态汇总活动运行、工作区 runtime 与 `ModelRun` Running 记录。

### 5.30 凭据加密与密钥托管

- 模块 `src/secret.rs`：`encrypt_for_file(path, plaintext)` / `decrypt_for_file` / `is_encrypted` / `key_backend_hint`；使用 `ring::aead::AES_256_GCM`，密文前缀 `rmat-enc:v1:`，载荷 `base64(nonce(12)||ciphertext||tag)`，随机 nonce、AAD `rmat-secret-v1`，解密认证失败或篡改直接报错。
- 主密钥解析 `resolve_key`：优先 `RMAT_MASTER_KEY` 环境变量（32 字节 base64 或 64 位 hex）；否则用 `secret-tool` 读写 Secret Service（service=rmat account=master-key-v1）；不可用时 `systemd-creds encrypt --with-key=host+tpm2 --name=rmat-master-key` 写 `<config_dir>/master.key.cred`（解密读取）；最后回退 0600 `<config_dir>/master.key`；进程内 `OnceLock<Mutex<HashMap>>` 缓存密钥并串行首次创建。密钥不进入 config.toml / dsh_account.toml。
- 字段覆盖：`Config::save` 克隆后由 `encrypt_config_secrets` 加密 `strata.base_url/api_key`、`dsh.url`、`providers[*].base_url/api_key`、`mcp_servers[*].url/headers` 后 0600 原子写；`Config::load` 解密并发现旧明文时自动重写为密文。`save_account/load_account` 加密/解密 DSH 的 url/username/password/token 并自动迁移旧明文。`rmat doctor` 输出主密钥托管方式（`key_backend_hint`）。
- 边界：主密钥丢失无法恢复密文；keyring 锁定/TPM 不可用会解密失败（可解锁或设置 `RMAT_MASTER_KEY`）；配置/凭据文件仍为 0600 原子写，Debug 输出保持脱敏。

### 5.31 快捷键开关、底栏网格与应用定位

- 单功能快捷键开关：`handle_key` 在路由弹层前检查 `overlay_shortcut_target`（F1..F10、?、Alt+反引号、Alt+H、Alt+↑/↓、Shift+↑/↓、Alt+→ 等）并匹配当前 OverlayKind：相同则关闭（`close_overlay_by_toggle`），不同则先关闭后由后续逻辑切换到新面板；`handle_editor_key` 对配置窗格快捷键（Alt+1..4 默认）执行开关（再次按下回 `Input`）；语音 `Alt+←` 录音中停止、转写中取消、Esc 取消；弹层内 Esc 关闭。`draw_connected_models_pane` 标题显示循环切换快捷键。
- 底栏 F1–F12（v0.29）：`sidebar_footer_row` 以 `sidebar_footer_key`（键帽 4 列，F11/F12 为 3+1 空格）与 `sidebar_footer_label`（按 UnicodeWidthStr 补齐到 8 列）排成 6 行两列网格（F1/F2…F11/F12），动作标签由 `config.ui.shortcuts` 动态生成并支持中英文（`sidebar_shortcut_label`），空绑定显示「空/Empty」；整体宽度 26 列适配侧栏内宽（键帽 4 + 空格 + 标签 8 + 键帽 4 + 空格 + 标签 8）。
- **应用定位：RMAT 是模型前端 + Agent 工作台，不包含推理引擎/模型权重/对外模型服务；推理由外部 Strata/Ollama/LM Studio/vLLM/llama.cpp 或在线 DSH/OpenAI 兼容提供方完成；F4 本地模型服务管理（Strata、配置/自动发现/系统预置的本地提供方）可调用外部命令启动/停止/重启/校验并编辑服务配置，`rmat-demo` 只是开发演示 Mock。

### 5.33 F1–F12 快捷键体系重构（历史/用量/模型/权限/控制台/系统设置）

- **动态快捷键配置（v0.33.0 更新）**：`UiConfig` 含 `language`/`marquee_enabled`/`shortcuts: SystemShortcutsConfig`（version + f1..f12）；`SYSTEM_SHORTCUT_ACTIONS` 定义可绑定动作（空/help/service_settings/model_sessions/system_settings/queue/backends/strata/dsh/params）；默认：F1 help、F2 service_settings（服务设置）、F3 model_sessions（模型会话：当前模型全部项目会话）、F4–F11 空、F12 system_settings。`SystemShortcutsConfig::normalize` 清理未知动作并去重，将旧配置中的 `history` 迁移为 `service_settings`、旧 F3–F6 的 usage/models/permissions/console 动作清空（旧面板仅保留 /usage /model /permissions /console /history 命令访问）；`version < 2` 时若 F3 为空则迁移为 `model_sessions` 并写入 version=2，之后 F12 显式清空 F3 不再被覆盖。`keys.rs` 通过 `function_key_action`/`overlay_shortcut_target`/`execute_system_action` 分发；新增 `OverlayKind::Services/OnlineProviderConfig/ServiceModelSearch` 与 `OverlayShortcut::Services/ModelSessions`；`overlay_matches_shortcut` 按 `history_all_projects` 区分 F2 当前项目历史与 F3 全部项目模型会话开关。
- **设置保存**：所有设置/修改通过 `persist_config` → `Config::save` 写回默认配置目录 `config.toml`（0600 原子写，含语言/主题/marquee/shortcuts/model_permissions/model_params/MCP 插件启停）；`Paths::config_file` 路径显示在 F12 面板顶部；旧配置缺省字段按 serde default 自动补全。
- **F2 历史会话（当前激活模型 + 当前项目）**：`rebuild_history_entries` 先构建当前模型的全部会话（用于 `project_entries` 项目统计/项目选择器），随后按 `current_project_path()` 规范化匹配 `project_path`（未设置项目仅匹配未设置项目会话），只把匹配的会话 + 新建入口放入 `history_entries`；`history_project_filter` 始终清空。项目选择器打开项目会 `set_current_project_path` 后打开历史；切换模型/项目/会话自动刷新范围。测试伪代码见 `f2_history_shows_only_active_model_and_current_project` 与更新后的 `project_path_settings_group_and_filter_sessions`。
- **检测到的模型清单 `app/catalog.rs`**：`DetectedModel { key, backend, provider_id, model_id, name, local, active, available, status, detail, context_length, dsh_selection }`；`App::detected_models` 汇总本地 Strata（`local_model_options`）、本地/在线自定义提供方（`p.models`，空则回退 `config.models`，模型去重）、在线 DSH 模型目录（保留模型组/思考档位；无目录时回退当前/config 模型），并保证当前激活模型始终在列表中；激活键使用 `active_model_key()`（DSH 当前激活键含 canonical 选择，其他 DSH 模型键为 selection.to_config_string）。`model_usage_totals` 按模型键汇总本地 store 缓存（避免当前未保存会话重复计数）、当前本地会话、DSH 远端 `token_usage`（无远端统计的缓存会话排除重复）与活动 DSH 消息；`usage_for_detected_model` 支持 DSH 忽略思考档位差异匹配。
- **F3 用量与余额（全部模型）**：`OverlayKind::Usage`；`open_usage_overlay` 重建 `usage_models = detected_models()` 并默认选中激活项；`refresh_usage_data` 刷新所有在线提供方余额 + DSH 账号资料/余额（本地模型注入 Unsupported）。面板列出全部本地/在线模型（激活 ● 绿色高亮、未激活 ○），每行显示 token 用量/会话数与余额摘要（本地“无在线余额”、在线提供方余额状态、DSH 钱包摘要），底部详情显示模型键、详细 token（输入/输出/缓存读写）、参与会话数、余额来源说明与状态；↑↓/PgUp/PgDn/Home/End 选择，R 刷新全部；激活模型绿色文字且默认选中。列表摘要行改用 `truncate_display` 静态截断；同时 App 新增 `usage_totals_snapshot` 与 `usage_balance_snapshot`：`open_usage_overlay` / 按 R 时调用 `refresh_usage_snapshot` 采集各模型用量、会话数与余额字符串快照，F3 绘制只读取快照；面板打开期间本地模型流式更新、完成落盘或后台任务新增用量都不会改变数字，按 R 才重新采集（余额异步查询完成事件仅更新余额快照一次）。完整数值由底部详情静态换行展示。测试 `f3_usage_snapshot_stays_stable_until_explicit_refresh`；live 慢速本地流式期间连续抓屏验证 F3 数字保持不变、按 R 后更新。
- **F4 模型与本地服务（v0.30.0 旧 /model 面板；现主要能力由 F2 服务设置统一承载）**：`draw_models` 上半区为本地模型服务列表，下半区沿用 `build_picker_entries` 全部本地/在线模型（本地 Strata、本地提供方、在线 DSH 模型组与思考档位、在线提供方；提供方模型空时回退配置模型并去重）。服务列表来源：`local_services::refresh_local_services` 汇总本地 Strata + `config.providers` 中 `kind=local` 的配置项 + 自动发现的可达本地提供方 + `providers::local_presets()` 系统预置（Ollama/LM Studio/vLLM/llama.cpp，未运行也列出）；每项显示运行状态、地址、模型数/当前模型、来源（已配置/自动发现/系统预置）、CLI 是否存在、PID。打开 F4 默认 `picker_focus_services=true` 默认选中当前本地后端；Tab 在服务列表/模型选择间切换；↑↓/PgUp/PgDn/Home/End 选择服务，S/X/T/V 启动/停止/重启/检测，E 打开 `OverlayKind::LocalServiceConfig` 配置表单，R 重新检查（触发提供方探测与 Strata 探测），Enter 启停；模型列表保持绿色激活高亮/Enter 切换，DSH 思考档位改为 ←→ 调整。服务配置：`ProviderConfig` 与 `StrataConfig` 新增 `start_command`/`stop_command`/`restart_command`/`model_dir`（serde default 向后兼容；保存到默认 config.toml）。执行逻辑：Strata 未配置自定义命令时调用内置 `start_strata_op(Start/Stop/Restart/Verify)`；自定义命令或本地提供方通过 `tokio::process::Command` 后台脱离启动（`nohup sh -c ... >> data/logs/local_service_<id>.log 2>&1 & echo $!`），解析并记录 PID 到 `data_dir/local_service_pids.json`（0600 原子写）；停止优先执行 stop_command，否则 `kill -TERM` 记录的 PID；重启优先 restart_command，否则停止+延迟+启动；结果通过 `AppEvent::LocalServiceOpDone` 反馈并刷新探测；同步测试中通过 `Handle::try_current` 保护探测/启动任务避免无 runtime panic。`draw_local_service_config` 编辑表单包含 Profile/Base URL/模型/启动/停止/重启/模型目录（Strata）或名称/Base URL/模型列表/启动/停止/重启/模型目录（本地提供方），Enter 校验并写入 config.toml + 触发探测。
- **F5 模型权限（全部模型，实时生效）**：`OverlayKind::Permissions`；打开时 `permission_models = detected_models()` 默认选中激活模型并聚焦模型列表（`permissions_focus_list=true`）。`perm.rs` 新增 `selected_permission_model_key`/`selected_permissions`/`selected_permissions_mut`/`refresh_permission_models`；`adjust_permission_row`、工作区编辑改为操作所选模型键并写入 `config.model_permissions`；激活模型修改立即读回（DSH 预设实时应用），未激活模型保存后切换激活即生效；列表激活项绿色高亮并显示权限摘要。按键：Tab 切换模型列表/权限行；列表 ↑↓/PgUp/PgDn/Home/End 选择模型，Enter/→ 进入权限；权限行 ↑↓、←→ 调整、Enter 编辑工作区、n 本地联网、R 刷新；测试 `f5_permissions_lists_all_models_and_applies_realtime` 等。
- **F6 控制台（全部模型设置，实时生效）**：`OverlayKind::Console`；`open_console_overlay` 加载 `console_models = detected_models()` 默认选中激活模型；列表展示全部本地/在线模型（激活绿色高亮、状态/可用性）。Tab 切换列表/设置焦点；设置区显示模型信息、权限摘要、在线提供方/Dsh 设置信息；本地/提供方模型显示 8 项可编辑参数（温度/top_p/最大输出/上下文预算/top_k/思考强度/思考预算/自动参数标记），通过 `adjust_console_setting` 写入 `config.model_params[model_key]`（首次修改从全局 `[params]` 复制；D 删除覆盖恢复继承），并立即保存到 config.toml；`request_params_strata/generic`、`effective_context_budget`、`prompt_budget`、context.rs 上下文预算读取 `active_model_params()`，因此激活模型修改实时用于下一次请求；未激活模型保存后激活即生效。DSH 参数只读（服务端管理）+ 后端操作：Strata S/X/T/V/P、DSH L/O/N/P/R、提供方 R/P、A DeepSeek API Key、W 账号网页登录、R 刷新探测/余额；测试 `f6_console_lists_all_models_and_saves_per_model_settings_realtime`。
- **F6 实时硬盘本地模型监测与更换模型（v0.30.0 旧 /console 面板；现由 F2 服务设置统一承载）**：`local_services.rs` 新增 `LocalDiskModel`、扫描器与候选模型构建；`open_console_overlay` 立即启动 `spawn_local_disk_scan()`（`spawn_blocking` 后台扫描，事件 `AppEvent::LocalDiskModelsScanned { seq, result }`，seq 丢弃过期结果）；on_tick 在控制台/选择器打开时每 5 秒自动重新扫描，同时周期刷新 `console_models`、本地服务与提供方探测。扫描目录：`OLLAMA_MODELS`/`~/.ollama/models`（解析 manifests + 校验 blobs 存在可读，模型名如 model:tag）、`~/.lmstudio/models`、`~/.cache/lm-studio/models`、`~/.local/share/lm-studio/models`、`~/.cache/huggingface/hub`（models--org--repo，校验 config.json 或权重）、`~/.cache/llama.cpp`、`~/.local/share/llama.cpp`、`~/llama.cpp/models`、Strata 缓存/数据目录、`~/models`、`~/.models`、`RMAT_MODEL_DIRS` 环境变量及 Strata/各本地提供方配置的 `model_dir`；通用目录递归查找 .gguf/.ggml/.safetensors/.bin/.pt/.pth/.onnx/.awq/.gptq，要求文件非空、可打开、非符号链接目录循环，去重/排序/限制条目数。`console.rs` 控制台模型列表中选中任意本地模型（Strata 或本地提供方，含未激活）按 M 打开 `OverlayKind::LocalModelPicker`（`draw_local_model_picker`），候选 = 硬盘监测模型 + `detected_models` 本地模型 + 本地服务模型（去重）；↑↓/PgUp/PgDn/Home/End 选择，R 重新扫描，Enter 更换：Strata 写入 `selected_local_model`/`config.strata.model` 并更新当前会话模型；本地提供方将新模型追加到 `config.providers[*].models`、写入 `default_model`、`provider_choices`、更新 `ProviderState.models/config`、当前会话模型并持久化 config.toml；刷新工作区/历史/控制台/服务与候选。控制台底部/设置区显示实时硬盘模型数量、名称/格式/大小/来源/路径摘要及「M 更换模型」提示；`OverlayKind::LocalModelPicker` 与 `LocalServiceConfig` 在 `keys.rs`/`ui/mod.rs` 路由，F4/F6 与其他弹层互斥逻辑沿用。测试：`f4_local_services_list_config_and_start_stop_restart`、`f6_monitors_disk_local_models_and_changes_local_model`；live tmux 实测见 README。
- **F7–F11 为空与 F12 系统设置**：`OverlayKind::SystemSettings`；`settings.rs` 行结构 = 语言(0)/主题(1)/截断滚动(2) + `config.mcp_servers` 插件启停行 + F1–F12 快捷键行（3+plugins+12 行），↑↓/PgUp/PgDn/Home/End 选择，←→/Enter/Space 调整。语言切换即时影响侧栏底栏快捷键标签/侧栏标题/帮助标题与底栏/F12 面板；主题切换 `app.theme` 并写回 `ui.theme`；截断滚动开关控制 `ui::draw` 是否 `set_marquee_phase`；插件行切换 `mcp_servers[i].enabled` 并 `refresh_mcp_servers`；快捷键行循环 `SYSTEM_SHORTCUT_ACTIONS`，选择非空动作时自动清除同动作的旧按键（无冲突/去重）；每次修改调用 `persist_config` 保存到默认 `config.toml` 并显示已保存 toast；底栏 `sidebar_footer_row` 动态显示当前 F1–F12 绑定与语言（8 列标签网格，共 6 行）。测试 `f12_system_settings_persists_all_options_and_shortcut_dedupe`。
- **验证**：157 单元测试 + 8 集成测试全绿，fmt/clippy 全绿；tmux 顺序实测 F2（仅当前激活模型+当前项目历史）→F3（全部本地/在线模型用量/余额与激活标记）→F4（全模型选择与激活高亮）→F5（全模型权限列表与实时保存 [model_permissions]）→F6（全模型控制台与按模型独立温度保存 [model_params]）→F7–F11（无任何弹层）→F12（语言 en-US/主题/关闭滚动并写入默认 config.toml，核验 language/theme/marquee_enabled/shortcuts/model_permissions/model_params）。

### 5.32 运行过程进度与预计剩余（ETA）

- 模块 `src/app/progress.rs`：`ProgressInfo { label, stage, elapsed_ms, progress: Option<f64>, eta_ms, tokens, target_tokens, tok_per_sec }`；`summary()` / `compact()` 输出「进度 N% · 阶段 · 已用 X · 预计 ~Y · tok/s · token/target」，`bar(width)` 生成方块进度条；无历史/等待审批时 `progress/eta` 为 `None`，不显示虚假 ETA。
- 本地/后台/并行模型生成：`active_local_progress` / `active_dsh_progress` / `model_run_progress_value` 计算：目标 token 取本会话已完成助手消息历史平均 completion（最多最近 8 条，≥32），否则 `max_tokens.clamp(96,512)`；当前 completion 优先 stats.completion_tokens，否则 `estimate_tokens(content+reasoning)`；tok/s 取 stats 或按已用时间估算；`token_progress` 计算百分比（0.02–0.95，接近/超过目标标「接近完成」并给安全 ETA）与剩余 token/tok/s 的 ETA（最小约 0.8s）。
- DSH 回合：`active_dsh_progress` 依据 `approval_queue` / `run_state.pending_input` / 工具 WaitingApproval 显示「等待审批/输入」（无 ETA）；运行中工具显示「调用工具 i/n」与完成比例，ETA 用本会话已完成工具平均耗时（最多 8 个）减去当前工具已用；否则用本会话已完成助手平均 elapsed_ms 估算回合进度与剩余（超过平均标「接近完成」并给 ~1.2s 安全 ETA）；无历史则仅显示已用与阶段。
- UI 集成：主界面待输出助手消息插入 `[████░░░░] 进度条 + summary`（`message_progress`）；思考窗格标题附 `active_progress().compact()`；顶部模型状态面板（`models.rs`）与模型状态右侧模型列表（`model_progress_for_key`）为运行中模型附 `compact()`；工具面板 `build_tool_lines` 用已完成工具平均耗时计算运行中工具的进度与「预计 ~ / 即将完成」；输入框标题显示录音/转写计时 `VoiceState.started_at` / `processing_started_at`；`active_progress_entries` 汇总活动/后台工作区/并行任务/语音转写进度。
- 测试：`local_progress_uses_history_average_and_streaming_tokens`、`dsh_progress_handles_average_and_tool_stages`、`model_run_progress_reports_tokens_and_eta`、`releasing_alt_or_left_stops_recording` 及历史过滤断言；共 173 个单元测试。

### 5.34 F2 服务设置统一面板（v0.31.0）

- **目标与默认快捷键**：F2 更名为「服务设置」，将原 F2 历史、F3 用量余额、F4 模型/本地服务选择、F5 模型权限、F6 控制台全部按类别整合到 F2 的分层面板；v0.33.0 起 F3 调整为模型会话（当前模型全部项目会话），F4–F11 默认空；F1 帮助、F12 系统设置保持。旧面板代码保留兼容，通过 /history、/usage、/model、/permissions、/console、/params、/mode、/strata、/dsh 等命令访问；新增 /services 与 /service 命令直接打开 F2 服务设置；旧 config 的 F2=history 自动迁移为 service_settings。
- **状态与模块**：新增 `src/app/services.rs`（状态类型 `ServicesTab/ServicesLevel/ServiceTarget/ServicesPendingReturn/OnlineServiceEntry/ServicePanelRow/ServiceRowAction/ModelPanelRow/ModelRowAction/OnlineProviderEditorForm/ServiceModelSearchState` 与方法）；App 新增 `services_tab/services_level/services_selected/services_scroll/services_service/services_service_selected/services_service_scroll/services_model/services_model_selected/services_model_scroll/services_pending_return/online_provider_editor/service_search`；新增 `OverlayKind::Services/OnlineProviderConfig/ServiceModelSearch`；`app/local_services.rs` 新增 `LocalServiceEntry` 下载命令 `download_command` 配置、`open_service_model_download/effective_download_command`、服务配置/模型选择器返回服务设置标记；`ProviderConfig` 与 `StrataConfig` 新增 `download_command`（serde default；config.toml 持久化）。
- **服务列表（层级 1）**：`open_services_overlay` 刷新本地服务、启动硬盘扫描、探测提供方/Strata、连接 DSH 时刷新会话与账号；Tab 切换本地/在线。本地列表 = `local_services::refresh_local_services` 汇总的 Strata + config/自动发现/系统预置本地提供方 + 合成的「本机硬盘本地模型监测」条目；在线列表 = 在线 DSH + config/自动发现在线提供方 + 两个快速新增入口（DeepSeek API Key、DeepSeek 账号网页登录）。已配置且运行成功/可用的服务绿色高亮；本地列表支持 S/X/T/V 快捷启停/重启/检测、E 配置、R 刷新；↑↓/PgUp/PgDn/Home/End 选择、Enter 打开服务设置、Esc 关闭；下方显示选中项摘要。
- **本地服务设置（层级 2）**：`service_panel_rows` 为选中的本地服务生成配置项（Profile/Base URL/当前模型/模型列表/默认模型/模型目录/启动/停止/重启/下载命令）、操作项（启动服务/停止服务/重启服务/检测服务/查找并下载模型（在线）/刷新服务与模型列表）和自动发现的模型列表；服务运行中才列出可用本地模型，未运行/为空显示提示；下方固定显示服务详情（地址、状态、当前模型、来源/配置、CLI、PID、模型目录、启动/停止/重启命令、硬盘模型数量与配置文件路径、最近操作）。配置项 Enter 打开 `LocalServiceConfig`（带返回服务设置标记）；服务启停/重启复用 `open_local_service_action`（后台脱离+PID 记录/停止命令/重启命令/Strata 内置操作）；「查找并下载模型（在线）」打开 `ServiceModelSearch`（HuggingFace GGUF 搜索、Ctrl+D 直接下载输入名称、命令模板 {model} 后台执行，日志 data/logs，事件 `LocalServiceDownloadDone`）；「本机硬盘模型监测」面板列出实时扫描结果（`DiskRescan/DiskModel` 项，每 5s on_tick 重新扫描）并可查看磁盘模型路径。
- **在线服务设置（层级 2）**：在线 DSH 行：服务地址/用户名/密码/API 令牌（Enter 打开 Login 并设置 `services_pending_return=Service(Dsh)`）、网页登录（自动获取权限，W，AccountAuth）、本机 DSH 一键连接、连接/重连、退出登录并停止服务、刷新会话/账号、新建会话、账号登录检测；连接成功且 `dsh_catalog` 可用时列出全部在线 DSH 模型。在线提供方行：服务名称/Base URL/API Key（脱敏显示）/API Key 环境变量/模型列表/默认模型/余额查询地址（Enter 打开 `OnlineProviderConfig` 表单，API Key 留空保持不变、输入覆盖后加密保存）、网页登录（自动获取权限）、测试连接/刷新模型与余额、DeepSeek API Key 快速验证更新；提供方可达时列出该服务所有可用在线模型；下方固定显示在线服务详情（地址、状态、认证脱敏、模型数/当前模型、余额、配置文件）。认证/快捷配置弹层（Login/DeepSeekKey/AccountAuth）Esc 或成功后通过 `services_pending_return` 自动返回服务设置面板（或在线列表），连接失败保留错误弹层。
- **模型设置与详细信息（层级 3）**：服务面板模型行 Enter 进入 `ServicesLevel::Model`（`services_model` 保存当前模型快照并随事件/探测刷新）。`model_panel_rows` 按后端生成：切换/激活模型；本地服务启动/停止/重启/检测；在线服务测试/重连/刷新账号余额；本地/在线提供方 8 项模型参数（温度/top_p/最大输出/上下文预算/top_k/推理强度/思考预算/自动参数标记；走 `model_params_for_key_mut` 并持久化，D 恢复继承全局）；DSH 推理强度/思考档位（读取 `dsh_catalog` 模型 efforts，按当前激活模型持久化 config.dsh.model 并通知活动 DSH 会话切换）；权限与审批 7 行（读取/权限预设、审批方式、写入/编辑文件、命令执行、网络访问、其他工具、工作区范围；复用 `perm.rs` `adjust_permission_row`/`selected_permissions_mut`/`permissions_editor`，实时保存 [model_permissions]）；历史会话/项目入口（复用 `open_history_overlay`，打开旧双栏历史/项目/删除面板）；刷新用量余额；本地模型更换模型（M，复用 `LocalModelPicker` 并返回服务设置）；本地联网开关 N（`toggle_local_network_from_ui`）。下方固定显示 `model_info_lines`：运行/激活/可用状态、模型键/端点、Token 总量/输入/输出/缓存读/缓存写、参与会话数、余额、推理强度、权限摘要与逐项读写/命令/网络/工具/审批、工作区范围、当前项目、本地联网开关、模型路径（匹配硬盘扫描模型或回退服务 model_dir/端点）与参数模式。←→ 小步调整参数/权限（Ctrl+←→ 大步），Enter 执行/编辑/切换，H 历史，M 更换模型，R 刷新，Esc 返回服务。
- **事件与状态同步**：on_tick 在 Services 打开时每 24 tick 刷新服务/模型快照、每 72 tick 探测提供方与 Strata、每 5 秒扫描硬盘模型；`ProvidersDiscovered/StrataProbed/StrataInit/StrataOpDone/LocalServiceOpDone/LocalDiskModelsScanned` 刷新服务状态/模型快照/候选；`ServiceModelSearchResults` 更新在线搜索结果；`LocalServiceDownloadDone` 提示并重扫；模型激活使用 `services_activate_model`（Strata/提供方/DSH，切换后端/工作区/历史并保持服务设置弹层）。快捷键/帮助/侧栏标题/底栏标签/旧面板标题/命令说明/README/架构文档同步更新；侧栏底栏 F2 显示 服务设置（英文 Services），标签宽度 8、总宽 26。
- **测试**：`f2_service_settings_local_and_online_flows_settings_and_details`（本地服务配置/模型自动发现/模型设置参数权限工作区持久化/信息详情/模型更换/在线提供方配置编辑/在线模型激活/DSH 连接设置与登录返回/硬盘模型入口）、`f2_local_service_panel_start_stop_and_disk_rescan`、`f2_dsh_model_reasoning_effort_and_model_details`、`f2_shortcut_migration_and_sidebar_label`，并更新 F12/快捷键/本地服务字段数测试；live tmux 实测见 README。

### 5.35 输入框全屏、滚动条与鼠标支持（v0.32.0）

- **状态与快捷键**：App 新增 `input_fullscreen`、`input_scroll`、`input_scroll_manual`、`input_view_top`、`input_total_rows`、`input_visible_rows`、`input_scrollbar_drag`；新增 `app/input_view.rs`（`toggle_input_fullscreen/reset_input_scroll/scroll_input_view/update_input_scroll_from_mouse/input_scrollbar_at`）。主界面 `handle_editor_key` 最前处理 `Alt+Enter`：切换输入框全屏/复原、聚焦输入框、清空手动滚动状态并提示；不再插入换行（换行仍为 Shift+Enter / Ctrl+J；弹层编辑器内 Alt+Enter 行为不变）。全屏/复原保留文本、光标、生成/排队/附件/语音状态。
- **全屏渲染**：`ui::draw_inner` 在无弹层且 `input_fullscreen` 时调用 `draw_fullscreen_input`：输入框铺满整个终端（隐藏侧栏/头部/模型状态/对话/右列/排队区），底部保留 1 行状态栏（提示 Alt+Enter 恢复、滚轮/PgUp/PgDn 滚动、发送/换行/命令帮助）并可显示 toast；`ui_rects` 仅登记 input 区域；命令菜单仍在全屏输入框内显示；弹层打开时背景回到普通布局，弹层关闭后继续保持全屏。
- **输入布局与滚动条**：`layout_input` 接收 `manual_top: Option<usize>` 并返回 `lines/total_rows/visible_rows/top/max_scroll/cursor_row/cursor_col/cursor_visible`。默认自动顶部跟随光标；手动滚动时使用 `input_scroll` 并允许光标在视口外隐藏；普通按键/粘贴/历史文本写入重置手动滚动。普通/全屏输入框在 `max_scroll > 0` 时于右侧边框调用 `draw_scrollbar_bg` 绘制轨道/滑块（背景 p.panel），标题显示行范围 `行 x-y/总行数`；`draw_input` 更新 App 的视口字段。
- **鼠标与键盘滚动**：`handle_mouse` 新增 Drag/Up 处理；滚轮命中输入框调用 `scroll_input_view(up, 3)`；左键点击输入框文本区聚焦并恢复光标跟随，点击/拖动右侧滚动条（`input_scrollbar_at`）按轨道位置映射顶部行（`update_input_scroll_from_mouse`）并保持拖动状态；全屏且输入框聚焦时 `PgUp/PgDn` 滚动输入视口 ±8 行（普通模式仍滚动对话窗格）；普通输入框同样显示滚动条并支持滚轮/点击/拖动。
- **测试与同步**：`input_fullscreen_alt_enter_scrollbar_and_mouse_support`、`layout_input_scrolls_and_tracks_cursor_visibility`；live tmux 验证 60 行输入全屏标题行范围、右侧滚动条滑块、PgUp 视口移动、SGR 鼠标滚轮上滚与 Alt+Enter 复原；帮助/状态栏/欢迎页/README/架构文档同步更新。

### 5.36 F3 模型会话：当前模型全部项目会话列表与切换（v0.33.0）

- **快捷键与配置**：`SYSTEM_SHORTCUT_ACTIONS` 新增 `model_sessions`（模型会话 / Model Sessions）；`SystemShortcutsConfig` 新增 `version`（默认 `SHORTCUTS_VERSION=2`）与默认 `f3="model_sessions"`；`normalize` 在 version<2 时若 F3 为空则迁移为 model_sessions 并写入 version=2，显式清空 F3（version=2）保留；既有 history→service_settings 等迁移顺序保持。`OverlayShortcut::ModelSessions` 与 `Sessions` 通过 App 的 `history_all_projects` 区分：F3 仅匹配全部项目模式，F2 历史密钥仅匹配当前项目模式；`execute_system_action("model_sessions")` 调用 `open_model_sessions_overlay`，F2/旧 /history 调用 `open_history_overlay`；新增 /model_sessions 命令。
- **范围与切换**：`open_history_overlay` 置 `history_all_projects=false`，`open_model_sessions_overlay` 置 true；共用 `open_history_overlay_with_scope`（清空项目筛选、DSH 连接时刷新会话、重建条目并选中当前会话/新建行）。`rebuild_history_entries` 仍先按 `history_session_matches_active_model` 过滤为当前激活模型（后端 + 模型键；DSH 同 provider/base model，新会话行也保留），最终可见列表在 all-projects 模式保留全部项目的非 new 条目，否则按当前项目过滤；新建行提示文案按模式区分。切换仍使用 `apply_history_selection`：本地会话 `load_local_session` 载入会话并在 `local_session` 中恢复其 project_path、`save_workspace_state` 同步当前项目/工作区；DSH 在线会话 `spawn_load_dsh_session` 从缓存或远端 cwd 设置 `dsh_project_path`；离线缓存 DSH 直接恢复其 project_path；Enter 后关闭弹层完成切换。外部模型/项目切换、DshLoaded 等继续调用 `refresh_history_entries_following_current`（保留当前范围并高亮当前会话）。项目选择器、删除会话/项目确认与刷新沿用现有逻辑并保留 all-projects 状态。
- **渲染**：`draw_sessions` 在 all-projects 模式标题为 `模型会话 · <快捷键或/model_sessions> · 当前模型 … · 全部项目 · 共 N 条 · Enter 切换`，当前项目模式为 `历史会话 · 当前模型 … · 当前项目 …`；空列表提示区分模式；左侧每条会话第二行在 all-projects 模式追加 `· 项目 <path>` 以区分不同项目的同名会话；右侧预览继续显示项目地址；底部 Enter 标签为切换/新建 vs 打开/新建；F3 为开关式（再次按下关闭），在 F2 历史弹层按 F3 会切换到全部项目模式。
- **测试**：`f3_model_sessions_lists_all_projects_for_current_model_and_switches`（跨两项目列出当前模型会话、排除其他模型、Enter 切换同步项目、F3 开关、F2 仅当前项目、F2 历史内按 F3 切换全项目）；`f2_shortcut_migration_and_sidebar_label`（version=0 空白 F3 迁移、version=2 显式清空保留）；快捷键/F12 默认测试更新；live tmux 实测见 README。

### 5.37 DSH 模型用量确定性聚合与详情抖动修复（v0.33.1）

- **问题**：DSH 会话的模型键包含思考档位（`dsh::<provider>/<model>@<effort>`），`model_usage_totals` 按完整模型键分别汇总；`usage_for_detected_model` 旧逻辑先精确查键，未命中时遍历新 HashMap 并用 `contains(provider/model)` 返回第一个命中项。HashMap 每次随机迭代顺序不同，导致 F2 模型详情下方 Token/参与会话数在多个档位的用量间逐帧跳动（实测 10825/4 会话 ↔ 3067950144/3 会话）。
- **修复**：`usage_for_detected_model` 对 DSH 模型提取 `dsh::` 后、`` 前的 `provider/model` 基础键，确定性累加所有同基础键（全部思考档位）的 `TokenTotals` 与会话数；同时用基础键精确比较，避免 `deepseek-flash-lite` 等相似模型或 `deepseek-account` 等其他提供方混入。非 DSH 模型仍按精确模型键读取。F2 模型详情、F3 用量/余额与更新逻辑共用该结果。
- **测试**：`dsh_model_usage_aggregates_all_reasoning_efforts_deterministically`（多档位聚合、相似模型/跨提供方排除、缺失当前档位键时重复调用结果恒定）；live tmux 实测 DSH 首个模型详情 Token 行连续 11 秒 0 次变化。
- **v0.34.0 补充**：① 弹层打开期间禁用跑马灯（`ui::marquee_phase_for`）以消除截断文本/背景窗格滚动造成的抖动；② `handle_providers_discovered` 对在线提供方余额状态为 `BalanceStatus::Unsupported` 时不再自动重复 `refresh_provider_balance`（原先每 72 tick Services 探测后 Loading→Unsupported 导致余额文字周期性闪烁）；③ DSH 远端自动标题只更新空/通用（新会话/未命名会话）标题，不覆盖新会话面板设置的自定义名称。

### 5.38 新会话保存位置与 PRJ/UD 完整归档（v0.34.0）

- **新会话面板**：所有模型（Strata / Provider / DSH）通过 `new_session()`（Ctrl+N、/new、F2/F3 历史新建、服务/DSH 面板新建等）创建空白会话后调用 `open_new_session_setup()` 弹出 `OverlayKind::NewSessionSetup`。`NewSessionSetupState` 保存会话名称、项目地址、文件夹三个 `InputEditor`、焦点与错误；`handle_new_session_setup_key` 支持 Tab/↑↓ 切换字段、edit_buffer 编辑、粘贴单行化、Enter 确认、Esc 取消（保留空白会话）；`draw_new_session_setup` 渲染说明、字段与动态保存位置预览及错误。`submit_new_session_setup` 校验名称非空，调用 `archive::prepare_session_archive_dirs` 解析：项目地址展开 ~/相对路径并创建，文件夹只允许相对子目录（留空或 . = 项目地址本身；拒绝绝对路径与 ..），创建 `<项目文件夹>/PRJ` 与 `<项目文件夹>/UD`（真实绝对路径），走 `set_current_project_path` 登记项目并同步终端 cwd，然后写入名称与路径：本地写入 `local_session.title/project_path/prj_dir/ud_dir` 并保存；DSH 写入 `dsh_title/dsh_project_path/dsh_prj_dir/dsh_ud_dir` 并保存 workspace；最后立即 `sync_session_archive()`。新会话面板设置的自定义 DSH 名称不会被远端自动标题覆盖（`update_dsh_title_from_remote` / `dsh_title_is_generic`）。
- **会话/工作区持久化**：`Session` 新增 `prj_dir`/`ud_dir`（serde skip empty，`Session::new` 置空，`dsh_cache` 保留 existing）；`WorkspaceState` 与 `ModelWorkspaceState` 新增 `local_prj_dir/local_ud_dir/dsh_prj_dir/dsh_ud_dir`；`ModelWorkspace` 新增 DSH 归档字段；App 新增 `dsh_prj_dir`/`dsh_ud_dir`；`build_restore_plan` 加载缓存/workspace 的归档字段，`workspace_state_snapshot`/`active_workspace_link`/`workspace_link_from_space`/`save_active_model_space`/`build_workspace_for_target`/`switch_to_model` 同步保存恢复；空白但配置了归档的本地会话也保存 local_session_id 以恢复名称/路径。`set_current_project_path` 仅在实际切换项目时清除旧归档绑定；`new_dsh_session` 清空 DSH 归档绑定；`spawn_load_dsh_session`、离线 DSH 历史选择、`DshConnected` 缓存恢复与 `DshLoaded` 均恢复缓存中的 PRJ/UD，`save_dsh_cache` 写回 Session 字段。
- **模型工作目录**：`local_project_root()` 优先返回 `local_session.prj_dir`（自动创建/canonicalize），否则沿用项目地址解析，因此本地模型文件工具与命令 cwd 全部落入 PRJ；DSH `send_dsh` 新建会话的 cwd 优先取 `dsh_prj_dir`（否则项目地址/权限工作区/默认），并行 DSH 目标同样优先 PRJ；项目根仍保存于 `project_path/dsh_project_path` 用于历史/项目筛选。
- **UD/PRJ 归档**：`archive.rs` 实现 `sync_session_archive`（仅当 UD 非空）：在 UD 原子写入（0600）`chat.md`（完整聊天/执行/思考/工具记录与双语标签）、`chat.json`（完整结构化消息/元数据/工具全字段）、`execution.md`（逐轮执行结果/错误/耗时/token/工具结果）、`thinking.md`（思考过程完整原文，中文/English 原文均不翻译不截断，仅双语标签）、`tools.md`（每次工具调用完整参数/输出/状态/起止时间）、`property_files.md`（递归列出 PRJ 文件/大小/修改时间）、`README.md`（目录说明）；工具 `full_args`/`full_output` 字段保存完整参数/输出（模型 DSH 解析与本地工具均填充；UI 摘要 `args/output` 保持原截断）。`save_local_session` / `save_dsh_cache` 每次保存同步归档，setup 提交与 `shutdown` 也同步；模型工具执行写入 PRJ 后随工具结果保存刷新 `property_files.md`。
- **测试与同步**：`new_session_setup_creates_prj_ud_and_full_archive`（面板字段/校验/目录/完整归档内容/思考中英文/工具 full_args+full_output/PRJ 清单/非法文件夹拒绝）、`new_session_setup_supports_dsh_and_workspace_archive_fields`（DSH 标题/路径/cwd/缓存字段/归档同步）、`overlay_disables_marquee_to_prevent_info_jitter`；live tmux 实测本地 Strata 与 DSH 新会话面板创建目录、发送消息后 UD 归档与标题保留；F1 帮助、状态提示、README 与配置/目录说明同步。

## 6. 渲染：左右分栏 + 排队区 + 监控侧栏

- 根布局：侧栏（宽度 ≥112 且高度 ≥24）+ 主区。宽屏（主区 ≥78 列）主区为头部 3 行 + 顶部一行（模型状态左侧 + 模型列表右侧同高齐平，行数取两者条目数较大值 clamp 1–4）+ 主体左右两列 + 状态栏 1 行：左列 55% = 执行过程与结果（Min 3，聚焦时占满内容区）+ 排队固定区（仅队列非空，最多 min(队列长度,4)+2 行）+ 输入框（1–6 行 + 边框）；右列 45% = 思考过程（Min 4）+ 模型调用工具（按内容自适应）+ 系统命令行（默认高度与输入框一致），焦点为 Thinking/Tools/Terminal 时对应窗格占满整列右列，失焦恢复。头部右侧显示连接状态、ctx 已用/设定，在线模型在其后显示余额（`app.header_balance_status()`，连接/切换后自动刷新，`/balance` 刷新并 toast）。窄屏退化为原单栏垂直布局。命令菜单向上覆盖于输入框上方，并从输入框左侧向右扩展至主区最右（保留 2 列边距，几何由 `command_popup_rect(body, input, height)` 计算，宽度随窗口/主区缩放，不再固定 58 列）；命令名称列按当前匹配项最长名称自适应，描述列使用剩余宽度。
- 对话区：空会话欢迎页；有消息且内容宽度 ≥78 时左右分栏（左 55% 执行过程与结果、右 45% 上下分为思考过程/模型调用工具/系统命令行），独立滚动（`scroll` / `think_scroll`，工具面板自动跟随最新）；窄屏合并单栏。窄屏/小高度下头部右侧会被裁剪，状态栏保留。
- 排队固定区：圆角边框（暂停时 accent2，生成中 accent，空闲 green），标题显示数量、`按 #1→#N 从上到下执行`、状态和快捷键提示；行内容为选中标记 + `#执行序号` + 摘要文本，选中行反色。
- 弹层共 25 个（F1..F10 / Alt+反引号 / Alt+H / Alt+↑↓ / Alt+→ 等均为开关，再按关闭，Esc 关闭）：帮助、登录、Strata、历史、历史对话、历史输入、最近有效命令、所有命令、项目会话、模型、DSH、参数、权限、队列、审批确认、退出确认、重命名、保存、用量余额、后端提供方、思考详情、工具详情、排队快捷面板、上传类型选择、上传路径输入。审批/编辑类弹层在正文中显示光标标记 `▌`；登录弹层使用真实终端光标。
- 系统监控侧栏与欢迎页信息（硬件/参数/权限/队列/导出提示）均实时读取 App 状态。

## 7. 持久化

| 路径 | 内容 | 权限 |
| --- | --- | --- |
| `~/.config/rmat/config.toml` | 配置（含 [params]、[permissions]、[voice]、[[providers]]；服务器地址/API key 等字段 AES-256-GCM 加密） | 0600 原子写 |
| `~/.config/rmat/dsh_account.toml` | DSH 地址、用户名、密码、令牌（字段 AES-256-GCM 加密） | 0600 原子写 |
| `~/.local/share/rmat/sessions/<id>.json` | 所有后端会话（DSH 缓存用远端 id） | 0600 |
| `~/.local/share/rmat/input_history_scopes.json` | 按模型工作区键 + 会话 ID 保存的输入历史/有效命令（旧版 input_history.json 迁移，0600 原子写） | 0600 |
| 用户指定导出路径（默认 `~/rmat-exports/`） | Markdown / JSON / TXT 聊天记录 | 0600 原子写，父目录自动创建 |

此外项目会话/明细/导出保存在 `<项目>/.rmat/{sessions,conversations,exports}`（旧 `<项目>/.mt` 自动迁移）；`workspace.json` 记录活动模型键与 `model_workspaces`（各模型项目/会话/DSH 引用）用于重启恢复，不存正文。主密钥由 Secret Service / systemd-creds (<config_dir>/master.key.cred) / 0600 master.key 或 `RMAT_MASTER_KEY` 提供，不随配置保存。队列与待确认审批/事件流 Cookie 仅保存在内存，不写入磁盘。

## 8. 测试策略

- **173 个单元测试**：工具函数（折行/截断/标题/金额/token/系统监控解析）、输入编辑器/逻辑行光标/历史保留、配置路径迁移、配置/凭据/Provider/Permissions 序列化与解析、ModelParams clamp、硬件档位与合并、SSE 解析/跨分片 UTF-8、请求体参数、DSH 信封/事件/用量/钱包/目录/权限目录/会话权限投影、提供方模型合并与余额、上下文预算裁剪、权限工具分类与范围、导出格式/路径/0600 权限、$events mux/waterfall 解析、队列管理/暂停/自动续跑/审批弹窗/补充要求/自动策略/权限弹层持久化/重命名/退出确认（快捷键禁用、运行中确认、停止模型与直接退出、DSH 等待事件）、项目地址设置/新建继承/项目分组与筛选、DSH tool/call＋tool/result 合并、思考历史对话折叠/定位高亮/重置、需求提交时间/实时耗时/旧会话推导、启动恢复/项目目录会话存储迁移/项目导出限制、窗格焦点与快捷键开关（含 Alt+4 开关系统命令行）/多模型独立工作区并发切换与后台完成路由/历史输入记录与历史有效命令分离过滤/语音 Alt+← 按下/松开结束/进度与 ETA 估算/后台历史同步、真实 PTY Shell 执行/状态持久/中文输入/退出事件、队列 b 光标绑定移动、旧 .mt 项目目录迁移、本地模型工具调用解析/项目真实路径规整/本地工具读写编辑与越界拒绝/本地工具审批落盘、MCP 工具/结果/JSON-RPC 解析与禁用服务器过滤/Agent 模式与 MCP 命名/中文 IME 输入/鼠标点击与滚轮、附件识别与多模态 content parts/上下文用量估算/上下文压缩摘要与预算保障/本地联网密码验证与默认关闭校验/web_search/web_fetch 解析抓取与网络命令识别/Alt+U 暂存附件面板列表/删除/清空/F9 按模型隔离权限与持久化/命令菜单铺满与窗口缩放几何/历史按当前模型隔离并随模型/会话切换跟随/输入历史与有效命令按模型+会话分范围及 DSH new 占位迁移/DeepSeek 账号授权后检测（凭据/资料/可路由账号模型）与仅检测通过显示已登录/F1-F12 新快捷键映射与动态分发（F2 当前模型+项目历史、F3 全模型用量/余额、F4 全模型选择、F5 全模型权限实时生效、F6 控制台按模型独立参数实时生效、F7–F11 空绑定、F12 语言/主题/插件/快捷键去重/滚动开关设置持久化）/F1-F10 分类导航（F2 本地/在线分组与去重、F5 全部模型跨后端切换与档位、F7 参数分区顺序、F6 重复 U 移除、快捷键映射）、多模型状态/并行流式 token 与完成写入/无连接跳过、项目对话明细文件夹与逐轮清理/思考工具选择与详情/Alt+1..4 与自定义快捷键、排队快捷面板/输入框方向键/历史有效输入与最近命令/语音输入/上传面板/命令与路径 TAB 补全/Shift+数字取消、App 调参/多提供方会话隔离/历史条目/命令菜单。
- **8 个集成测试**（进程内 HTTP Mock）：本地 SSE/参数/探测/鉴权；DSH Basic Auth/握手/列表/错误认证；DSH 回合轮询与 cancel；DSH 账号资料与钱包；提供方探测与余额；stream_options 重试；`$events/result` 使用事件流 Cookie 回传；假 strata CLI 控制面。
- **实时联调**：Rust demo mock（rmat-demo）、本机 DSH Web + 可控工具调用 Mock（触发 write 工具的沙箱拒绝 → 升级审批 → 确认/拒绝/补充要求/自动批准/类别拒绝），验证审批事件流与队列叠加；tmux 抓屏验证监控侧栏、排队固定区、F9/F10、Alt 队列快捷键、保存/重命名、DSH 导出与 120×30 小窗口；多模型并发实测（两个在线提供方同时流式运行、Ctrl+Tab/Alt+./Alt+, 切换后项目/会话/记录独立、后台完成写回、模型状态右侧模型列表运行状态、F8 侧栏底栏网格对齐、Alt+4 系统命令行开关）；凭据加密迁移实测（旧明文配置启动后自动变为 rmat-enc:v1 密文且无明文残留）；进度/ETA 实测（慢速流式模型运行中显示进度条、已用、预计 ~Xs 与 tok/s；松开 Alt 结束录音由单元测试与终端按键释放协议接入验证）；历史面板仅展示过滤后的输入记录/有效命令。`cargo fmt --check` 与 `cargo clippy --all-targets -- -D warnings` 全绿。
