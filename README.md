# MT (AI-TUI)

**本地优先的终端 AI 工作台**：Rust 编写的全屏 TUI，内置 **Strata** 本地推理控制面，可连接 **在线 DSH（DeepSeek Harness）**，并支持 **任意 OpenAI 兼容的在线 / 本地模型提供方**。

`mt` 一个命令进入终端界面：左侧显示执行过程与结果，右侧显示思考过程；模型参数启动时按本机硬件自动调优、也可手动修改；历史聊天记录可带预览查看；在线模型可查看 token 消耗与账户余额。

```text
 ███╗   ███╗ ████████╗     │╭────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╮
 ████╗ ████║ ╚══██╔══╝     ││  ◆ 本地 Strata  demo-strata-model  ·  用三点介绍 MT 的能力，并…             ● 已连接  ctx 32.8k  87.4 tok/s  Σ 188 tok │
 ██╔████╔██║    ██║        │╰────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯
 ██║╚██╔╝██║    ██║        │ ╭ 执行过程与结果 ──────────────────────────────────────────────────────╮╭ 思考过程 ────────────────────────────────────╮
 ╚═╝ ╚═╝ ╚═╝    ╚═╝        │ │ 你   21:57                                                           ││ ⋯ 思考   demo-strata-model  21:57            │
   A I · T U I   v0.2.0    │ │▌ 用三点介绍 MT 的能力，并给一个启动 Strata 的代码示例                │││ 用户想要一个简短介绍和启动示例。先给出三点能│
                           │ │                                                                      │││ 力，再附上一段可执行的命令。                │
 后端 · F2 切换            │ │ ✦ MT   demo-strata-model  188 tok · 87.4 tok/s · 1.8s                ││                                              │
 ╭─ 本地 Strata ────────── │ │  本地优先的 AI 工作台                                                ││                                              │
 │ ● 运行中  当前         ││ │                                                                      ││                                              │
 │ demo-strata-model      ││ │  MT 把两种后端放进同一个终端界面：                                   ││                                              │
 ╰────────────────────────╯│ │                                                                      ││                                              │
                           │ │  • 本地 Strata：驱动本机已安装的 Strata                              ││                                              │
 ╭─ 在线 DSH ────────────  │ │  运行时，模型与推理都在本机完成。                                    ││                                              │
 │ ○ 未登录               ││ │  • 在线 DSH：通过用户名/密码（HTTP Basic Auth）与 API 令牌连接       ││                                              │
 │ 未登录 · F6 登录       ││ │  DSH Web。                                                           ││                                              │
 ╰────────────────────────╯│ │  • 会话、模型选择、思考过程与工具调用都在同一个界面里呈现。          ││                                              │
   另有 2 个模型提供方 · F2│ │                                                                      ││                                              │
                           │ │  启动本地 Strata 的示例命令：                                        ││                                              │
 会话 · F3 全部（1）       │ │                                                                      ││                                              │
 ▸ 用三点介绍 MT 的能力，… │ │  │ strata runtime start --profile launch-compact-128k --wait 90      ││                                              │
  …（中间空行省略）…
                           │ │                                                                      ││                                              │
                           │ │                                                                      ││                                              │
 ──────────────────────────│ ╰──────────────────────────────────────────────────────────────────────╯╰──────────────────────────────────────────────╯
  F1  帮助   F4  Strata    │╭ 输入 ──────────────────────────────────────────────────────────────────────────────────────────────────────────────────╮
  F2  后端   F5  模型      ││ 给 MT 发消息… 输入 / 打开命令 · ? 查看帮助                                                                             │
  F7  参数   F8  用量      │╰────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯
  F6  DSH  /  命令  ?  帮助│  MT  Enter 发送 · Shift+Enter 换行 · Esc 清空/取消 · / 命令 · ? 帮助                       ● Strata · demo-strata-model
```

> 截图来自 `scripts/demo-mock.py` 离线 Mock 的实际 tmux 抓屏（v0.2.0）。界面为中文，三套主题：极光（默认）、余烬、单色。

---

## 目录

- [功能特性](#功能特性)
- [环境要求](#环境要求)
- [安装与构建](#安装与构建)
- [快速开始](#快速开始)
- [界面与交互](#界面与交互)
- [模型参数与硬件自适应](#模型参数与硬件自适应)
- [历史聊天记录](#历史聊天记录)
- [内置 Strata 与本地模型](#内置-strata-与本地模型)
- [在线 DSH](#在线-dsh)
- [其他在线模型与本地模型提供方](#其他在线模型与本地模型提供方)
- [用量与余额](#用量与余额)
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

- **左右分栏的聊天窗口**：左侧「执行过程与结果」只显示用户消息、工具调用、正文结果、错误与系统提示；右侧「思考过程」单独显示模型的 `reasoning` / `reasoning_content` 思考内容。两栏独立滚动（`PgUp/PgDn` 与 `Ctrl+PgUp/PgDn`），窄终端（内容宽度 < 78）自动退化为单栏合并视图。
- **模型参数与硬件自适应**：启动时探测 CPU 线程、内存与 NVIDIA GPU 显存，按硬件档位自动设置上下文预算、最大输出、温度、top_p、top_k，并写入配置；`F7` 参数面板可逐项手动调整（修改任意项即转为手动模式，`A` 可重新自动检测）。参数实际发送给本地 Strata 与自定义 OpenAI 兼容提供方，历史消息按上下文预算自动裁剪。
- **历史聊天记录**：`F3` 打开左右双栏历史浏览器——左侧列出本地 Strata、自定义提供方与在线 DSH 的会话（含当前会话标记），右侧实时预览选中会话的完整消息；支持 `PgUp/PgDn` 预览滚动、`Enter` 打开、`N` 新建、`R` 刷新。在线 DSH 会话会自动缓存到本地，**离线也能查看缓存历史**；`Ctrl+N` 可在任意时刻快速新建会话。
- **用量与余额**：`F8` 查看本会话 token（输入/输出/缓存读写/命中率）、本地缓存历史累计、DSH 远端会话累计；在线模型下查询余额：
  - 在线 DSH：通过 `account/getState`、`account/getProfile`、`account/getBalance` 读取 DSH 主机所登录 DeepSeek 账号的钱包余额、用量链接与充值链接。
  - 在线模型提供方：DeepSeek 官方地址自动查询 `/user/balance`，或使用配置的 `balance_url`。
  - 本地 Strata / 本地提供方不产生在线余额。
- **多种模型后端**：
  - 内置 **本地 Strata**（驱动本机 Strata CLI、运行时与 OpenAI 兼容接口）；
  - 内置 **在线 DSH**（用户名/密码 HTTP Basic Auth + API 令牌，`/connect` 握手与 `/api/session/*` Remote）；
  - `[[providers]]` 自定义 **OpenAI 兼容** 在线模型（DeepSeek API、OpenAI、OpenRouter 等）与本地模型（Ollama、LM Studio、vLLM、llama.cpp 等）；常见本地服务与环境变量 `DEEPSEEK_API_KEY` 会被自动发现。
  - `F2` 打开「后端与模型提供方」选择器；`F5` 模型选择器（DSH 模型可用 `←→/Tab` 切换思考档位）。
- **类 dsh-tui 的 TUI 体验**：全屏圆角界面、MT Logo、Markdown 子集渲染、流式统计（tokens / tok/s / 耗时 / 缓存命中率）、自动生成标题、命令菜单（`/` 触发，`Tab` 补全）、toast 状态提示、多行输入框与 200 条输入历史。
- **单二进制 + 脚本化 CLI**：Rust 2024 + `ratatui 0.30` + `tokio` + `reqwest (rustls)`；另提供 `mt doctor`、`mt login`、`mt ask`。

## 环境要求

- Linux 或 macOS 终端（256 色 / TrueColor 效果最佳；tmux 可用）。
- Rust `1.88+`（edition 2024；在 Rust 1.100.1 上开发与测试）。
- **本地 Strata**（可选但默认）：已安装 Strata（Terminal 或 Desktop）、至少保存过一个 profile、下载好模型。MT 不捆绑 Strata 引擎或模型权重。
- **在线 DSH**（可选）：可访问的 DSH Web 地址与 API 令牌；反向代理 Basic Auth 后还需要用户名/密码。
- **自定义在线/本地模型**（可选）：任何 OpenAI 兼容端点；常见本地服务会被自动探测。
- 无 GPU / 未安装 Strata 时可用仓库自带的 `scripts/demo-mock.py` 预览全部界面与流式效果。

## 安装与构建

```bash
cd mt-ai-tui
cargo test
cargo build --release
make install            # install -Dm755 target/release/mt ~/.local/bin/mt
mt --version            # mt 0.2.0
```

## 快速开始

### 1）本地 Strata 对话（默认，完全本地）

```bash
mt
```

- 首次启动会探测本地 Strata 与硬件。若 Strata 未运行：按 `F4` 打开控制台，再按 `S` 启动（等价于 `strata runtime start --profile <name> --wait 90`）；首次加载模型可能需要 1–2 分钟。
- 默认自动选择名称以 `launch-` 开头的 profile 并按其 host/port/model 规划探测服务，失败时尝试 `http://127.0.0.1:8080/v1`；也可用 `[strata].base_url` 显式指定。若 Strata 启用了 API key，设置 `[strata].api_key` 或环境变量 `STRATA_API_KEY`。
- 输入消息回车即可；左侧看结果，右侧看思考过程。

### 2）无 GPU 预览（离线 Mock）

```bash
# 终端 A：Strata 兼容 Mock（流式 SSE、reasoning_content、/v1/status、/user/balance）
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

### 3）连接在线 DSH

按 `F6` 或输入 `/login` 打开登录弹层（地址、用户名/密码可选、API 令牌必填）；登录成功后自动保存凭据并切换到在线 DSH。之后：

- 直接输入消息创建/续写 DSH 会话；
- `F3` 选择远端会话或查看本地缓存的 DSH 历史；
- `F5` 选择模型，`←→ / Tab` 调整思考档位；
- `F6` 连接面板（`R` 重连、`L` 登录/切换账号、`O` 退出登录、`S` 刷新会话、`N` 新建会话、`U` 用量与余额）。

非交互式登录：

```bash
TOKEN=$(grep -oE 'token=[A-Za-z0-9_.~-]+' /tmp/dsh.log | head -1 | cut -d= -f2)
mt login --url http://127.0.0.1:39123 --token "$TOKEN"
# 带反向代理 Basic Auth 时：
# mt login --url https://dsh.example.com --username alice --password '***' --token "$TOKEN"
```

### 4）添加其他在线 / 本地模型

- 常见本地 OpenAI 兼容服务（Ollama `:11434`、LM Studio `:1234`、vLLM `:8000`、llama.cpp `:8080`）会被自动探测；设置了 `DEEPSEEK_API_KEY` 环境变量时会自动发现 DeepSeek 官方 API。
- 其他提供方写入 `[[providers]]`（见[配置参考](#配置参考)），然后 `F2` 选择它，`F5` 选择模型。
- `/mode provider:<id>` 也可直接切换，`mt ask --backend provider:<id>` 可脚本化调用。

### 5）查看历史、参数与用量

- `F3` 历史聊天记录（带预览）；`Ctrl+N` 新建会话。
- `F7` 模型参数（自动/手动）；`A` 重新按硬件推荐。
- `F8` 用量与余额；`R` 刷新。

## 界面与交互

- **侧栏**（宽度 ≥112 且高度 ≥24，`Ctrl+B` / `/sidebar` 开关）：MT Logo、本地 Strata / 在线 DSH 状态卡片、当前自定义提供方卡片（或「另有 N 个模型提供方」提示）、当前后端的历史会话列表、快捷键提示。
- **头部**：后端徽标（本地 Strata / 在线 DSH / 提供方名称）、模型、会话标题；右侧显示滚动指示、生成动画、连接/提供方状态、上下文与速度（Strata）、本会话 `Σ … tok` 与 DSH 缓存命中率。
- **对话区（宽屏左右分栏）**：
  - 左栏「执行过程与结果」：用户消息、助手模型/统计、工具调用摘要、Markdown 正文、错误与系统消息；
  - 右栏「思考过程」：每条助手消息的思考内容，带模型与时间标签；`Ctrl+O` 可隐藏/显示该窗格；
  - 窄屏（内容宽度 < 78）自动合并为单栏，行为与旧版一致。
- **输入框**：1–6 行自适应高度、Unicode 安全光标、粘贴规整、显示字数；占位提示会根据空输入显示。
- **状态栏**：按键提示、toast（成功/警告/错误）与当前后端/模型。
- **命令菜单**：输入以 `/` 开头时弹出，随输入过滤；`Tab` 补全、`↑↓` 选择、`Enter` 执行。

### 快捷键

| 按键 | 功能 |
| --- | --- |
| `Enter` | 发送消息；命令菜单打开时执行选中命令 |
| `Shift+Enter` / `Ctrl+J` / `Alt+Enter` | 插入换行（多行输入） |
| `Tab` | 补全选中的斜杠命令为 `/name ` |
| `↑ / ↓` | 命令菜单打开时选择命令；否则浏览输入历史 |
| `Esc` | 取消当前生成 → 关闭弹层 → 清空输入 |
| `Ctrl+C` | 生成中=取消；有输入=清空；空闲空输入连按两次=退出 |
| `Ctrl+Q` | 立即退出 MT |
| `Ctrl+N` | **新建当前后端的会话** |
| `Ctrl+D` | 空闲且输入为空时退出；否则删除光标处字符 |
| `Ctrl+U / Ctrl+K / Ctrl+W` | 删除到行首 / 删除到行尾 / 删除前一个词 |
| `Ctrl+A / Ctrl+E`、`Home / End` | 逻辑行首 / 行尾 |
| `Ctrl+← / Ctrl+→` | 按词移动光标 |
| `PgUp / PgDn` | 滚动左侧「执行过程与结果」窗格（±10 行；单栏时滚动整个对话） |
| `Ctrl+PgUp / Ctrl+PgDn` | 滚动右侧「思考过程」窗格（±10 行） |
| `Ctrl+Home / Ctrl+End` | 左侧跳到顶部 / 回到底部自动跟随；`Alt+Home / Alt+End` 操作右侧 |
| `Ctrl+P` | 打开命令菜单（等价于输入 `/`） |
| `Ctrl+B` | 显示/隐藏侧栏 |
| `Ctrl+O` | 显示/隐藏右侧思考过程窗格 |
| `Ctrl+L` | 清屏并强制重绘 |
| `F1` 或空输入下的 `?` | 打开帮助弹层 |
| `F2` | **后端与模型提供方选择器**（Strata / DSH / 自定义提供方） |
| `F3` | **历史聊天记录**（列表 + 预览） |
| `F4` | Strata 本地控制台 |
| `F5` | 模型选择器（DSH 模型 `←→/Tab` 切换思考档位） |
| `F6` | 在线 DSH 连接面板（未登录时直接打开登录弹层） |
| `F7` | **模型参数设置**（自动/手动） |
| `F8` | **用量与余额** |

**弹层内按键**

| 弹层 | 按键 |
| --- | --- |
| 帮助 | `↑↓ / j k`、`PgUp / PgDn` 滚动；`Esc` / `F1` / `?` 关闭 |
| 登录 | `Tab` / `Shift+Tab` 或 `↑↓` 切换字段；`←→ / Home / End / Backspace / Delete` 编辑；`Ctrl+U` 清空；`Enter` 提交；`Esc` 取消 |
| Strata 控制台 | `S` 启动、`X` 停止、`R` 重启、`V` 校验、`P` 刷新、`Esc` 关闭 |
| 历史聊天记录 | `↑↓ / j k` 选择；`PgUp / PgDn` 滚动预览；`Home / End` 预览顶/底；`Enter` 打开/新建；`N` 新建；`R` 刷新；`Esc` 关闭 |
| 模型选择器 | `↑↓ / j k`、`PgUp / PgDn` 选择；`←→ / h l / Tab` 切换 DSH 思考档位；`Enter` 确认；`Esc` 取消 |
| DSH 面板 | `R` 重连、`L` 登录/切换账号、`O` 退出登录、`S` 刷新会话、`N` 新建会话、`U` 用量余额、`Esc` 关闭 |
| 参数设置 | `↑↓` 选择；`←→` 调整；`PgUp / PgDn` 大步调整；`Home / End` 边界；`A` 自动检测；`Space / Enter` 切换自动；`Esc` 关闭 |
| 用量与余额 | `R` 刷新用量与余额；`Esc` 关闭 |
| 后端与提供方 | `↑↓ / PgUp / PgDn` 选择；`Enter` 切换；`R` 重新探测 Strata 与提供方；`Esc` 关闭 |

### 斜杠命令

| 命令 | 说明 |
| --- | --- |
| `/help` | 快捷键与命令帮助 |
| `/login` / `/logout` | 登录在线 DSH / 退出并清除凭据 |
| `/dsh` | 在线 DSH 连接面板 |
| `/strata` | 打开本地 Strata 控制台 |
| `/start` / `/stop` / `/restart` / `/verify` | 启动 / 停止 / 重启 / 校验本地 Strata 运行时 |
| `/status` | 把当前后端、Strata、DSH、提供方、参数与 token 状态写入当前会话 |
| `/mode [strata\|dsh\|provider:id]` | 不带参数打开后端/提供方选择器；带参数直接切换 |
| `/providers` | 后端与模型提供方选择器（同 `/mode`） |
| `/model` | 选择当前后端的模型（DSH 可切换思考档位） |
| `/params` | 模型参数设置（自动/手动） |
| `/new` | 新建当前后端会话（同 `Ctrl+N`） |
| `/sessions` / `/history` | 历史聊天记录（带预览） |
| `/clear` | 清空当前会话内容；DSH 下开始新会话 |
| `/reasoning` | 显示/隐藏思考过程窗格（写入配置） |
| `/usage` | 用量与余额（同 `F8`） |
| `/sidebar` / `/theme` / `/quit` | 侧栏 / 主题（极光→余烬→单色）/ 退出 |

## 模型参数与硬件自适应

启动时 MT 异步探测硬件（`/proc/meminfo`、`/proc/cpuinfo`、`nvidia-smi`；AMD 等 GPU 若可通过 Strata `/v1/status` 读到显存也会自动合并），在配置 `[params]` 为 `auto = true`（默认）时应用推荐档位并写回 `config.toml`：

| 档位（显存） | 上下文预算 | 最大输出 tokens | 温度 / top_p / top_k |
| --- | --- | --- | --- |
| ≥ 16 GB | 32768 | 4096 | 0.70 / 0.90 / 40 |
| 7.5–16 GB（如 8 GB 显卡） | 16384 | 2048 | 0.70 / 0.90 / 40 |
| 6–7.5 GB | 12288 | 2048 | 0.70 / 0.90 / 40 |
| 4–6 GB | 8192 | 1536 | 0.70 / 0.90 / 40 |
| < 4 GB 或无 GPU | 按内存：≥64G→16384/2048；≥32G→8192/1536；≥16G→4096/1024；否则 2048/512 | 同上 | 同上 |

- 参数面板 `F7` 显示硬件摘要、推荐依据、当前模式（自动/手动）与 8 个可调项：温度、top_p、top_k、最大输出 tokens、上下文预算、思考强度（auto/off/low/high/xhigh）、思考预算（tokens，0=不限制）、自动调参开关。
- 手动修改任意一项会立即把 `auto` 设为 `false` 并保存；按 `A` 按当前硬件重新推荐并恢复自动模式。手动模式下重启不会被覆盖；可在配置中把 `auto` 改回 `true`。
- **生效范围**：
  - 本地 Strata：`temperature`、`top_p`、`max_tokens`、`top_k`（>0 时）、`reasoning_effort`（非 auto 时）、`reasoning_budget_tokens`（>0 时）随请求发送。
  - 自定义 OpenAI 兼容提供方：`temperature`、`top_p`、`max_tokens`；如服务不识别 `stream_options` 会自动去掉后重试一次。top_k / 思考参数不会发送给通用提供方。
  - 在线 DSH：采样由 DSH 服务端管理；在 `F5` 模型选择器中可用 `←→/Tab` 为该会话切换模型支持的思考档位（`reasoningEffort`）。
- **上下文裁剪**：发送前把 `上下文预算 − 最大输出` 作为 prompt/历史预算（至少 512），保留最近的消息窗口，估算方式为 CJK 字符 ≈ 1 token、ASCII 4 字符 ≈ 1 token；本地 Strata 还会以服务端 `/v1/models` / `/v1/status` 报告的上下文长度上限截断预算；提供方模型带 `context_length` 时同样取较小值。

## 历史聊天记录

- **F3 历史浏览器**（`/sessions`、`/history`）：
  - 左侧：第一行是「＋ 新建会话 · 当前后端」，其后按更新时间倒序显示所有本地缓存会话：本地 Strata、各自定义提供方的会话，以及在线 DSH 的本地缓存会话（在线时合并远端会话列表）。每项显示后端色点、当前标记、标题与详情（后端名、模型、消息数/时间、token 数等）。
  - 右侧：选中会话的预览（标题、后端、模型、消息数、逐轮消息、工具调用、思考摘要、token 统计）；DSH 远端尚未缓存的会话会提示「登录后按 Enter 从远端载入」。
  - `Enter` 打开选中的会话；`N` 新建当前后端会话；`R` 刷新（DSH 已连接时同时刷新远端列表）。
  - 打开属于其它后端的会话会自动切换后端（本地 Strata / 提供方 / 在线 DSH）。未连接 DSH 时，已缓存的 DSH 会话仍可打开为离线只读视图；重新登录后会自动从远端刷新并继续。
- **本地持久化**：会话保存在 `~/.local/share/mt/sessions/<id>.json`（0600）。本地/提供方会话包含完整消息、思考、工具摘要与 token 统计；DSH 会话在每次轮询、载入、完成、取消后写入缓存（以远端 `sessionId` 为 id）。
- **新建会话**：`Ctrl+N`、`/new` 或历史浏览器中的新建项；DSH 下发送首条消息时才会在线创建会话。
- **侧栏**：只显示当前后端的历史会话（最多若干条，超出用 `F3` 查看全部）。

## 内置 Strata 与本地模型

| 能力 | 实现 |
| --- | --- |
| 发现 | `strata --version`；`strata profile list --json`（失败回退扫描 profiles 目录）；`strata runtime start --profile <p> --plan --json` 只读规划 host/port/model |
| 探测 | `GET {base}/models` + `GET {root}/v1/status`，每 4 秒刷新 |
| 启动 / 停止 / 重启 / 校验 | `strata runtime start --profile <p> --wait <start_timeout_secs> --json` / `stop --wait 30` / `restart --wait 30 --startup-wait …` / `verify --wait 30 --load` |
| 对话 | `POST {base}/chat/completions`，`stream=true` + `stream_options.include_usage`，解析 `content` / `reasoning_content` / `usage` |
| 模型 | `F5` 选择；优先级：本次选择 / `[strata].model` / 服务端当前模型 / profile 模型 |

- 有效服务地址：`[strata].base_url` > profile 规划地址 > `http://127.0.0.1:8080/v1`。
- 启动的 Strata 运行时由 Strata 自己托管，**MT 退出后继续运行**；需要停止时按 `X` 或 `strata runtime stop --profile <p>`。
- `[strata].auto_start = true` 时，首次探测不可达且具备 profile 与 CLI 会自动启动一次。
- **本地模型提供方**（不属于 Strata）：Ollama、LM Studio、vLLM、llama.cpp 等 OpenAI 兼容服务可配置在 `[[providers]]`（`kind = "local"`），或由自动探测发现（Ollama :11434、LM Studio :1234、vLLM :8000、llama.cpp :8080；与 Strata 地址相同的端点会被排除，避免重复识别）。

## 在线 DSH

协议细节、认证流程与 curl 复验见 [docs/DSH-PROTOCOL.md](docs/DSH-PROTOCOL.md)。核心要点：

- **两层认证**：反向代理 Basic Auth（用户名/密码，可选）+ DSH 启动令牌（API 令牌，必填）。
- **握手**：`GET {base}/connect?token=…&interactions=answer`（禁用自动重定向）→ 读取 `Set-Cookie`；RPC 401/403 时清空 Cookie 自动重新握手一次。
- **Remote 方法**：session/list、modelCatalog、create、selectModel、prompt、state、events、cancel、rename，以及 account/getState、account/getProfile、account/getBalance（用量余额）。
- **回合更新**：每 `poll_interval_ms`（默认 500ms）轮询 `session/state`，`cursor` 变化时拉取 `session/events` 重建消息；步骤级更新（非逐 token）；支持 Esc 取消（`session/cancel`）。
- **Token 用量**：解析 `assistant/message` 事件的 `usage`（inputTokens、outputTokens、cacheReadTokens、cacheWriteTokens、totalTokens）写入消息统计；会话级 tokenUsage 从 `session/list` 的 `projections.values.tokenUsage` 读取，用于头部、F3 历史详情与 F8 用量面板。
- **历史缓存**：会话消息、工具调用与思考过程保存到本地，离线可查看。
- **测试版本**：DSH `0.2.2-rc.5`。不同版本的方法签名可能变化，升级后可用 `mt doctor` 或文档中的 curl 步骤复验。

## 其他在线模型与本地模型提供方

在 `config.toml` 的 `[[providers]]` 中配置 OpenAI 兼容提供方：

```toml
[[providers]]
id = "deepseek"                       # 唯一 id：小写字母/数字/-/_，不能是 strata 或 dsh
name = "DeepSeek API"
kind = "online"                       # online 或 local
base_url = "https://api.deepseek.com/v1"
api_key_env = "DEEPSEEK_API_KEY"      # 或直接 api_key = "sk-..."（配置文件 0600）
models = ["deepseek-chat", "deepseek-reasoner"]   # 可选；会与 /v1/models 合并
default_model = "deepseek-chat"
# balance_url = "https://example.com/custom/balance"  # 可选；DeepSeek 官方地址自动用 /user/balance

[[providers]]
id = "ollama-custom"
name = "Ollama 自定义"
kind = "local"
base_url = "http://127.0.0.1:11434/v1"
models = []
default_model = "qwen2.5-coder:14b"
```

- 自动发现：启动后（Strata 地址确定后）并发探测 Ollama（11434）、LM Studio（1234）、vLLM（8000）、llama.cpp（8080）；可达的本机服务会出现在 `F2` 列表中。存在 `DEEPSEEK_API_KEY` 且未显式配置同 id/同地址提供方时，自动添加 DeepSeek 官方 API。
- 探测逻辑：`GET {base}/models`（自动补全 `/v1`，可选 Bearer key，3 秒超时）；在线提供方缺少 API key、401/403、404 或连接失败都会在 `F2` 面板中显示原因。
- 切换与模型：`F2` 选择提供方，`F5` 选择模型（优先当前选择 → `default_model` → 第一个模型）；选中模型会写回 `default_model`。
- 会话隔离：每个 `provider:<id>` 拥有独立的本地会话序列，切换后端时自动保存并恢复各自会话。
- 请求：通用提供方只发送 `temperature`、`top_p`、`max_tokens` 与 `stream=true`；若服务返回 400/422 且错误提到 `stream_options` / `include_usage`，自动去掉后重试一次。用量从流式 `usage` 统计，余额由 `balance_url` 或 DeepSeek `/user/balance` 获取。

## 用量与余额

按 `F8` 或输入 `/usage` 打开（`R` 刷新）：

- **Token 消耗**：
  - 本会话：DSH 优先使用当前会话在远端列表中的累计 tokenUsage（不可用时按已载入消息统计）；本地 Strata/提供方按会话消息里的每次响应 usage 求和。显示输入（未缓存 / 缓存读 / 缓存写）、输出、总计与缓存命中率。
  - 本地缓存历史累计：当前后端所有本地保存会话的消息统计之和（DSH 为本地缓存会话）。
  - DSH 远端累计：列表可见所有远端会话的 tokenUsage 之和（仅在线 DSH）。
- **在线余额**：
  - 在线 DSH：`account/getState`（是否存有 DeepSeek 账号凭据、用量/充值链接）→ `account/getProfile`（昵称、脱敏联系方式）→ `account/getBalance`（充值钱包 + 赠送钱包）。若 DSH 未登录账号、仅配置 API key、或部署未暴露账号接口，会显示明确说明而不是报错。
  - 在线提供方：DeepSeek 官方地址自动请求 `{root}/user/balance`，或请求配置的 `balance_url`（支持 DeepSeek `balance_infos` 格式或 `{total_balance, currency, granted_balance, topped_up_balance}` 简化格式）。
  - 本地 Strata 与本地提供方：说明不产生在线费用。
- 金额展示最多保留 4 位小数并去掉多余 0；token 大数使用 k/M/B 人读格式。

## 配置参考

默认配置路径 `~/.config/mt/config.toml`，所有字段都有默认值：

```toml
[general]
default_backend = "strata"        # "strata" / "dsh" / "provider:<id>"

[strata]
command = "strata"
base_url = ""                     # 留空自动探测；例如 "http://127.0.0.1:18080/v1"
profile = ""                      # 留空自动选择 launch-* profile
api_key = ""                      # 或环境变量 STRATA_API_KEY
auto_start = false
start_timeout_secs = 90
request_timeout_secs = 600        # 本地 Strata 与自定义提供方共用
model = ""

[dsh]
url = ""                          # 登录弹层预填地址
default_cwd = ""                  # 新会话远端工作目录
model = ""                        # 偏好模型 "provider/model[@effort]"；TUI 选模型会写回
request_timeout_secs = 30
poll_interval_ms = 500
wait_timeout_secs = 900

[ui]
theme = "aurora"                  # aurora / ember / mono
show_reasoning = true             # 右侧思考过程窗格
show_sidebar = true

[params]                          # 由 F7 自动维护
auto = true                       # true=启动时按硬件推荐；手动修改后自动变 false
temperature = 0.7
top_p = 0.9
top_k = 40                        # 仅本地 Strata；0 不发送
max_tokens = 2048
context_budget = 16384
reasoning_effort = "auto"         # auto/off/low/high/xhigh；仅本地 Strata
reasoning_budget = 0              # 0 不限制；仅本地 Strata

[[providers]]                     # 可重复多段；详情见上一节
id = "deepseek"
name = "DeepSeek API"
kind = "online"
base_url = "https://api.deepseek.com/v1"
api_key_env = "DEEPSEEK_API_KEY"
models = ["deepseek-chat", "deepseek-reasoner"]
default_model = "deepseek-chat"
balance_url = ""
enabled = true
```

环境变量：

| 变量 | 作用 |
| --- | --- |
| `MT_CONFIG_DIR` / `MT_DATA_DIR` | 覆盖配置目录 / 数据目录（默认 `~/.config/mt`、`~/.local/share/mt`） |
| `STRATA_API_KEY` | 未配置 `[strata].api_key` 时的 Strata API key |
| `DSH_API_TOKEN` / `DSH_WEB_TOKEN` | `mt login` 未提供 `--token` 时的回退令牌来源 |
| `DEEPSEEK_API_KEY` | 自动发现 DeepSeek 官方提供方；也常用作提供方的 `api_key_env` |
| `HOME` | 决定默认配置/数据目录 |

文件权限：配置、DSH 凭据、会话与输入历史均以 0600 原子写入；凭据文件 `~/.config/mt/dsh_account.toml`。

## 命令行模式

```text
mt                       启动 TUI
mt doctor                环境诊断：Strata、DSH（含账号余额）、硬件与参数、模型提供方、本地会话
mt login --url URL [--username U] [--password P] [--token T]
                         非交互式登录在线 DSH；验证成功后保存凭据（0600）
mt ask [--backend strata|dsh|provider:<id>] [--model M] [--session SID] "问题..."
                         单次提问并打印回复
```

- `mt ask` 本地 Strata / 提供方：按当前配置参数（`auto = true` 时先做一次硬件探测并采用推荐值）流式输出正文。
- `mt ask --backend dsh`：按配置或 `--model provider/model[@effort]` 选择模型；`--session SID` 继续已有会话；打印本轮最后一条用户消息之后的助手文本与 `DSH 会话：<id>`。
- `mt doctor` 在保存了 DSH 凭据时还会读取 DSH 账号资料与钱包余额（只输出掩码/规整后的金额），并列出自动发现的提供方。
- 密码/令牌放在命令行会进入 shell 历史；生产环境建议用 TUI 登录弹层或环境变量。

## 项目架构

```text
.
├── Cargo.toml / Cargo.lock
├── Makefile
├── README.md
├── docs/
│   ├── ARCHITECTURE.md
│   └── DSH-PROTOCOL.md
├── scripts/demo-mock.py        Strata 兼容离线演示 Mock（含 /user/balance）
├── src/
│   ├── main.rs  cli.rs  tui.rs
│   ├── app.rs                 状态、硬件/参数、提供方、会话、DSH、历史、命令
│   ├── app/keys.rs            键位处理与全部弹层交互
│   ├── app/events.rs          后台事件处理
│   ├── hardware.rs            硬件探测与参数推荐
│   ├── providers.rs           提供方探测、模型合并与余额查询
│   ├── input.rs  theme.rs  config.rs  session.rs  model.rs  util.rs
│   ├── strata.rs  openai.rs  dsh.rs
│   └── ui/ (mod.rs, overlays.rs)   分栏主界面 + 9 个弹层
└── tests/integration.rs
```

- **事件循环**：终端 `EventStream` + 后台任务 `mpsc` 通道 + 120ms tick；渲染与输入处理在同一 `tokio::select!` 循环中完成；任务通过序号与 `session_id` 丢弃过期事件。
- **弹层**：帮助、登录、Strata 控制台、历史聊天记录、模型选择、DSH 面板、模型参数、用量与余额、后端与提供方选择。
- 详见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) 与 [docs/DSH-PROTOCOL.md](docs/DSH-PROTOCOL.md)。

## 测试与验证

```bash
cargo test
cargo clippy --all-targets -- -D warnings
```

- **58 个单元测试**：Unicode 折行/截断、标题清理、金额与 token 格式、输入编辑器与历史、配置/凭据权限与脱敏、多后端键解析、模型参数裁剪、硬件档位与显存合并、SSE 解析与跨分片 UTF-8、请求体参数发送/通用提供方字段裁剪、DSH 信封/事件/用量/钱包/目录解析、提供方模型合并与余额解析、Strata 发现与 runtime 摘要、App 调参/多提供方会话隔离/历史条目/命令菜单等。
- **7 个集成测试**（`tests/integration.rs`，进程内 HTTP Mock）：
  - 本地 SSE 流式对话（含参数透传）+ `/v1/models`/`/v1/status` 探测 + API key 错误提示；
  - DSH Basic Auth 握手 + 模型目录/会话列表 + 错误令牌/密码；
  - DSH 回合轮询、prompt 参数校验与 cancel；
  - DSH 账号资料与钱包余额（含未登录状态）；
  - 自定义提供方模型探测、DeepSeek 余额解析、错误 key / 缺少 key / 本地提供方余额不可用；
  - 通用提供方在拒绝 `stream_options` 时自动重试；
  - 假 `strata` CLI 的发现、启停/校验与失败摘要。
- **实时联调（开发时已执行）**：使用 `scripts/demo-mock.py` 与 `strata serve --engine mock` 验证本地对话、分栏、参数自动/手动、用量、历史；使用本机 `dsh web`（模型指向 Mock）验证 DSH 登录、对话、分栏、token 用量、账号钱包余额、历史缓存与离线查看；使用自定义 online/local 提供方配置验证 F2 切换、F5 模型、F8 余额、`mt ask --backend provider:…`；用 tmux 抓屏核对所有弹层。

## 隐私与安全

- **本地优先**：默认后端为本地 Strata；只有主动切换或配置在线提供方 / DSH 后才会访问远端。无遥测。
- **凭据**：`dsh_account.toml` 权限 0600；界面、doctor、`Debug` 均脱敏；提供方 API key 支持环境变量（`api_key_env`）；`ProviderConfig` 的 `Debug` 已脱敏。
- **HTTPS 与重定向**：远程地址建议 HTTPS（登录弹层对非本机明文 HTTP 给出警告）；DSH 客户端禁用自动重定向，避免令牌/Cookie 被带往意外位置。
- **余额与账号接口**：仅在打开 `F8`（或 DSH 面板按 U、`mt doctor` 的 DSH 段）时查询 DSH 账号资料/余额；由 DSH 主机向 DeepSeek Platform 发起请求。
- **明文凭据说明**：DSH 密码/令牌为自动重连明文保存在 0600 文件中（未接 keyring）；共享主机请使用 `/logout` 清除。
- **审批/问卷**：在线 DSH 的工具审批/问卷卡片仍需在 DSH Web 处理；MT 提示等待并允许 Esc 取消回合。

## 已知限制与后续计划

- DSH 回合使用 HTTP 轮询（步骤级更新，非逐 token），事件拉取最多最近 32 条（载入会话 40 条）；超长历史预览/显示会被截断。
- 不支持在 MT 中回答 DSH 审批/问卷卡片，也不支持图片/文件附件上传；DSH 原生账号 OAuth 登录仍走 DSH Web。
- DSH 协议适配基于 `0.2.2-rc.5`；DSH 升级后需复验。
- 自定义提供方仅支持 OpenAI 兼容的 `/v1/chat/completions`（SSE）与 `/v1/models`；非 OpenAI 协议（如 Anthropic Messages）需经网关转换。
- 硬件探测：NVIDIA 走 `nvidia-smi`，其他 GPU 依赖 Strata `/v1/status` 的显存信息回退；无 GPU 时按内存档位推荐。
- 参数中的温度/top_p 等为全局共享（不按模型分别保存）；DSH 采样参数由服务端决定。
- 本地缓存仅在打开界面时查看；尚无全文搜索/导出（后续计划）。
- 不提供鼠标操作（保留终端原生选择复制）；无系统 keyring。

## 开发

```bash
make fmt       # cargo fmt
make lint      # cargo clippy --all-targets -- -D warnings
make test      # cargo test
make check     # fmt + lint + test
make release   # release 构建
make install   # 安装到 ~/.local/bin/mt
make demo      # 启动 scripts/demo-mock.py（默认 18082）
```

调试提示：用 `MT_CONFIG_DIR`/`MT_DATA_DIR` 指向临时目录即可隔离试验；`mt doctor` 汇总硬件、参数、Strata、DSH（含余额）、提供方与会话。

## 许可

MIT License。详见 [LICENSE](LICENSE)。

MT (AI-TUI) 是独立的第三方客户端，与 DeepSeek Harness（DSH）及 Strata 项目无官方隶属关系；相关名称归各自权利人所有。
