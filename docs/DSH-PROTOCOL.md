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

`session/list` 中 `origin == "subagent"` 或带 `parentSessionId` 的子代理会话会被过滤掉。

## 5. 事件解析

MT 只读取以下事件类型，其余（system/message、system-reminder、tool/result、tool/ptc-dispatch 等）被忽略：

- `user/message`：仅当 `data.source.kind == "user"` 时进入对话；文本从 `data.content` 的 text 部分拼接。系统注入的 reminder 不会显示。
- `assistant/message`：读取 `data.message.content[]`：
  - `reasoning` → 思考过程
  - `text` → 正文
  - `tool-call` → 工具名称 + 参数摘要（优先 description、command、file_path、path、query 等字段）
  - 模型名取自 `data.message.source.model`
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

## 7. 交互式卡片（当前限制）

当 DSH 需要工具审批、问卷或其他交互式输入时，`state.pendingInput` 会出现非空值（如 `approval`、`question`）。MT 会：

- 在状态栏与对话中以警告提示“请在 DSH Web 中处理，或按 Esc 取消本次回合”；
- 继续轮询等待外部处理；
- 允许 Esc 调用 `session/cancel`。

MT 目前不直接回答审批/问卷卡片，因为这些交互通过另外的 Remote 事件通道与 Web UI 完成。

## 8. 凭据存储

- 登录成功后凭据写入 `$MT_CONFIG_DIR/dsh_account.toml`（默认 `~/.config/mt/dsh_account.toml`），权限 0600，字段：url、username、password、token、saved_at。
- 密码与令牌在界面中以圆点或掩码显示；`Debug` 输出脱敏。
- 退出登录（`/logout` 或 `O`）会删除凭据文件并回到本地 Strata 后端；不会自动创建 DSH 会话。
- 明文 HTTP 远程连接在登录弹层中会显示警告；回环地址（localhost / 127.0.0.1 / ::1）允许 HTTP。

## 9. 手工复验示例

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

# 4) 由 MT 完成同样的握手并验证
mt login --url http://127.0.0.1:39123 --token "$TOKEN"
mt ask --backend dsh "你好"
```
