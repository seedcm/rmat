# 在线 DSH 接入协议与实现说明

本文记录 MT 连接“在线 DSH”（DeepSeek Harness Web）所用的协议与边界。内容是针对开发环境中 DSH `0.2.2-rc.5` 实测所得，不是 DSH 官方稳定性承诺；DSH 升级后请以实际服务端为准重新验证。

## 1. 在线部署形态

DSH Web 可由 `dsh web` 启动，常见在线部署方式是在前面加一层反向代理（Nginx / Caddy）并启用 HTTP Basic Auth：

```
MT ──HTTPS/HTTP──► 反向代理（可选 Basic Auth）──► dsh web（127.0.0.1:PORT）
```

- DSH 自己使用 **启动令牌（API 令牌 / Web Token）**：`dsh web` 启动日志打印：

  ```
  dsh web: http://127.0.0.1:39123/?token=<API 令牌>
  ```

  部署时通常通过环境变量 `DSH_WEB_TOKEN` 固定该令牌，或由入口页面重定向到当前进程的令牌。
- 反向代理的用户名/密码属于 **HTTP Basic Auth**，不是 DSH 原生账号系统。MT 把用户名/密码与 API 令牌一起放在登录弹层中，正是为了同时覆盖这两层。
- 若通过 SSH 端口转发或反向代理访问，请保证地址中的路径前缀与代理配置一致（MT 在基础地址后拼接 `/connect` 与 `/api/...`）。

## 2. 认证与 Cookie 握手

1. MT 发送：

   ```http
   GET {base}/connect?token=<API 令牌>&interactions=answer HTTP/1.1
   ```

   如填写了用户名/密码，同时携带 `Authorization: Basic ...`。

2. 成功时 DSH 返回 `302 Found`：

   - `Location: ./api/remote.mux`
   - `Set-Cookie: dsh-auth-<authority-hash>=v2.<payload>.<sig>; Max-Age=2592000; Path=/; HttpOnly; SameSite=Strict`

   Cookie 绑定 authority（主机 + 端口）并带有默认 30 天有效期。

3. **关键实现细节**：HTTP 客户端必须禁用自动重定向。MT 的实现（`src/dsh.rs`）只读取 302 响应头与 `Set-Cookie`，然后带着该 Cookie 调用 RPC。若自动跟随到 `/api/remote.mux`，请求尚未携带 Cookie，会得到 401。

4. 后续每个 RPC 请求都携带：

   - `Content-Type: application/json`
   - `Cookie: <name>=<value>`
   - 可选 `Authorization: Basic ...`
   - `Accept: application/json`

5. 若 RPC 返回 401/403，MT 清空内存中的 Cookie 并重新握手一次；仍失败则报告认证错误。

错误映射：

| 情况 | 用户看到的提示 |
| --- | --- |
| `/connect` 返回 401 | 用户名/密码错误，或 API 令牌无效（/connect 返回 401） |
| `/connect` 返回 403 | 服务器拒绝连接：检查用户名/密码与 DSH 的 Host/可信代理设置 |
| `/connect` 返回 404 | 地址不含 DSH `/connect`：检查地址或反向代理路径前缀 |
| RPC 返回 403（重试后） | DSH 拒绝该 Remote：检查 HTTP Basic Auth 与服务器信任配置 |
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

MT 校验 `type`、`rpcId` 与 `result.ok`，并将 `error.code/message` 包装为 `DshError::Rpc`。带二进制附件（`multipart/form-data`）的 RPC 响应目前不在支持范围内。

## 4. 使用的 Remote 方法

| 方法 | args 形状 | 返回 value（MT 用到的字段） |
| --- | --- | --- |
| `session/list` | `{ "_request": {} }` | `items[]`：sessionId、updatedAt、cwd、running、blank、projections.values.title、projections.values.modelSelection.next |
| `session/modelCatalog` | `{}` | default、routableProviders[]、groups[].models[]（含 reasoning.efforts 与 defaultEffort）、failures[] |
| `session/create` | `{ "request": { "cwd"?: "<远端目录>" } }` | sessionId、agentPreset |
| `session/selectModel` | `{ "request": { "sessionId", "provider", "model", "reasoningEffort"? } }` | selected |
| `session/prompt` | `{ "request": { "requestId": "<uuid>", "sessionId", "mode": "queue", "content": [{ "type": "text", "text": "..." }] } }` | accepted: true |
| `session/state` | `{ "request": { "sessionId" } }` | cursor、active、running、queue[]、pendingInput[] |
| `session/events` | `{ "request": { "address": { "kind": "session", "sessionId" }, "maxMessages": N } }` | cursor、records[]（每项形如 {"type":"event","event":{...}}） |
| `session/cancel` | `{ "request": { "sessionId" } }` | accepted: true |
| `session/rename` | `{ "request": { "sessionId", "title" } }` | title、seq（客户端 API 已实现，TUI 暂未使用） |
| `account/getState` | `{}` | status（`credential-stored` / `signed-out`）、links.usageUrl、links.topUpUrl |
| `account/getProfile` | `{ "client": AccountClientMetadata }` | null，或 `{status:"ready", value:{id, name, contact, avatarUrl}}` / `{status:"failed"}` |
| `account/getBalance` | `{ "client": AccountClientMetadata }` | null，或 `{status:"ready", value:[钱包], bonusWallets:[钱包]}` / `{status:"failed"}`；钱包为 `{currency, balance}` |

`session/list` 中 `origin == "subagent"` 或带 `parentSessionId` 的子代理会话会被过滤掉。

`session/list` 的 `projections.values.tokenUsage` 给出会话累计用量（`uncachedInputTokens`、`outputTokens`、`cacheReadTokens`、`cacheWriteTokens`），MT 将其解析到 `DshSessionSummary.token_usage`，用于头部 Σ token、F3 历史详情与 F8 用量面板。

`AccountClientMetadata` 形如：

```json
{ "version": "0.2.0", "locale": "zh-CN", "timezoneOffsetSeconds": 28800 }
```

`version` 为 MT 版本，`locale` 固定 `zh-CN`，`timezoneOffsetSeconds` 取本机时区偏移。`getBalance` 返回的余额是十进制字符串（可能带很多位小数），MT 展示时最多保留 4 位并去掉末尾 0。

## 5. 事件解析

MT 只读取以下事件类型，其余（system/message、system-reminder、tool/result、tool/ptc-dispatch 等）被忽略：

- `user/message`：仅当 `data.source.kind == "user"` 时进入对话；文本从 `data.content` 的 text 部分拼接。系统注入的 reminder 不会显示。
- `assistant/message`：读取 `data.message.content[]`：
  - `reasoning` → 思考过程
  - `text` → 正文
  - `tool-call` → 工具名称 + 参数摘要（优先 description、command、file_path、path、query 等字段）
  - 模型名取自 `data.message.source.model`
- `assistant/message` 的 `data.usage`：`inputTokens`（未缓存输入）、`outputTokens`、`cacheReadTokens`、`cacheWriteTokens`、`totalTokens`。DSH 的计数互斥；MT 将其映射为 MessageStats：`prompt_tokens = input + cacheRead + cacheWrite`、`completion_tokens = output`、`total_tokens = totalTokens`（缺省为二者之和），并保留 cache 字段用于缓存命中率。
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
4. 取消时 MT 中止本地轮询，调用 `session/cancel`，随后拉取最新 `state` 与 `events` 更新界面。

**为什么不用 WebSocket**：DSH 的令牌级增量流（`session/follow`、`observeEvent` 等）走 `/api/remote.mux` WebSocket 多路复用协议。MT 采用纯 HTTP 轮询，实现更简单、对代理更友好，代价是回合中的步骤级更新（每个 `assistant/message` / 工具步骤提交后）而非逐 token 实时显示。回合完成后最终文本与工具调用记录是完整的。

## 7. Token 用量与账号余额

### 7.1 Token 用量

- 单条助手消息：解析 `assistant/message` 的 `data.usage`（见第 5 节）。
- 会话累计：`session/list` → `projections.values.tokenUsage`。F8 面板「当前在线会话」优先展示该值；若远端缓存里没有 tokenUsage，则退回到对已载入消息的 `usage` 求和。
- 远端会话累计：对 `dsh_sessions` 中每个会话的 `tokenUsage.total()` 求和（列表可见的所有会话，包含未打开的历史会话）。
- 本地缓存累计：对本地 `sessions/*.json` 中 `backend == "dsh"` 的消息统计求和。

### 7.2 账号资料与余额

F8 打开（或 DSH 面板按 `U`、DSH 连接后按 `R` 刷新）时，MT 依次调用：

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

注意：余额属于**在线 DSH 主机所登录的 DeepSeek 账号**，不是 MT 的 DSH 登录用户名/令牌所对应的余额。若 DSH 只配置了 DeepSeek API key 而没有浏览器账号登录，`getState` 会显示未登录，钱包余额不可读；此时如需在 MT 中直接按 API key 查余额，可把该 API key 配置为一个在线模型提供方（DeepSeek 官方地址自动使用 `/user/balance`）。

## 8. 交互式卡片（当前限制）

当 DSH 需要工具审批、问卷或其他交互式输入时，`state.pendingInput` 会出现非空值（如 `approval`、`question`）。MT 会：

- 在状态栏与对话中以警告提示“请在 DSH Web 中处理，或按 Esc 取消本次回合”；
- 继续轮询等待外部处理；
- 允许 Esc 调用 `session/cancel`。

MT 目前不直接回答审批/问卷卡片，因为这些交互通过另外的 Remote 事件通道与 Web UI 完成。

## 9. 凭据存储

- 登录成功后凭据写入 `$MT_CONFIG_DIR/dsh_account.toml`（默认 `~/.config/mt/dsh_account.toml`），权限 0600，字段：url、username、password、token、saved_at。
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

# 4) 读取账号状态与余额（需 DSH 主机已登录 DeepSeek 账号；client 元数据必填）
curl -s -b /tmp/dsh.cookies -H 'content-type: application/json' \
  -X POST http://127.0.0.1:39123/api/account/getState \
  --data '{"type":"client-request","rpcId":"acc-1","method":"account/getState","payload":{"args":{}}}'
curl -s -b /tmp/dsh.cookies -H 'content-type: application/json' \
  -X POST http://127.0.0.1:39123/api/account/getBalance \
  --data '{"type":"client-request","rpcId":"acc-2","method":"account/getBalance","payload":{"args":{"client":{"version":"0.2.0","locale":"zh-CN","timezoneOffsetSeconds":28800}}}}'

# 5) 由 MT 完成同样的握手并验证
mt login --url http://127.0.0.1:39123 --token "$TOKEN"
mt ask --backend dsh "你好"
```
