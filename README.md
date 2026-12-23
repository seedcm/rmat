# MT (AI-TUI)

**本地优先的终端 AI 工作台**：用 Rust 编写的全屏 TUI，内置 **Strata** 本地推理控制面，并可连接 **在线 DSH（DeepSeek Harness）**。

`mt` 一个命令进入终端界面：本地对话走本机 Strata 的 OpenAI 兼容接口（流式 SSE、思考过程、本地模型），在线对话走 DSH Web 的 `/connect` + `/api/session/*` Remote 协议，支持 **用户名/密码（HTTP Basic Auth）** 与 **API 令牌** 登录。

```text
 ███╗   ███╗ ████████╗     │╭──────────────────────────────────────────────────────────────────────────────────────────────────────────╮
 ████╗ ████║ ╚══██╔══╝     ││  ◆ 本地 Strata  demo-strata-model  ·  用三点介绍 MT 的能力，并给…        ● 已连接  ctx 32.8k  87.2 tok/s │
 ██╔████╔██║    ██║        │╰──────────────────────────────────────────────────────────────────────────────────────────────────────────╯
 ██║╚██╔╝██║    ██║        │  你   21:25
 ╚═╝ ╚═╝ ╚═╝    ╚═╝        │ ▌ 用三点介绍 MT 的能力，并给一个启动 Strata 的代码示例
   A I · T U I   v0.1.0    │
                           │  ✦ MT   demo-strata-model  160 tok · 87.2 tok/s · 1.8s
 后端 · F2 切换            │   ⋯ 思考过程
 ╭─ 本地 Strata ────────── │ │ 用户想要一个简短介绍和启动示例。先给出三点能力，再附上一段可执行的命令。
 │ ● 运行中  当前         ││   本地优先的 AI 工作台
 │ demo-strata-model      ││
 ╰────────────────────────╯│   MT 把两种后端放进同一个终端界面：
                           │
 ╭─ 在线 DSH ────────────  │   • 本地 Strata：驱动本机已安装的 Strata 运行时，模型与推理都在本机完成。
 │ ○ 未登录               ││   • 在线 DSH：通过用户名/密码（HTTP Basic Auth）与 API 令牌连接 DSH Web。
 │ 未登录 · F6 登录       ││   • 会话、模型选择、思考过程与工具调用都在同一个界面里呈现。
 ╰────────────────────────╯│
                           │   启动本地 Strata 的示例命令：
 会话 · F3 全部（1）       │
 ▸ 用三点介绍 MT 的能力，… │   │ strata runtime start --profile launch-compact-128k --wait 90
                           │
                           │   在 MT 中也可以按 F4 打开控制台，再按 S 启动；需要停止时按 X。
                           │
  …（中间空行省略）…
 ──────────────────────────│╭ 输入 ────────────────────────────────────────────────────────────────────────────────────────────────────╮
  F1  帮助   F4  Strata    ││ 给 MT 发消息… 输入 / 打开命令 · ? 查看帮助                                                               │
  F6  DSH   F5  模型       │╰──────────────────────────────────────────────────────────────────────────────────────────────────────────╯
  /  命令   ?  帮助        │  MT  Enter 发送 · Shift+Enter 换行 · Esc 清空/取消 · / 命令 · ? 帮助         ● Strata · demo-strata-model
```

> 截图来自 `scripts/demo-mock.py` 离线 Mock 的实际 tmux 抓屏。界面语言为中文，三套主题：极光（默认）、余烬、单色。

---

## 目录

- [功能特性](#功能特性)
- [环境要求](#环境要求)
- [安装与构建](#安装与构建)
- [快速开始](#快速开始)
- [界面与交互](#界面与交互)
- [内置 Strata](#内置-strata)
- [连接在线 DSH](#连接在线-dsh)
- [配置参考](#配置参考)
- [命令行模式](#命令行模式)
- [项目架构](#项目架构)
- [测试与验证](#测试与验证)
- [隐私与安全](#隐私与安全)
- [已知限制与后续计划](#已知限制与后续计划)
- [开发](#开发)
- [许可](#许可)

---

## 功能特性

- **类 dsh-tui 的 TUI 体验**：全屏圆角界面、像素风格 MT Logo、对话流水、思考过程折叠、工具调用摘要、流式统计（token / tok/s / 耗时）、底部状态栏与命令菜单。
- **内置 Strata（本地运行）**
  - 自动发现本机 `strata` CLI、已保存 profile 及其 host/port/model 启动规划。
  - 实时探测 `/v1/models` 与 `/v1/status`：模型、上下文长度、引擎版本、GPU/显存、内存、运行时长、请求数。
  - 在 TUI 控制台（`F4`）中一键 **启动 / 停止 / 重启 / 校验 / 刷新**，直接驱动 `strata runtime` 子命令。
  - 对话经本机 `/v1/chat/completions` 流式完成，支持 `reasoning_content` 思考增量；**不发送任何云端请求**。
- **连接在线 DSH**
  - 登录弹层（`/login` 或 `F6`）：服务器地址 + 用户名/密码（可选，HTTP Basic Auth）+ API 令牌（DSH Web Token）。
  - 忠实实现 DSH Web 握手：`GET /connect?token=…&interactions=answer` 换取签名 Cookie，再调用 `/api/session/*` Connection RPC（`list / modelCatalog / create / selectModel / prompt / state / events / cancel / rename`）。
  - 远端会话列表、恢复历史、模型目录选择、新建会话、取消回合、连接面板与退出登录。
  - 登录凭据保存在本机 0600 文件，界面与日志不显示明文。
- **会话与输入**
  - 本地会话自动保存（JSON），标题自动生成，侧栏与 `F3` 会话列表可恢复历史；DSH 远端会话可列出并载入。
  - 多行输入框（1–6 行自适应高度）、Unicode 安全光标与编辑、粘贴规整、200 条输入历史、`/` 命令菜单（`Tab` 补全、`↑↓` 选择）。
- **键盘驱动与脚本化**
  - `F1–F6` 功能键覆盖帮助、后端切换、会话、Strata、模型、DSH；`PgUp/PgDn` 滚动对话。
  - 额外提供 `mt doctor`、`mt login`、`mt ask` 三个非交互式子命令。
- **单二进制**：Rust 2024 + `ratatui 0.30` + `tokio` + `reqwest (rustls)`；不依赖 Node 运行时。

## 环境要求

- Linux 或 macOS 终端（支持 256 色 / TrueColor 效果最佳；tmux 可用）。
- Rust `1.88+`（edition 2024；本项目在 Rust 1.100.1 上开发与测试）。
- **本地推理**：已安装 Strata（Terminal 或 Desktop）并至少保存过一个 profile、下载好模型。MT 不捆绑 Strata 引擎或模型权重。
- **在线 DSH（可选）**：可访问的 DSH Web 地址与 API 令牌；如果部署在反向代理 Basic Auth 之后，还需要用户名/密码。
- 没有 GPU / 未安装 Strata 时，可以用仓库自带的 `scripts/demo-mock.py` 预览界面与流式效果。

## 安装与构建

```bash
git clone <your-repo-url> mt-ai-tui   # 或进入本仓库目录
cd mt-ai-tui

# 开发构建 + 测试
cargo test
cargo build --release

# 安装到 ~/.local/bin/mt（确保 ~/.local/bin 在 PATH 中）
make install
# 等价于：install -Dm755 target/release/mt ~/.local/bin/mt

mt --version
```

也可以手动复制：

```bash
install -Dm755 target/release/mt "$HOME/.local/bin/mt"
```

## 快速开始

### 1）本地 Strata 对话（默认，完全本地）

```bash
mt
```

- 首次启动会显示欢迎页与侧栏。若本机 Strata 未运行：
  1. 按 `F4` 打开 **Strata 本地控制台**；
  2. 按 `S` 启动（等价于 `strata runtime start --profile <name> --wait 90`），首次加载模型可能需要 1–2 分钟；
  3. 关闭面板，直接在输入框输入消息并回车。
- 也可以先在终端运行 `strata launch` 完成引导并保存 profile，或直接用旧方式启动 Strata 服务，再打开 MT。
- 默认自动选择名称以 `launch-` 开头的 profile，并按其启动规划（host/port/model）探测本地服务；探测失败时会尝试默认地址 `http://127.0.0.1:8080/v1`。可用 `[strata].base_url` 显式指定。
- 如果 Strata 服务设置了 API key，在 `[strata].api_key` 或环境变量 `STRATA_API_KEY` 中填写。

### 2）无 GPU 预览（离线 Mock）

```bash
# 终端 A：启动演示用 Strata 兼容 Mock
python3 scripts/demo-mock.py --port 18082

# 终端 B：让 MT 指向这个 Mock
mkdir -p ~/.config/mt
cat > ~/.config/mt/config.toml <<'EOF'
[general]
default_backend = "strata"
[strata]
base_url = "http://127.0.0.1:18082/v1"
EOF
mt
```

Mock 支持流式 SSE、`reasoning_content`、Markdown 回复与 `/v1/status`，仅用于界面预览与开发。

### 3）连接在线 DSH

在 MT 中按 `F6` 或输入 `/login` 打开登录弹层：

1. **服务器地址**：例如 `https://dsh.example.com`、`http://127.0.0.1:39123`；也可以直接粘贴带 `?token=…` 的 DSH 启动地址，MT 会自动提取令牌。
2. **用户名 / 密码**（可选）：仅当在线部署在 Nginx/Caddy 后启用了 HTTP Basic Auth 时填写；它们会随每个请求作为 `Authorization: Basic …` 发送。
3. **API 令牌**（必填）：`dsh web` 启动日志中 `?token=` 后面的值，或部署环境变量 `DSH_WEB_TOKEN`。
4. 按 `Enter` 登录并验证。成功后 MT 会保存凭据（0600）、切换到在线 DSH 后端，并读取远端会话列表与模型目录。

之后输入消息即可创建 / 继续 DSH 会话；按 `F3` 选择远端会话，按 `F5` 选择模型，按 `F6` 查看连接面板（`R` 重连、`L` 切换账号、`O` 退出登录、`S` 刷新会话、`N` 新建会话）。

也可以非交互式登录：

```bash
# 从本机 dsh web 启动日志取令牌
TOKEN=$(grep -oE 'token=[A-Za-z0-9_.~-]+' /tmp/dsh.log | head -1 | cut -d= -f2)
mt login --url http://127.0.0.1:39123 --token "$TOKEN"
# 带反向代理 Basic Auth 时：
# mt login --url https://dsh.example.com --username alice --password '***' --token "$TOKEN"
```

### 4）切换后端与模型

- `F2` 或 `/mode`：在 **本地 Strata** 与 **在线 DSH** 之间切换；`/mode dsh`、`/mode strata` 可显式指定。
- `F5` 或 `/model`：打开模型选择器；本地列出服务端模型 / 配置 / profile 模型，在线列出 DSH 模型目录（按提供方分组并显示当前模型）。
- `/new`：新建当前后端的会话；`/clear`：清空本地会话或开始新的 DSH 会话（不删除远端历史）。

## 界面与交互

- **侧栏**（宽度 ≥108 且高度 ≥24 时显示，可 `Ctrl+B` 或 `/sidebar` 开关）：MT Logo、本地 Strata / 在线 DSH 两张状态卡片、会话列表、快捷键提示。
- **头部**：当前后端徽标、模型、会话标题；右侧显示连接状态、生成中动画、上下文长度（本地）、上滚提示。
- **对话区**：用户消息左侧强调条；助手消息显示模型、思考过程（`Ctrl+O` 折叠/显示）、工具调用摘要、统计信息；系统提示以 ⓘ 开头；内容按终端宽度折行并支持轻量 Markdown（标题、列表、引用、代码块、行内加粗与代码）。
- **输入框**：随内容增长（最多 6 行后内部滚动），聚焦时高亮边框，显示字数；占位提示与光标位置准确。
- **状态栏**：普通时显示按键提示与当前后端 / 模型；toast 提示（成功、警告、错误）会临时取代左侧提示；生成中提示可按 Esc 取消。
- **命令菜单**：输入以 `/` 开头时在输入框上方弹出，随输入过滤；`Tab` 补全，`↑↓` 选择，`Enter` 执行，`Esc` 关闭。未知的 `/xxx` 会作为普通消息发送。

### 快捷键

| 按键 | 功能 |
| --- | --- |
| `Enter` | 发送消息；命令菜单打开时执行选中命令 |
| `Shift+Enter` / `Ctrl+J` / `Alt+Enter` | 插入换行（多行输入） |
| `Tab` | 补全选中的斜杠命令为 `/name ` |
| `↑ / ↓` | 命令菜单打开时选择命令；否则浏览输入历史（多行编辑时不触发历史） |
| `Esc` | 取消当前生成 → 关闭弹层 → 清空输入（按当前状态） |
| `Ctrl+C` | 生成中=取消；有输入=清空；空闲空输入连按两次=退出 |
| `Ctrl+Q` | 立即退出 MT |
| `Ctrl+D` | 空闲且输入为空时退出；否则删除光标处字符 |
| `Ctrl+U / Ctrl+K / Ctrl+W` | 删除到行首 / 删除到行尾 / 删除前一个词 |
| `Ctrl+A / Ctrl+E`、`Home / End` | 逻辑行首 / 行尾 |
| `Ctrl+← / Ctrl+→` | 按词移动光标 |
| `Ctrl+P` | 打开命令菜单（等价于输入 `/`） |
| `Ctrl+B` | 显示/隐藏侧栏 |
| `Ctrl+O` | 显示/隐藏思考过程 |
| `Ctrl+L` | 清屏并强制重绘 |
| `PgUp / PgDn` | 上滚 / 下滚对话区（每步 10 行） |
| `Ctrl+Home / Ctrl+End` | 跳到对话顶部 / 回到底部（自动跟随） |
| `F1` 或空输入下的 `?` | 打开帮助弹层 |
| `F2` | 切换后端（本地 Strata ⇄ 在线 DSH） |
| `F3` | 会话列表弹层 |
| `F4` | Strata 本地控制台 |
| `F5` | 模型选择器 |
| `F6` | 在线 DSH 连接面板（未登录时直接打开登录弹层） |

**弹层内按键**

| 弹层 | 按键 |
| --- | --- |
| 帮助 | `↑↓ / j k`、`PgUp / PgDn` 滚动；`Esc` / `F1` / `?` 关闭 |
| 登录 | `Tab` / `Shift+Tab` 或 `↑↓` 切换字段；`←→ / Home / End / Backspace / Delete` 编辑；`Ctrl+U` 清空当前字段；`Enter` 提交；`Esc` 取消（提交中禁止关闭） |
| Strata 控制台 | `S` 启动、`X` 停止、`R` 重启、`V` 校验、`P` 刷新探测、`Esc` 关闭（关闭不中止后台操作） |
| 会话 | `↑↓ / j k`、`PgUp / PgDn` 选择；`Enter` 打开/新建；`N` 新建；`R` 刷新 DSH 会话（或重读本地会话）；`Esc` 关闭 |
| 模型 | `↑↓ / j k`、`PgUp / PgDn` 选择；`Enter` 确认；`Esc` 取消 |
| DSH 面板 | `R` 重新连接、`L` 登录/切换账号、`O` 退出登录、`S` 刷新会话、`N` 新建会话、`Esc` 关闭 |

### 斜杠命令

| 命令 | 说明 |
| --- | --- |
| `/help` | 快捷键与命令帮助 |
| `/login` | 登录在线 DSH（用户名/密码 + API 令牌） |
| `/logout` | 退出在线 DSH 并清除本机保存的凭据 |
| `/dsh` | 在线 DSH 连接面板 |
| `/strata` | 打开本地 Strata 控制台 |
| `/start` / `/stop` / `/restart` / `/verify` | 启动 / 停止 / 重启 / 校验本地 Strata 运行时（并打开控制台） |
| `/status` | 把当前后端、Strata、DSH 与会话状态写入当前对话 |
| `/mode [strata\|dsh]` | 切换或指定后端 |
| `/model` | 选择当前后端的模型 |
| `/new` | 新建会话 |
| `/sessions` | 打开会话列表 |
| `/clear` | 清空当前本地会话内容；DSH 下开始新会话 |
| `/reasoning` | 显示/隐藏思考过程（写入配置） |
| `/sidebar` | 显示/隐藏侧栏（写入配置） |
| `/theme` | 循环切换主题：极光 → 余烬 → 单色（写入配置） |
| `/quit` | 退出 MT |

## 内置 Strata

MT 把 Strata 当作本机推理后端与控制面，而不是重新实现推理引擎：

| 能力 | 实现 |
| --- | --- |
| 发现 | `strata --version`；`strata profile list --json`（失败时扫描 `~/.config/strata/profiles/*.json`）；`strata runtime start --profile <p> --plan --json` 只读规划出 host/port/model |
| 探测 | `GET {base}/models` + `GET {root}/v1/status`（1.8s / 1.4s 超时），周期性每 4 秒刷新 |
| 启动 | `strata runtime start --profile <p> --wait <start_timeout_secs> --json` |
| 停止 | `strata runtime stop --profile <p> --wait 30 --json` |
| 重启 | `strata runtime restart --profile <p> --wait 30 --startup-wait <start_timeout_secs> --json` |
| 校验 | `strata runtime verify --profile <p> --wait 30 --load --json` |
| 对话 | `POST {base}/chat/completions`，`stream=true`，`stream_options.include_usage=true`；解析 `delta.content`、`delta.reasoning_content` 与 `usage` |
| 模型 | 选择优先级：`--model`（CLI）/ 会话中选定 / `[strata].model` / 服务端当前加载模型；`F5` 可随时切换 |

说明：

- 有效服务地址优先级：`[strata].base_url` > profile 规划地址 > `http://127.0.0.1:8080/v1`。配置了 `base_url` 时只探测该地址。
- 启动的运行时由 Strata 作为后台服务托管，**MT 退出后继续运行**；需要停止时在控制台按 `X` 或运行 `strata runtime stop --profile <p>`。
- `[strata].auto_start = true` 时，若首次探测不可达且存在可用的 profile 与 CLI，MT 会自动发起一次启动。
- 本地模型返回思考内容时（`reasoning_content`），可以在对话中查看并 `Ctrl+O` 折叠；统计行显示 completion tokens、tok/s 与耗时。
- 本地会话保存在 `~/.local/share/mt/sessions/<uuid>.json`，侧栏显示已保存会话，`F3` 可新建或恢复。

## 连接在线 DSH

在线 DSH 的协议细节与复验命令见 [docs/DSH-PROTOCOL.md](docs/DSH-PROTOCOL.md)。核心要点：

- **两层认证**：反向代理的 HTTP Basic Auth（用户名/密码，可选）+ DSH Web 启动令牌（API 令牌，必填）。
- **握手**：MT 请求 `GET {base}/connect?token=<API 令牌>&interactions=answer`（附带 Basic Auth），读取 302 与 `Set-Cookie` 并在内存中缓存 Cookie（不自动跟随重定向）；Cookie 失效时自动重新握手一次。
- **RPC**：向 `POST {base}/api/<namespace>/<method>` 发送 Connection 信封；MT 使用 `session/list`、`session/modelCatalog`、`session/create`、`session/selectModel`、`session/prompt`、`session/state`、`session/events`、`session/cancel`、`session/rename`。
- **回合更新**：MT 每 500ms 轮询 `session/state`，在 `cursor` 变化时拉取 `session/events` 重建消息（步骤级更新，非逐 token）；完成条件为 `cursor` 前进且空闲。
- **会话与模型**：新会话在发送第一条消息时创建；如果选中的模型不是服务端默认模型，先调用 `session/selectModel`；远端会话可通过 `F3` 载入。
- **测试版本**：DSH `0.2.2-rc.5`（Typert API Gateway HTTP 接入方式）。不同 DSH 版本的方法签名可能变化，升级后请以本文档中的 curl 步骤或 `mt doctor` 复验。

> 如果在线部署前面有 Nginx/Caddy 的 Basic Auth，请确认代理会把 `/connect`、`/api/*` 的 Cookie 与 Authorization 头原样转发给 DSH，并正确设置 Host / 可信代理配置。

## 配置参考

默认配置路径：`~/.config/mt/config.toml`。所有字段都有默认值，可只写需要覆盖的部分：

```toml
[general]
default_backend = "strata"        # "strata"（本地，默认）或 "dsh"（在线）

[strata]
command = "strata"                # Strata CLI 可执行文件
base_url = ""                     # 留空自动探测；例如 "http://127.0.0.1:18080/v1"
profile = ""                      # 留空自动选择 launch-* profile
api_key = ""                      # 或环境变量 STRATA_API_KEY
auto_start = false                # 启动 MT 时若服务不可达是否自动启动一次
start_timeout_secs = 90           # runtime start/restart 的就绪等待
request_timeout_secs = 600        # 单次本地推理请求超时
model = ""                        # 留空跟随服务端；设置后作为默认选择

[dsh]
url = ""                          # 登录弹层预填地址
default_cwd = ""                  # 新会话的远端工作目录；留空用 DSH 服务端默认
model = ""                        # 偏好模型 "provider/model[@effort]"；TUI 选模型后会写回
request_timeout_secs = 30         # 单次 DSH RPC 超时
poll_interval_ms = 500            # 回合轮询间隔（100–5000）
wait_timeout_secs = 900           # 等待回合完成的最长秒数

[ui]
theme = "aurora"                  # aurora / ember / mono
show_reasoning = true             # 是否显示思考过程
show_sidebar = true               # 宽终端是否显示侧栏
```

环境变量：

| 变量 | 作用 |
| --- | --- |
| `MT_CONFIG_DIR` | 覆盖配置目录（默认 `~/.config/mt`），凭据文件也在这里 |
| `MT_DATA_DIR` | 覆盖数据目录（默认 `~/.local/share/mt`），会话与输入历史在这里 |
| `STRATA_API_KEY` | 未配置 `[strata].api_key` 时使用 |
| `DSH_API_TOKEN` / `DSH_WEB_TOKEN` | `mt login` 未提供 `--token` 时的回退令牌来源 |
| `HOME` | 决定默认的 `~/.config/mt` 与 `~/.local/share/mt` |

文件与权限：

| 路径 | 内容 | 权限 |
| --- | --- | --- |
| `~/.config/mt/config.toml` | 配置 | 0600（原子写入） |
| `~/.config/mt/dsh_account.toml` | DSH 地址、用户名、密码、API 令牌 | 0600（原子写入） |
| `~/.local/share/mt/sessions/*.json` | 本地会话 | 0600 |
| `~/.local/share/mt/input_history.json` | 输入历史（最多 200 条） | 0600 |

## 命令行模式

```text
mt                       启动 TUI
mt doctor                显示环境、Strata 与在线 DSH 的诊断信息
mt login --url URL [--username U] [--password P] [--token T]
                         非交互式登录在线 DSH；验证成功后保存凭据（0600）
mt ask [--backend strata|dsh] [--model M] [--session SID] "问题..."
                         单次提问并打印回复
```

- `mt ask`（本地）：解析 Strata 地址与当前模型，流式打印助手正文；思考内容不混入 stdout，便于管道与脚本使用。
- `mt ask --backend dsh`：按配置或 `--model provider/model[@effort]` 选择模型；`--session SID` 继续已有会话，否则创建新会话；等待回合并打印本轮最后一条用户消息之后的助手文本，最后输出 `DSH 会话：<id>`。
- `mt login` 的密码参数会进入 shell 历史，生产环境建议用 TUI 登录弹层或交互式输入；`--token` 可省略并从环境变量读取，避免出现在命令行中。

## 项目架构

```text
.
├── Cargo.toml / Cargo.lock
├── Makefile
├── README.md
├── docs/
│   ├── ARCHITECTURE.md     模块、事件循环、数据流、持久化与渲染管线
│   └── DSH-PROTOCOL.md     /connect 握手、RPC 信封、session/* 方法、事件解析与限制
├── scripts/
│   └── demo-mock.py        Strata 兼容的离线演示 Mock（无 GPU 预览）
├── src/
│   ├── main.rs  cli.rs  tui.rs
│   ├── app.rs  input.rs  theme.rs
│   ├── config.rs  session.rs  model.rs  util.rs
│   ├── strata.rs  openai.rs
│   ├── dsh.rs
│   └── ui/ (mod.rs, overlays.rs)
└── tests/
    └── integration.rs      进程内 HTTP Mock：本地 SSE / Strata 探测 / DSH 握手与回合 / 假 strata CLI
```

- **事件循环**：终端 `EventStream` + 后台任务 `mpsc` 通道 + 120ms tick；渲染与输入处理在同一个 `tokio::select!` 循环中完成。
- **后台任务**：本地 SSE 流、Strata 发现/探测/runtime 操作、DSH 连接/会话载入/回合轮询/取消。任务通过序号与 `session_id` 校验丢弃过期事件。
- **UI**：`ui/mod.rs` 负责主布局、侧栏、头部、对话折行与 Markdown、输入布局、状态栏与命令菜单；`ui/overlays.rs` 负责六个弹层。
- 更完整的说明见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

## 测试与验证

```bash
cargo test
cargo clippy --all-targets -- -D warnings
```

- **38 个单元测试**：SSE 解析（含 UTF-8 跨分片）、ChatCollector、DSH 信封/会话/目录/状态解析、模型选择配置串、工具参数摘要、事件 → 消息转换、Unicode 折行与截断、输入编辑器与历史、配置/凭据权限与脱敏、本地会话存储、命令菜单、URL 规整等。
- **4 个集成测试**（`tests/integration.rs`，进程内 Mock HTTP，无需 GPU/网络）：
  - 本地 Strata SSE 流式对话 + `/v1/models` + `/v1/status` 探测 + API key 错误提示；
  - DSH 握手（HTTP Basic Auth + Cookie）与 `verify_login`，包含错误令牌/密码；
  - DSH 回合轮询到完成、prompt 请求参数校验与 `session/cancel`；
  - 可执行假 `strata` CLI 的发现、runtime 启停/校验与失败摘要。
- **实时联调（开发时已执行）**：
  - 使用 `strata serve --engine mock --profile ... --port 18081` 启动 Strata 的 mock 引擎，验证 `mt ask` 本地流式回复与 TUI 对话；
  - 启动本机 `dsh --profile web --patch ... --no-open --port 39124`，将模型提供方指向上述 Strata mock；验证 `mt login`、`mt ask --backend dsh`、`mt doctor` 以及 tmux 中的完整 TUI 流程：自动连接、登录弹层提交、DSH 会话创建/对话、模型选择器、会话列表、DSH 控制面板与退出登录。
- 没有真实模型/GPU 时，可用 `scripts/demo-mock.py` 或集成测试验证绝大部分行为；真实 Strata 的启动/校验命令格式已在代码中按 `strata runtime --help` 对齐，并在假 CLI 测试中覆盖解析与摘要逻辑。

## 隐私与安全

- **本地优先**：默认后端为 Strata，本地对话仅访问本机地址；只有登录并切换到在线 DSH 后才会连接远端。
- **无遥测**：MT 不包含任何统计、上报或第三方分析代码。
- **凭据保护**：密码与令牌仅以 0600 权限保存在 `dsh_account.toml`；界面、诊断输出与 `Debug` 均脱敏；HTTP 错误体仅截断展示。
- **HTTPS**：远程地址建议使用 HTTPS；登录弹层在非本机明文 HTTP 时显示警告。TLS 校验使用 rustls 平台验证器。
- **重定向**：DSH 客户端禁用自动重定向，避免令牌或 Cookie 被带到意外位置。
- **凭据明文保存说明**：为便于重启后自动连接，MT 将 DSH 密码/令牌明文保存在 0600 文件中（未接入系统 keyring）。对共享主机敏感时请使用 `/logout` 清除，或仅在需要时登录。
- **审批与问卷**：在线 DSH 的工具审批/问卷卡片仍需在 DSH Web 中处理；MT 会提示等待状态并允许取消回合。

## 已知限制与后续计划

当前限制：

- DSH 回合采用 HTTP 轮询（非 WebSocket），表现为步骤级而非逐 token 的流式更新；单次事件拉取只取最近 32 条消息（载入会话 40 条），超长历史会被截断显示。
- 不支持在 MT 中回答 DSH 的审批/问卷卡片，也不支持图片/文件附件上传。
- DSH 协议适配基于 `0.2.2-rc.5` 实测；未来版本的方法名或事件结构变化可能导致不兼容。
- MT 不提供 DSH 原生“用户名密码账号登录”（那属于 DSH 的浏览器 OAuth 流程）；登录弹层中的用户名/密码用于在线部署的 HTTP Basic Auth，API 令牌用于 DSH Web 握手。
- 本地会话仅在 Strata 后端持久化；DSH 会话历史保存在远端，由 DSH 管理。
- 不支持鼠标操作（为保留终端原生文本选择与复制）。
- 没有内置系统 keyring；凭据明文保存在 0600 文件中。
- 退出 MT 时不会自动取消远端运行中的 DSH 回合，也不会自动停止 Strata 运行时。

后续可做：

- DSH WebSocket（`/api/remote.mux`）令牌级流式与交互卡片回答；
- 原生 keyring 凭据存储；
- 更多主题、鼠标选择复制、会话导出与本地 DSH 会话搜索；
- 在 DSH 侧支持待审批卡片的内嵌操作。

## 开发

```bash
make fmt       # cargo fmt
make lint      # cargo clippy --all-targets -- -D warnings
make test      # cargo test
make check     # fmt + lint + test
make release   # release 构建
make install   # 安装 target/release/mt 到 ~/.local/bin/mt
make demo      # 启动 scripts/demo-mock.py（默认端口 18082）
```

调试提示：

- 使用 `MT_CONFIG_DIR` / `MT_DATA_DIR` 指向临时目录，可以不影响日常配置与会话地试用不同后端或 Mock。
- `mt doctor` 会分别打印 Strata 与在线 DSH 的诊断；配置了账号时会尝试握手并列出远端会话/模型数量。
- 终端宽度不足 46×12 时 MT 显示“终端窗口过小”提示；低于 108 列时自动隐藏侧栏；弹层会随终端尺寸收缩。

## 许可

MIT License。详见 [LICENSE](LICENSE)。

MT (AI-TUI) 是独立的第三方客户端，与 DeepSeek Harness（DSH）及 Strata 项目无官方隶属关系；相关名称归各自权利人所有。
