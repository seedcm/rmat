# 在线 DSH 接入协议与实现说明

本文记录 RMAT 连接“在线 DSH”（DeepSeek Harness Web）所用的协议与边界。内容是针对开发环境中 DSH `0.2.2-rc.5` 实测所得，不是 DSH 官方稳定性承诺；DSH 升级后请以实际服务端为准重新验证。

## 1. 在线部署形态

> **重要：DSH ≠ DeepSeek 开放平台/官方 API。** DSH 是自建的 `dsh web`（DeepSeek Harness Web）；`https://platform.deepseek.com` 是 DeepSeek 平台网站，`https://api.deepseek.com` 是 OpenAI 兼容官方 API，两者都没有 DSH 的 `/connect` 与 `/api/session/*` 协议。RMAT 会直接拒绝这些主机并提示；DeepSeek 官方 API 应配置为 `[[providers]]`（`base_url = "https://api.deepseek.com/v1"` + `api_key` / `DEEPSEEK_API_KEY`），不要填进在线 DSH 登录。


DSH Web 可由 `dsh web` 启动，常见在线部署方式是在前面加一层反向代理（Nginx / Caddy）并启用 HTTP Basic Auth：

```
RMAT ──HTTPS/HTTP──► 反向代理（可选 Basic Auth）──► dsh web（127.0.0.1:PORT）
```

- DSH 自己使用 **启动令牌（API 令牌 / Web Token）**：`dsh web` 启动日志打印：

  ```
  dsh web: http://127.0.0.1:39123/?token=<API 令牌>
  ```

  部署时通常通过环境变量 `DSH_WEB_TOKEN` 固定该令牌，或由入口页面重定向到当前进程的令牌。
- 反向代理的用户名/密码属于 **HTTP Basic Auth**，不是 DSH 原生账号系统。RMAT 把用户名/密码与 API 令牌一起放在登录弹层中，正是为了同时覆盖这两层。
- 若通过 SSH 端口转发或反向代理访问，请保证地址中的路径前缀与代理配置一致（RMAT 在基础地址后拼接 `/connect` 与 `/api/...`）。

## 1.1 本机一键连接（复用 dst/dsh 登录，可选）

如果本机已安装并登录 DeepSeek Harness（`dst` / `dsh`，凭据位于 `~/.dsh`），可以不让用户手动输入 URL/Token：

- TUI 登录弹层按 `Ctrl+L`（或 CLI `rmat login --local`）。
- RMAT 执行 `dsh web --no-open --host 127.0.0.1 --port 0`（与 dst 使用同一套 DSH 凭据库/登录），从 stdout 横幅 `dsh web: http://127.0.0.1:PORT/?token=...` 提取地址与临时 Token，随后仍走本文的 `/connect` + `/api/session/*` 协议。
- 本机 dsh web 保持后台运行以复用（PID 记录在 `dsh_account.toml` 的 `local_pid`；日志 `<data_dir>/dsh-web.log` 0600，包含临时 Token）；RMAT 启动/重连/再次一键连接会优先验证并复用，失效则自动重启；TUI `/logout` 会停止该进程。
- RMAT 不读取、复制或解密 `~/.dsh/.credentials.yaml`；DeepSeek 账号/API Key 登录由本机 DSH 自己管理。

## 1.2 DeepSeek 账号网页登录（账号路由 deepseek-account）

RMAT 的 F2 → W（`account/startSignIn`）复用本机 dsh web 完成 DeepSeek 账号浏览器登录（不要求用户把 API Key 填进 RMAT）：

1. `account/startSignIn` args：`{client: AccountClientMetadata, callbackOrigin: "http://127.0.0.1:PORT", loginSource: "web"}`（callbackOrigin 必须为本机 dsh web 的 loopback HTTP 源，dsh web 自身注册 `/oauth/callback`）。
2. DSH 向 DeepSeek Platform 的 `/auth-api/v0/dsh/auth_init` 申请授权地址（`https://platform.deepseek.com/dsh/authorize?...`）并在 `account/getState` 的 `attempt` 中返回 `id` / `phase` / `authorizeUrl` / `expiresAt`。
3. 用户在浏览器完成登录（用户名/密码、验证码等）后，平台回调 `/oauth/callback?code=...&state=...`；DSH 用 PKCE code_verifier 调 `auth_exchange` 换取账号 grant，保存到 `~/.dsh/.credentials.yaml` 的 `deepseek-account-platform/default`。
4. RMAT 轮询 `account/getState`，`attempt.phase == "succeeded"` 后刷新 modelCatalog，优先选择 `deepseek-account` 组模型；F2 → W 始终打开浏览器授权页（不因 DSH 已登录跳过；已登录想直接连接请用 Ctrl+L 或 F2 → 在线 DSH）；`R` 重新生成、`O` 重开浏览器、`Esc` 中止任务；超时 600s 自动 `account/cancelSignIn`。
5. 需要本机已安装 dsh 并能访问 `platform.deepseek.com`；无桌面环境时把弹层中的授权链接复制到浏览器。手动 API Key 方式不依赖本机 DSH。

## 2. 认证与 Cookie 握手

1. RMAT 发送：

   ```http
   GET {base}/connect?token=<API 令牌>&interactions=answer HTTP/1.1
   ```

   如填写了用户名/密码，同时携带 `Authorization: Basic ...`。

2. 成功时 DSH 返回 `302 Found`：

   - `Location: ./api/remote.mux`
   - `Set-Cookie: dsh-auth-<authority-hash>=v2.<payload>.<sig>; Max-Age=2592000; Path=/; HttpOnly; SameSite=Strict`
   - RMAT 要求 Cookie 名以 `dsh-auth-` 开头；只有 WAF/普通网站 Cookie 会被判定“不是 DSH Web 服务”，不继续调用 RPC。

   Cookie 绑定 authority（主机 + 端口）并带有默认 30 天有效期。

3. **关键实现细节**：HTTP 客户端必须禁用自动重定向。RMAT 的实现（`src/dsh.rs`）只读取 302 响应头与 `Set-Cookie`，然后带着该 Cookie 调用 RPC。若自动跟随到 `/api/remote.mux`，请求尚未携带 Cookie，会得到 401。

4. 后续每个 RPC 请求都携带：

   - `Content-Type: application/json`
   - `Cookie: <name>=<value>`
   - 可选 `Authorization: Basic ...`
   - `Accept: application/json`

5. 若 RPC 返回 401/403，RMAT 清空内存中的 Cookie 并重新握手一次；仍失败则报告认证错误。

错误映射：

| 情况 | 用户看到的提示 |
| --- | --- |
| `/connect` 返回 401 | 用户名/密码错误，或 API 令牌无效（/connect 返回 401） |
| `/connect` 返回 403 | 服务器拒绝连接：检查用户名/密码与 DSH 的 Host/可信代理设置 |
| `/connect` 返回 404 | 地址不含 DSH `/connect`：检查地址或反向代理路径前缀 |
| `/connect` 返回 Cookie 但无 `dsh-auth-*` | 该地址不是 DSH Web 服务（常见于 DeepSeek 平台/普通网站）；DSH 需填写 `dsh web` 启动地址，DeepSeek API 改用 `[[providers]]` |
| RPC 返回 403（重试后） | DSH 拒绝该 Remote：检查 HTTP Basic Auth 与服务器信任配置 |
| RPC 返回 404（如 session/modelCatalog） | 地址/路径不是 DSH API（普通网站、DeepSeek 平台或代理前缀错误）；确认地址指向 `dsh web`，DeepSeek 官方 API 请用 `[[providers]]` |
| 网络错误/超时 | 无法连接在线 DSH / 请求超时 / 网络错误 |

## 3. Connection RPC 信封

请求：

```http
POST {base}/api/<namespace>/<method>
Content-Type: application/json
Cookie: dsh-auth-...=...

{
  "type": "client-request",
  "rpcId": "<客户端生成、每次调用唯一>",
  "method": "<namespace>/<method>",
  "payload": { "args": { ... } }
}
```

成功响应：

```json
{
  "type": "server-response",
  "rpcId": "<与请求一致>",
  "result": { "ok": true, "value": { } }
}
```

失败响应（HTTP 状态仍可能是 200）：

```json
{
  "type": "server-response",
  "rpcId": "...",
  "result": {
    "ok": false,
    "error": { "code": "gateway/bad-request", "message": "...", "details": {} }
  }
}
```

RMAT 校验 `type`、`rpcId` 与 `result.ok`，并将 `error.code/message` 包装为 `DshError::Rpc`。带二进制附件（`multipart/form-data`）的 RPC 响应目前不在支持范围内。

## 4. 使用的 Remote 方法

| 方法 | args 形状 | 返回 value（RMAT 用到的字段） |
| --- | --- | --- |
| `session/list` | `{ "_request": {} }` | `items[]`：sessionId、updatedAt、cwd、running、blank、projections.values.title、projections.values.modelSelection.next |
| `session/modelCatalog` | `{}` | default、routableProviders[]、groups[].models[]（含 reasoning.efforts 与 defaultEffort）、failures[] |
| `session/create` | `{ "request": { "cwd"?: "<远端目录>" } }` | sessionId、agentPreset |
| `session/selectModel` | `{ "request": { "sessionId", "provider", "model", "reasoningEffort"? } }` | selected |
| `session/prompt` | `{ "request": { "requestId": "<uuid>", "sessionId", "mode": "queue", "content": [{ "type": "text", "text": "..." }] } }` | accepted: true |
| `session/state` | `{ "request": { "sessionId" } }` | cursor、active、running、queue[]、pendingInput[] |
| `session/events` | `{ "request": { "address": { "kind": "session", "sessionId" }, "maxMessages": N } }` | cursor、records[]（每项形如 {"type":"event","event":{...}}） |
| `session/cancel` | `{ "request": { "sessionId" } }` | accepted: true |
| `session/rename` | `{ "request": { "sessionId", "title" } }` | title、seq（用于 `/rename` 重命名会话） |
| `permissionPresets/catalog` | `{}` | options[]、defaultOptions[]（每项 value/name/description）、defaultPreset |
| `commands/execute` | `{"agentId": "<sessionId>", "line": "/permission <preset>", "submittedAttachments": []}` | commandId、result（kind=success/failed、text） |
| `account/getState` | `{}` | status（`credential-stored` / `signed-out`）、links.usageUrl、links.topUpUrl |
| `account/getProfile` | `{ "client": AccountClientMetadata }` | null，或 `{status:"ready", value:{id, name, contact, avatarUrl}}` / `{status:"failed"}` |
| `account/getBalance` | `{ "client": AccountClientMetadata }` | null，或 `{status:"ready", value:[钱包], bonusWallets:[钱包]}` / `{status:"failed"}`；钱包为 `{currency, balance}` |

`session/list` 中 `origin == "subagent"` 或带 `parentSessionId` 的子代理会话会被过滤掉。

RMAT 创建新 DSH 会话时，将当前会话的项目地址（`[project_path]`；未设置时回退 `[permissions].workspace` / `[dsh].default_cwd`）作为 `session/create` 的 `cwd`；`session/list` 返回的 `cwd` 会自动补入 RMAT 的项目列表与会话项目地址。已有 DSH 会话的工作目录创建后固定，RMAT 中修改项目地址只更新本地项目标记。

`session/list` 的 `projections.values.tokenUsage` 给出会话累计用量（`uncachedInputTokens`、`outputTokens`、`cacheReadTokens`、`cacheWriteTokens`），RMAT 将其解析到 `DshSessionSummary.token_usage`，用于头部 Σ token、F3 历史详情与 F8 用量面板。

`session/list` 的 `projections.values.permissions.currentValue` 给出当前会话的权限预设（例如 `read-only` / `workspace-write` / `danger-full-access` / 主机自定义预设 / `custom`），RMAT 将其解析到 `DshSessionSummary.permission` 用于权限面板展示与发送前比较。

`AccountClientMetadata` 形如：

```json
{ "version": "0.3.0", "locale": "zh-CN", "timezoneOffsetSeconds": 28800 }
```

`version` 为 RMAT 版本，`locale` 固定 `zh-CN`，`timezoneOffsetSeconds` 取本机时区偏移。`getBalance` 返回的余额是十进制字符串（可能带很多位小数），RMAT 展示时最多保留 4 位并去掉末尾 0。

## 5. 事件解析

RMAT 只读取以下事件类型，其余（system/message、system-reminder、tool/ptc-dispatch 等）被忽略：

- `user/message`：仅当 `data.source.kind == "user"` 时进入对话；文本从 `data.content` 的 text 部分拼接。系统注入的 reminder 不会显示。
- `assistant/message`：读取 `data.message.content[]`：
  - `reasoning` → 思考过程
  - `text` → 正文
  - `tool-call` → 工具名称 + 参数摘要（优先 description、command、file_path、path、query 等字段）+ 调用标识 `id` + 原始参数摘要（`args`，最多 200 字符）
  - 模型名取自 `data.message.source.model`
- `tool/call`：读取 `data.callId`、`name`、`arguments` 与事件时间，记录工具调用开始时间、名称与原始参数摘要。
- `tool/result`：读取 `data.message.toolCallId`、`data.message.isError`、`data.error.reason` 与 `data.message.content` 文本，记录结束时间、完成/失败状态与输出摘要（最多 500 字符）；RMAT 用 callId/toolCallId 将 `tool/call` 与 `tool/result` 合并到对应 assistant 消息的 `tool_calls`，没有匹配消息时挂到最后一条助手消息。
- `assistant/message` 的 `data.usage`：`inputTokens`（未缓存输入）、`outputTokens`、`cacheReadTokens`、`cacheWriteTokens`、`totalTokens`。DSH 的计数互斥；RMAT 将其映射为 MessageStats：`prompt_tokens = input + cacheRead + cacheWrite`、`completion_tokens = output`、`total_tokens = totalTokens`（缺省为二者之和），并保留 cache 字段用于缓存命中率。
- `turn/end`：当 `data.reason.kind == "error"` 时生成一条系统错误消息。

## 6. 回合轮询与完成判定

`DshClient::run_prompt_turn` 的流程：

1. 读取发送前的 `state.cursor` 作为 `baseline`。
2. 调用 `session/prompt`。
3. 每隔 `poll_interval_ms`（默认 500ms）读取 `session/state`：
   - `cursor` 变化或 `pendingInput` 变化时拉取 `session/events(maxMessages=32)`，重建消息列表并通过回调上报；
   - 当 `running == false` 且队列为空、`pendingInput` 为空、且 `cursor > baseline` 时再确保拉取一次最新事件并结束；
   - 若提示被接受后持续空闲且 `cursor` 未变化，等待约 8 个轮询周期后结束（兼容服务端不写入新事件的情况）；
   - 超过 `wait_timeout_secs`（默认 900s）返回超时错误；UI 中可按 Esc 取消。
4. 取消时 RMAT 中止本地轮询，调用 `session/cancel`，随后拉取最新 `state` 与 `events` 更新界面。
5. 退出应用时只能在命令行输入 `/quit`：若 DSH 回合正在运行，确认菜单的「停止模型并退出」会调用 `session/cancel` 并最多等待 2 秒，然后退出；「直接退出」不发送取消请求（远端回合可能继续运行）。

RMAT 启动时恢复上次活动 DSH 会话 ID、项目地址与本地缓存消息；重新连接后从远端载入会保留缓存中的本地提交时间/总耗时（不改写计时）。切换项目地址时 RMAT 会保存旧项目缓存并重置活动会话，下一次发送以新项目地址作为 cwd 创建新 DSH 会话；已有远端会话 cwd 不改变。

DSH 需求的总耗时由 RMAT 在本地记录：提交时保存本机提交时间，回合结束/取消/失败时写回用户消息的 total_elapsed_ms（含排队等待）；轮询重建消息时会保留当前活跃需求的提交时间；离线载入的旧会话缺少该字段时按事件时间戳推导。

工具面板的进度为阶段估算：`tool/call` 后等待审批（若命中 RMAT 审批队列）35%、执行中 65%、`tool/result` 后完成/失败 100%，耗时来自事件 `time` 与当前时间；回合结束仍未收到结果的调用显示「未完成」。

**为什么回合更新仍用 HTTP 轮询**：DSH 的令牌级增量流（`session/follow`、`observeEvent` 等）走 `/api/remote.mux` WebSocket 多路复用协议。RMAT 只在审批事件（`$events`）上使用 WebSocket，回合更新仍采用纯 HTTP 轮询，实现更简单、对代理更友好，代价是步骤级更新（每个 `assistant/message` / 工具步骤提交后）而非逐 token 实时显示。回合完成后最终文本与工具调用记录是完整的。

## 7. Token 用量与账号余额

### 7.1 Token 用量

- 单条助手消息：解析 `assistant/message` 的 `data.usage`（见第 5 节）。
- 会话累计：`session/list` → `projections.values.tokenUsage`。F8 面板「当前在线会话」优先展示该值；若远端缓存里没有 tokenUsage，则退回到对已载入消息的 `usage` 求和。
- 远端会话累计：对 `dsh_sessions` 中每个会话的 `tokenUsage.total()` 求和（列表可见的所有会话，包含未打开的历史会话）。
- 本地缓存累计：对本地 `sessions/*.json` 中 `backend == "dsh"` 的消息统计求和。

### 7.2 账号资料与余额

F8 打开（或 DSH 面板按 `U`、DSH 连接后按 `R` 刷新）时，RMAT 依次调用：

1. `account/getState`（`args: {}`）：
   - `status == "signed-out"` → 提示 DSH 未登录 DeepSeek 账号（仅 API key 或本地模型时无法读取账号余额），不继续调用资料/余额接口。
   - `status == "credential-stored"` → 记录 `links.usageUrl` / `links.topUpUrl`，继续。
2. `account/getProfile`（附带 `client` 元数据）：
   - `{status:"ready", value:{name, contact}}` → 展示昵称与平台脱敏联系方式；`name` 可为 `null`（显示「未设置昵称」）。`contact` 形如 `189******58`。
   - `null` → 账号凭据不可用或已过期，停止并给出说明。
   - `{status:"failed"}` 或 RPC 错误 → 记录说明继续尝试余额。
3. `account/getBalance`（同样附带 `client` 元数据）：
   - `{status:"ready", value:[...], bonusWallets:[...]}` → 充值钱包与赠送钱包，按币种逐项展示。
   - `{status:"failed"}` / `null` / RPC 错误（例如当前部署未启用账号包）→ 以非致命说明显示（「当前 DSH 部署未提供余额查询」等）。

注意：余额属于**在线 DSH 主机所登录的 DeepSeek 账号**，不是 RMAT 的 DSH 登录用户名/令牌所对应的余额。若 DSH 只配置了 DeepSeek API key 而没有浏览器账号登录，`getState` 会显示未登录，钱包余额不可读；此时如需在 RMAT 中直接按 API key 查余额，可把该 API key 配置为一个在线模型提供方（DeepSeek 官方地址自动使用 `/user/balance`）。

## 8. 权限预设与审批事件流（`$events`）

### 8.1 权限预设

1. 读取目录：`POST /api/permissionPresets/catalog`，`args: {}` → `options[]`、`defaultOptions[]`、`defaultPreset`。默认部署通常提供 `read-only`、`workspace-write`、`danger-full-access`（可能还注册 `auto`）。RMAT 按已知名称显示中文别名（只读 / 工作区可写 / 完全访问 / 自动审查），其它预设显示原始名称。
2. 切换会话权限：`POST /api/commands/execute`，`args: {"agentId": "<sessionId>", "line": "/permission <preset>", "submittedAttachments": []}`。成功响应形如 `{"commandId":"cmd-…","result":{"kind":"success","text":"preset read-only"}}`；随后 `session/list` 的 `projections.values.permissions.currentValue` 更新为新预设。
3. RMAT 在以下时机应用预设：用户于 F9 切换预设且当前存在 DSH 会话；创建新 DSH 会话后；每次发送 prompt 前若会话当前权限与配置不一致。工作区范围（`[permissions].workspace`）作为 `session/create` 的 `cwd` 传入（留空则不传，使用服务端默认）。预设应用失败会中止本次执行并把 RMAT 队列暂停，避免在错误权限下运行。

### 8.2 `$events` 事件流

DSH 把需要浏览器/客户端回答的 Host waterfall（包括 `approval/request`、`user-questions/request`）通过网关内部 endpoint `$events` 转发给客户端。协议要点：

1. **独立握手**：`GET {base}/connect?token=<API 令牌>&interactions=answer`（禁用自动重定向），保存返回的 Cookie。该 Cookie 对应的 API Peer 必须拥有 `interactions=answer`。RMAT 把事件流与普通 RPC 分成两个 API Peer：普通 RPC 使用主 Cookie，事件流使用独立 `/connect` 握手得到的 Cookie。
2. **WebSocket 连接**：`wss://{host}{prefix}/api/remote.mux`（或 `ws://`），携带事件流 Cookie（反向代理 Basic Auth 时附带 `Authorization: Basic …`）。
3. **打开逻辑流**：发送文本帧：
   ```json
   {"type":"open","streamId":"<uuid>","endpoint":"$events","payload":{"args":{}}}
   ```
4. **服务端 mux 帧**：
   - `{"type":"item","streamId":"<uuid>","value": <item>}`
   - `{"type":"error","streamId":"<uuid>","error":{"message":"…"}}`
   - `{"type":"end","streamId":"<uuid>"}`
   其它 `streamId` 的帧忽略；服务端 Ping 控制帧以 Pong 回应。
5. **`$events` item 类型**：
   - `{"type":"ready","clientId":"<RemoteEventClientId>","host":{"home":"/home/…"}}` — 首个 item，后续回传结果必须携带该 `clientId`；RMAT 同时保留该连接 Cookie 用于回传。
   - `{"type":"waterfall","event":"approval/request","eventId":"<RemoteEventId>","agentId":"<sessionId>","request":{…}}` — 审批请求；`request` 含 `toolName`、可选 `callId`、`reason`、`displayReason`（多语言）等。
   - `{"type":"cancel","eventId":"<RemoteEventId>"}` — Host 取消该待处理请求，RMAT 移除对应弹窗项。
   - `{"type":"emit",…}` — 普通转发事件，RMAT 忽略（可用作其它监听）。
6. 连接断开后 RMAT 清理待确认项并每 3 秒用新的 `/connect` Cookie 重连；收到 `ready` 后恢复审批处理。

### 8.3 回传审批结果

- 通过普通 Connection RPC 调用 `POST /api/$events/result`，`args` 即一个 `RemoteEventResult`：
  ```json
  {
    "clientId": "<ready.clientId>",
    "eventId": "<waterfall.eventId>",
    "outcome": { "kind": "result", "value": "allowed-once" }
  }
  ```
  `outcome.kind` 可为 `result`（`value` 为审批结果）、`next`（委托链上下一个 answerer）、`rejected`（带 `error` 字段，客户端监听器抛错时使用）。
- **同一 Peer 限制**：网关要求 `$events/result` 的 HTTP Peer 与打开 `$events` 的 Peer 完全相同（相同的认证 Cookie / API Peer），否则返回 `gateway/interactions-forbidden`。RMAT 用事件流握手得到的独立 Cookie 发送该 RPC，而不是普通 RPC 的主 Cookie。
- 审批结果值：`allowed-once`（允许本次操作）、`rejected`（拒绝）、`cancelled`、`unavailable`。RMAT 的确认菜单回传 `allowed-once` 或 `rejected`；未知 waterfall（例如 `user-questions/request`）回传 `{"kind":"next"}` 让其它已连接 answerer（DSH Web）处理，避免阻塞主机。
- 待审批期间 `session/state` 的 `pendingInput` 包含 `approval`；即使用户在 DSH Web 或其他客户端先做出了决定，Host 也会通过 `cancel` 帧撤销本客户端待确认项。RMAT 的审批弹窗支持：确认（允许本次）、拒绝、补充要求后重试（拒绝当前操作 + 把「原请求 + 【补充要求】」插入队列最前，当前回合结束后自动重试）。自动批准/自动拒绝策略与工具类别开关由 RMAT 在收到 waterfall 后直接回传对应结果，不弹窗。
- 当前限制：`ask_user_question` 等用户问卷卡片仍由 DSH Web 回答；若反向代理禁用 WebSocket 升级，审批事件无法到达 RMAT，只能在 DSH Web 处理或取消回合。

## 9. 凭据存储

- 登录成功后凭据写入 `$RMAT_CONFIG_DIR/dsh_account.toml`（默认 `~/.config/rmat/dsh_account.toml`），权限 0600，字段：url、username、password、token、saved_at。
- 密码与令牌在界面中以圆点或掩码显示；`Debug` 输出脱敏。
- 退出登录（`/logout` 或 `O`）会删除凭据文件并回到本地 Strata 后端；不会自动创建 DSH 会话。
- 明文 HTTP 远程连接在登录弹层中会显示警告；回环地址（localhost / 127.0.0.1 / ::1）允许 HTTP。

## 10. 手工复验示例

```bash
# 1) 启动本地 DSH Web（会打印带 token 的 URL）
dsh web --no-open --port 39123 > /tmp/dsh.log 2>&1 &
TOKEN=$(grep -oE 'token=[A-Za-z0-9_.~-]+' /tmp/dsh.log | head -1 | cut -d= -f2)

# 2) 握手并保存 Cookie（注意不要加 -L）
curl -i -c /tmp/dsh.cookies "http://127.0.0.1:39123/connect?token=$TOKEN&interactions=answer"

# 3) 读取模型目录（rpcId 必须与响应一致）
curl -s -b /tmp/dsh.cookies -H 'content-type: application/json' \
  -X POST http://127.0.0.1:39123/api/session/modelCatalog \
  --data '{"type":"client-request","rpcId":"demo-1","method":"session/modelCatalog","payload":{"args":{}}}'

# 4) 权限目录与切换预设（示例会话 id 需替换为本机创建的会话）
curl -s -b /tmp/dsh.cookies -H 'content-type: application/json'   -X POST http://127.0.0.1:39123/api/permissionPresets/catalog   --data '{"type":"client-request","rpcId":"perm-1","method":"permissionPresets/catalog","payload":{"args":{}}}'
curl -s -b /tmp/dsh.cookies -H 'content-type: application/json'   -X POST http://127.0.0.1:39123/api/commands/execute   --data '{"type":"client-request","rpcId":"perm-2","method":"commands/execute","payload":{"args":{"agentId":"<sessionId>","line":"/permission read-only","submittedAttachments":[]}}}'

# 5) 读取账号状态与余额（需 DSH 主机已登录 DeepSeek 账号；client 元数据必填）
curl -s -b /tmp/dsh.cookies -H 'content-type: application/json' \
  -X POST http://127.0.0.1:39123/api/account/getState \
  --data '{"type":"client-request","rpcId":"acc-1","method":"account/getState","payload":{"args":{}}}'
curl -s -b /tmp/dsh.cookies -H 'content-type: application/json' \
  -X POST http://127.0.0.1:39123/api/account/getBalance \
  --data '{"type":"client-request","rpcId":"acc-2","method":"account/getBalance","payload":{"args":{"client":{"version":"0.2.0","locale":"zh-CN","timezoneOffsetSeconds":28800}}}}'

# 6) 由 RMAT 完成同样的握手并验证
rmat login --url http://127.0.0.1:39123 --token "$TOKEN"
rmat ask --backend dsh "你好"
```

审批事件流可用任意 WebSocket 客户端（例如 DSH 自带依赖里的 `ws` 或 `wscat`）复验：用一次独立的 `/connect?token=…&interactions=answer` 获取事件 Cookie，连接 `ws://127.0.0.1:39123/api/remote.mux` 并发送 `open`（endpoint=`$events`），应收到带 `clientId` 的 `ready` item；触发工具审批时收到 `waterfall` item。回传结果时必须使用同一事件 Cookie 调用 `/api/$events/result`。
