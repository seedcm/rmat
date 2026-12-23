# MT (AI-TUI)

**本地优先的终端 AI 工作台**：Rust 编写的全屏 TUI，内置 **Strata** 本地推理控制面，可连接 **在线 DSH（DeepSeek Harness）**，并支持 **任意 OpenAI 兼容的在线 / 本地模型提供方**。

`mt` 一个命令进入终端界面：左侧显示执行过程与结果，右侧显示思考过程（每次思考完成后自动折叠为对应需求，支持历史对话定位高亮；下方为模型调用工具区域，显示工具名称、执行过程与进度）；模型参数启动时按本机硬件自动调优；模型工具权限可按 `F9` 设定（只读/工作区/完全访问、审批策略、工具类别与工作区范围）；思考/执行期间可继续提交需求，按编号排队并自动依次执行，需要确认时弹出审批菜单（确认 / 拒绝 / 补充要求后重试）；侧栏实时显示 CPU、GPU、显存、内存与磁盘占用；历史聊天记录带预览；聊天可重命名并导出到指定路径；在线模型可查看 token 消耗与账户余额。

```text
 ███╗   ███╗ ████████╗     │╭────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╮
 ████╗ ████║ ╚══██╔══╝     ││  ◆ 本地 Strata  demo-strata-model  ·  用三点介绍 MT 的能力，并…               ⠧ 生成中  ● 已连接  ctx 32.8k  排队 2 项 │
 ██╔████╔██║    ██║        │╰────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯
 ██║╚██╔╝██║    ██║        │ ╭ 执行过程与结果 ──────────────────────────────────────────────────────╮╭ 思考过程 ────────────────────────────────────╮
 ╚═╝ ╚═╝ ╚═╝    ╚═╝        │ │ 你   22:22                                                           ││ ⋯ 思考   demo-strata-model  22:22  ⠧ 思考中… │
   A I · T U I   v0.3.0    │ │▌ 用三点介绍 MT 的能力，并给一个启动 Strata 的代码示例                │││ 用户想要一个简短介绍和启动示例。先给出三点能│
                           │ │                                                                      │││ 力，再附上一段可执行的命令。                │
 系统监控 · 实时           │ │ ✦ MT   demo-strata-model  ⠧ 生成中…                                  ││                                              │
 CPU  ░░░░░░░░ 2% 22核     │ │  本地优先的 AI 工作台                                                ││                                              │
 GPU  ░░░░░░░░ 0% 45°      │ │                                                                      ││                                              │
 显存 ░░░░░░░░ 0.0/8.0G    │ │  MT 把两种后端放进同一个终端界面：                                   ││                                              │
 内存 ████░░░░ 46% 14G/31G │ │                                                                      ││                                              │
 磁盘 ██░░░░░░ 273G/952G   │ │  • 本地 Strata：驱动本机已安装的 Strata                              ││                                              │
                           │ │  运行时，模型与推理都在本机完成。                                    ││                                              │
 后端 · F2 切换            │ │  • 在线 DSH：通过用户名/密码（HTTP Basic Auth）与 API 令牌连接       ││                                              │
 ╭─ 本地 Strata ────────── │ │  DSH Web。                                                           ││                                              │
 │ ● 运行中  当前         ││ │  • 会话、模型选择、思考过程与工具调用都在同一个界面里呈现。          ││                                              │
 │ demo-strata-model      ││ │                                                                      ││                                              │
 ╰────────────────────────╯│ │  启动本地 Strata 的示例命令：                                        ││                                              │
                           │ │                                                                      ││                                              │
 ╭─ 在线 DSH ────────────  │ │  │ strata runtime start --profile launch-compact-128k --wait 90      ││                                              │
 │ ○ 未登录               ││ │  │                                                                   ││                                              │
 │ 未登录 · F6 登录       ││ │                                                                      ││                                              │
 ╰────────────────────────╯│ │                                                                      ││                                              │
   另有 2 个模型提供方 · F2│ │                                                                      ││                                              │
                           │ │                                                                      ││                                              │
 会话 · F3 全部（1）       │ │                                                                      ││                                              │
 ▸ 用三点介绍 MT 的能力，… │ │                                                                      ││                                              │
                           │ │                                                                      ││                                              │
                           │ │                                                                      ││                                              │
                           │ │                                                                      ││                                              │
                           │ │                                                                      ││                                              │
                           │ │                                                                      ││                                              │
                           │ ╰──────────────────────────────────────────────────────────────────────╯╰──────────────────────────────────────────────╯
                           │╭ 排队请求 · 2 项 · 当前完成后自动执行 · Alt+↑↓ 选择 · Alt+E 编辑 · F10 管理 ────────────────────────────────────────────╮
                           ││ ▸  1. 再帮我总结一份今日开发计划                                                                                       │
 ──────────────────────────││    2. 最后列出三个需要优先验证的场景                                                                                   │
  F1  帮助   F4  Strata    │╰────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯
  F2  后端   F5  模型      │╭ 输入 · 生成中提交将自动排队 ───────────────────────────────────────────────────────────────────────────────────────────╮
  F3  历史   F7  参数      ││ 给 MT 发消息… 回车加入排队；F10 管理队列 · F9 权限 · ? 帮助                                                            │
  F6  DSH  F8  用量        │╰────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯
  F9  权限   F10  队列     │  ℹ 已加入排队：第 2 项（共 2 项）                                                          ● Strata · demo-strata-model
```

> 截图来自 `scripts/demo-mock.py` 离线 Mock 的实际 tmux 抓屏（v0.3.0）。界面为中文，三套主题：极光（默认）、余烬、单色。

---

## 目录

- [功能特性](#功能特性)
- [环境要求](#环境要求)
- [安装与构建](#安装与构建)
- [快速开始](#快速开始)
- [界面与交互](#界面与交互)
- [模型参数与硬件自适应](#模型参数与硬件自适应)
- [权限控制与审批确认](#权限控制与审批确认)
- [历史聊天记录](#历史聊天记录)
- [思考过程、历史对话与工具调用](#思考过程历史对话与工具调用)
- [项目地址与项目会话](#项目地址与项目会话)
- [需求队列（排队执行）](#需求队列排队执行)
- [系统监控侧栏](#系统监控侧栏)
- [重命名与保存聊天记录](#重命名与保存聊天记录)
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

- **左右分栏的聊天窗口**：左侧「执行过程与结果」只显示用户消息、工具调用、正文结果、错误与系统提示；右侧「思考过程」单独显示模型的 `reasoning` / `reasoning_content` 思考内容。两栏独立滚动（`PgUp/PgDn` 与 `Ctrl+PgUp/PgDn`），窄终端自动退化为单栏合并视图。
- **思考自动折叠与历史对话定位**：每一次思考完成后自动折叠，只显示对应的需求；`Alt+H`（或 `/rounds`）打开历史对话选择器，选择需求后自动滚动到其最开始的思考项并整行高亮、展开；`Alt+T` 可手动折叠/展开。从 F3 历史记录打开会话也会自动定位并高亮最开始的思考项。
- **模型调用工具区域**：思考过程窗格下方新增工具面板，显示所有工具调用的名称、状态（执行中 / 等待审批 / 已完成 / 失败 / 未完成）、进度条与百分比、耗时、参数与结果/错误摘要；DSH 轮询会实时更新工具调用状态。
- **模型参数与硬件自适应**：启动时探测 CPU 线程、内存与 NVIDIA GPU 显存，按硬件档位自动设置上下文预算、最大输出、温度、top_p、top_k，并写入配置；`F7` 参数面板可逐项手动调整（修改任意项即转为手动模式，`A` 可重新自动检测）。参数实际发送给本地 Strata 与自定义 OpenAI 兼容提供方，历史消息按上下文预算自动裁剪。
- **权限控制（`F9`）**：为模型执行操作设定范围——DSH 权限预设（只读 / 工作区可写 / 完全访问，来自主机 `permissionPresets/catalog`）、审批策略（每次弹窗询问 / 自动批准 / 自动拒绝）、工具类别开关（写入、命令、网络、其他；读取始终允许）与工作区范围（新 DSH 会话 cwd）。权限预设立即应用到当前 DSH 会话，并在每次 DSH 发送/新会话时强制生效；越权工具在审批阶段自动拒绝。本地 Strata 与自定义提供方为纯对话、不执行工具（配置会保存，供 DSH 使用）。
- **需求队列与审批确认（`F10`）**：模型思考或执行操作时仍可继续输入并回车提交，所有需求进入队列，**当前需求完成后自动执行下一条**；输入框上方固定显示带编号的排队区，可查看全文、编辑、上移/下移调整顺序、删除、暂停/恢复或立即执行（`Alt+↑↓`、`Alt+Shift+↑↓`、`Alt+E`、`Alt+D`、`F10`）。在线 DSH 需要工具审批时自动弹出确认菜单：**确认**（允许本次）、**拒绝**，或 **补充要求后重试**（拒绝当前操作并把「原请求 + 补充要求」放到队列最前，当前回合结束后优先执行）；权限不允许或策略为自动拒绝/批准时直接回传决定并提示。
- **侧栏实时系统监控**：Logo 下方常驻显示 CPU 使用率/线程数/温度、GPU 利用率/温度、显存、内存、磁盘占用与硬盘温度，约每秒刷新；GPU 数据来自 `nvidia-smi`，CPU 温度来自 hwmon/thermal_zone，硬盘温度来自 NVMe/drivetemp hwmon，无传感器时显示「—」。
- **历史聊天记录**：`F3` 双栏浏览器——左侧列出本地 Strata、自定义提供方与在线 DSH 会话，右侧预览完整消息；支持 `PgUp/PgDn` 预览滚动、`Enter` 打开、`N` 新建、`R` 刷新。在线 DSH 会话会自动缓存到本地，**离线也能查看缓存历史**；`Ctrl+N` 新建会话。
- **项目地址与项目会话**：每个会话可设置项目地址（`/project [项目路径]`；侧栏显示当前项目，项目地址随会话保存）；`/project` 项目选择器按项目汇总会话数/最近时间，Enter 筛选历史并预览/选择对应项目的会话，S 设为当前会话项目，E 编辑当前项目地址；历史预览显示项目地址，`P` 可切换项目筛选。本地会话新建继承当前项目；在线 DSH 新会话项目地址作为远端工作目录（cwd），已有会话的 cwd 自动同步到项目列表。
- **会话重命名与导出**：`/rename [新名称]` 或弹窗重命名当前会话（DSH 同步远端 `session/rename`，离线时更新本地缓存）；`/save [路径]` 或弹窗把当前聊天保存到用户指定路径，支持 Markdown / JSON / 纯文本、`~` 与相对/绝对路径、目录自动命名，默认 `~/mt-exports`，可选包含思考过程与工具调用摘要，文件以 0600 权限原子写入。
- **用量与余额**：`F8` 查看本会话 token（输入/输出/缓存读写/命中率）、本地缓存历史累计、DSH 远端会话累计；在线模型下查询余额：
  - 在线 DSH：通过 `account/getState`、`account/getProfile`、`account/getBalance` 读取 DSH 主机所登录 DeepSeek 账号的钱包余额、用量链接与充值链接。
  - 在线模型提供方：DeepSeek 官方地址自动查询 `/user/balance`，或使用配置的 `balance_url`。
  - 本地 Strata / 本地提供方不产生在线余额。
- **多种模型后端**：
  - 内置 **本地 Strata**（驱动本机 Strata CLI、运行时与 OpenAI 兼容接口）；
  - 内置 **在线 DSH**（用户名/密码 HTTP Basic Auth + API 令牌，`/connect` 握手、`/api/session/*` Remote 与 `$events` 审批事件流）；
  - `[[providers]]` 自定义 **OpenAI 兼容** 在线模型与本地模型（Ollama、LM Studio、vLLM、llama.cpp 等自动发现）。
  - `F2` 打开「后端与模型提供方」选择器；`F5` 模型选择器（DSH 模型可用 `←→/Tab` 切换思考档位）。
- **类 dsh-tui 的 TUI 体验**：全屏圆角界面、MT Logo、Markdown 子集渲染、流式统计（tokens / tok/s / 耗时 / 缓存命中率）、自动生成标题、命令菜单（`/` 触发、`Tab` 补全）、toast 状态提示、多行输入框与 200 条输入历史。
- **单二进制 + 脚本化 CLI**：Rust 2024 + `ratatui 0.30` + `tokio` + `reqwest (rustls)` + `tokio-tungstenite`；另提供 `mt doctor`、`mt login`、`mt ask`。
- **安全退出**：所有退出快捷键（`Ctrl+Q` / `Ctrl+C` / `Ctrl+D`）已禁用，只能通过命令行输入 `/quit` 退出；模型运行中、待确认审批或队列非空时弹出确认菜单：**停止模型并退出**（本地生成标记为已取消；在线 DSH 请求 `session/cancel` 并最多等待 2 秒）/ **直接退出** / **取消**。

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
mt --version            # mt 0.3.4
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

### 5）权限、队列、历史、参数、监控、重命名导出与用量

- `F9` 权限控制：DSH 权限预设 / 审批策略 / 工具类别开关 / 工作区范围；工具审批时自动弹出确认菜单。
- 模型思考/执行期间直接输入并回车 = 加入队列；`F10` 管理队列（排序、编辑、删除、暂停/恢复）。
- `F3` 历史聊天记录（带预览）；`Ctrl+N` 新建会话；`F7` 模型参数；`F8` 用量与余额（`R` 刷新）。
- 左侧栏 Logo 下方实时显示 CPU / GPU / 显存 / 内存 / 磁盘。
- `/rename [新名称]` 重命名当前会话；`/save [路径]` 导出聊天记录（.md / .json / .txt）。
- `/project [项目路径]` 设置当前会话项目地址；不带参数打开项目选择器，按项目查看/选择会话。

## 界面与交互

- **侧栏**（宽度 ≥112 且高度 ≥24，`Ctrl+B` / `/sidebar` 开关）：MT Logo、**系统监控**（CPU / GPU / 显存 / 内存 / 磁盘实时读数与 CPU/硬盘温度）、当前会话项目地址（高度 ≥34 行时显示）、本地 Strata / 在线 DSH 状态卡片、当前自定义提供方卡片、当前后端的历史会话列表、快捷键提示（F1–F10）。高度不足 40 行时 Logo 自动收缩为单行，监控区始终保留。
- **头部**：后端徽标（本地 Strata / 在线 DSH / 提供方名称）、模型、会话标题；右侧显示滚动指示、生成动画、连接/提供方状态、上下文与速度（Strata）、排队数量、本会话 `Σ … tok` 与 DSH 缓存命中率。
- **对话区（宽屏左右分栏）**：
  - 左栏「执行过程与结果」：用户消息、助手模型/统计、工具调用摘要、Markdown 正文、错误与系统消息；
  - 右栏上半部分「思考过程」：每个思考项一张卡片——思考进行中实时展开；**完成后自动折叠，只显示对应需求**（含时间/模型与「已折叠」标记）；高亮项展开显示思考内容并在整行高亮背景中显示；`Alt+H` 历史对话选择、`Alt+T` 折叠/展开、`Ctrl+O` 隐藏/显示该窗格；
  - 右栏下半部分「模型调用工具」：显示所有工具调用的名称、状态、进度条/百分比、耗时、参数摘要与结果/错误摘要，随思考/执行轮询实时更新；
  - 窄屏自动合并为单栏（合并模式同样自动折叠思考，可用 `Alt+H` / `Alt+T` 展开查看）。
- **排队固定区**：队列非空时出现在输入框上方；显示带编号的需求（最多显示 4 行，随选择滚动）、暂停/自动执行状态与操作提示；当前请求完成后自动执行下一条。
- **输入框**：1–6 行自适应高度、Unicode 安全光标、粘贴规整、显示字数；生成中或队列非空时标题与占位提示会提示「Enter 加入排队」。
- **状态栏**：按键提示、toast（成功/警告/错误）与当前后端/模型。
- **命令菜单**：输入以 `/` 开头时弹出，随输入过滤；`Tab` 补全、`↑↓` 选择、`Enter` 执行。
- **退出方式**：仅命令行输入 `/quit` 可退出（命令菜单选择亦可）。快捷键不再退出应用：模型运行或队列非空/待审批时弹出「退出 MT」确认菜单，默认选项为停止模型并退出；Esc/3 取消会恢复之前的队列状态。
- **项目地址**：当前会话的项目地址显示在侧栏（高度足够时），历史记录右侧预览与项目选择器显示完整项目路径；可随时通过 `/project [路径]` 或项目选择器的 `E` 修改。

### 快捷键

| 按键 | 功能 |
| --- | --- |
| `Enter` | 发送消息；**生成中或队列非空时加入排队**；命令菜单打开时执行选中命令 |
| `Shift+Enter` / `Ctrl+J` / `Alt+Enter` | 插入换行（多行输入） |
| `Tab` | 补全选中的斜杠命令为 `/name ` |
| `↑ / ↓` | 命令菜单打开时选择命令；否则浏览输入历史 |
| `Esc` | 取消当前生成并暂停队列（如有排队）→ 关闭弹层 → 清空输入 |
| `Ctrl+C` | 生成中=取消并暂停队列；有输入=清空；空闲不再退出（仅提示用 /quit） |
| `Ctrl+Q` | 已禁用：不会退出 MT，提示使用 `/quit` |
| `Ctrl+N` | 新建当前后端的会话（请求/队列未完成时会被阻止） |
| `Ctrl+D` | 删除光标处字符；输入为空时也不会退出（仅提示用 /quit） |
| `Ctrl+U / Ctrl+K / Ctrl+W` | 删除到行首 / 删除到行尾 / 删除前一个词 |
| `Ctrl+A / Ctrl+E`、`Home / End` | 逻辑行首 / 行尾 |
| `Ctrl+← / Ctrl+→` | 按词移动光标 |
| `PgUp / PgDn` | 滚动左侧「执行过程与结果」窗格（±10 行；单栏时滚动整个对话） |
| `Ctrl+PgUp / Ctrl+PgDn` | 滚动右侧「思考过程」窗格（±10 行） |
| `Alt+H` | 打开历史对话选择器（同 `/rounds`）：选择需求后定位、展开并高亮其最开始的思考项 |
| `Alt+T` | 折叠/展开当前高亮（或最近完成）的思考过程 |
| `Ctrl+Home / Ctrl+End` | 左侧跳到顶部 / 回到底部自动跟随；`Alt+Home / Alt+End` 操作右侧 |
| `Alt+↑ / Alt+↓` | 队列非空时选择上一个 / 下一个排队需求（固定区高亮） |
| `Alt+Shift+↑ / Alt+Shift+↓` | 上移 / 下移选中的排队需求（调整执行顺序） |
| `Alt+E` / `Alt+D` | 编辑 / 删除选中的排队需求（`Alt+E` 直接打开队列编辑） |
| `Ctrl+P` | 打开命令菜单（等价于输入 `/`） |
| `Ctrl+B` | 显示/隐藏侧栏 |
| `Ctrl+O` | 显示/隐藏右侧思考过程窗格 |
| `Ctrl+L` | 清屏并强制重绘 |
| `F1` 或空输入下的 `?` | 打开帮助弹层 |
| `F2` | 后端与模型提供方选择器（Strata / DSH / 自定义提供方） |
| `F3` | 历史聊天记录（列表 + 预览） |
| `F4` | Strata 本地控制台 |
| `F5` | 模型选择器（DSH 模型 `←→/Tab` 切换思考档位） |
| `F6` | 在线 DSH 连接面板（未登录时打开登录表单） |
| `F7` | 模型参数设置（自动/手动） |
| `F8` | 用量与余额 |
| `F9` / `/permissions` | **权限控制**：DSH 权限预设、审批策略、工具类别与工作区范围 |
| `F10` / `/queue` | **排队请求管理**：查看全文、编辑、排序、删除、暂停/恢复 |

**弹层内按键**

| 弹层 | 按键 |
| --- | --- |
| 帮助 | `↑↓ / j k`、`PgUp / PgDn` 滚动；`Esc` / `F1` / `?` 关闭 |
| 登录 | `Tab / Shift+Tab` 或 `↑↓` 切换字段；`←→ / Home / End / Backspace / Delete` 编辑；`Ctrl+U` 清空；`Enter` 提交；`Esc` 取消 |
| Strata 控制台 | `S` 启动、`X` 停止、`R` 重启、`V` 校验、`P` 刷新、`Esc` 关闭 |
| 历史聊天记录 | `↑↓ / j k` 选择；`PgUp / PgDn` 滚动预览；`Home / End` 预览顶/底；`Enter` 打开/新建；`N` 新建；`P` 打开项目选择器（切换项目筛选）；`R` 刷新；`Esc` 关闭 |
| 历史对话选择 | `↑↓ / j k / PgUp / PgDn / Home / End` 选择；`Enter` 跳转到该需求最开始的思考项（展开高亮）；`Esc` 关闭 |
| 模型选择器 | `↑↓ / j k`、`PgUp / PgDn` 选择；`←→ / h l / Tab` 切换 DSH 思考档位；`Enter` 确认；`Esc` 取消 |
| DSH 面板 | `R` 重连、`L` 登录/切换账号、`O` 退出登录、`S` 刷新会话、`N` 新建会话、`U` 用量余额、`Esc` 关闭 |
| 参数设置 | `↑↓` 选择；`←→` 调整；`PgUp / PgDn` 大步调整；`Home / End` 边界；`A` 自动检测；`Space / Enter` 切换自动；`Esc` 关闭 |
| 权限控制 | `↑↓` 选择；`←→` 切换预设/审批策略或开关工具类别；`Enter / Space` 同上或编辑工作区；`R` 刷新 DSH 权限目录与会话；`Esc` 关闭；编辑工作区时 `Enter` 保存、`Esc` 取消 |
| 排队请求 | `↑↓ / j k` 选择；`K / J` 或 `Shift+↑↓` 上移/下移；`Enter / E` 编辑（`Enter` 保存、`Shift+Enter` 换行、`Esc` 取消编辑）；`D / Delete` 删除；`P` 暂停/恢复；`R` 立即执行下一条；`Esc` 关闭 |
| 审批确认 | 菜单：`↑↓` 选择、`Enter` 确认选择、`1` 允许 / `2` 拒绝 / `3` 补充要求、`Y/N` 快捷、`Esc` 拒绝并关闭；补充输入：`Enter` 提交补充并重试、`Shift+Enter` 换行、`Esc` 返回菜单 |
| 项目会话 | `↑↓ / j k / PgUp / PgDn / Home / End` 选择项目；`Enter` 查看该项目会话（打开按项目筛选的历史记录）；`E` 编辑当前会话项目地址（`Enter` 保存、`Esc` 取消）；`S` 将选中项目设为当前会话项目；`R` 刷新；`Esc` 关闭 |
| 退出确认 | `↑↓` 选择、`Enter` 确认、`1` 停止模型并退出（队列待处理时为清空队列并退出）/ `2` 直接退出 / `3` 或 `Esc` 取消；等待 DSH 取消时请稍候（最多 2 秒） |
| 重命名 | `Enter` 保存、`Esc` 取消；支持光标移动、粘贴与 `Ctrl+U` 清空 |
| 保存聊天记录 | `↑↓ / Tab / Shift+Tab` 切换行；行 0 直接编辑路径（`Enter` 保存、`Ctrl+U` 清空、`Ctrl+S` 也可保存）；行 1/2 `Space / Enter` 切换包含思考过程/工具调用摘要；行 3 `Enter` 保存；`Esc` 取消 |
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
| `/status` | 把当前后端、Strata、DSH、提供方、权限、队列、参数与 token 状态写入当前会话 |
| `/mode [strata\|dsh\|provider:id]` | 不带参数打开后端/提供方选择器；带参数直接切换（请求或队列未完成时禁止切换） |
| `/providers` | 后端与模型提供方选择器（同 `/mode`） |
| `/model` | 选择当前后端的模型（DSH 可切换思考档位） |
| `/params` | 模型参数设置（自动/手动） |
| `/project [项目路径]`（别名 `/projects`） | 不带参数打开项目会话选择器；带路径设置当前会话项目地址（清空请在编辑器中留空保存） |
| `/rounds`（别名 `/dialogues`） | 打开历史对话选择器：跳到对应需求的思考过程并高亮（同 `Alt+H`） |
| `/permissions`（别名 `/perm`） | 权限控制面板（同 `F9`） |
| `/queue` | 排队请求管理（同 `F10`） |
| `/new` | 新建当前后端会话（同 `Ctrl+N`） |
| `/sessions` / `/history` | 历史聊天记录（带预览） |
| `/rename [新名称]` | 不带参数打开重命名弹窗；带名称直接修改当前会话名 |
| `/save [路径]` | 不带参数打开保存弹窗；带路径直接导出当前聊天记录（.md / .json / .txt） |
| `/clear` | 清空当前会话内容；DSH 下开始新会话 |
| `/reasoning` | 显示/隐藏思考过程窗格（写入配置） |
| `/usage` | 用量与余额（同 `F8`） |
| `/sidebar` / `/theme` | 侧栏 / 主题（极光→余烬→单色） |
| `/quit` | **唯一退出方式**：空闲直接退出；模型运行/队列非空/待审批时弹出确认菜单（停止模型并退出 / 直接退出 / 取消） |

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

## 思考过程、历史对话与工具调用

### 思考过程自动折叠
- 右侧「思考过程」按思考项（助手消息）渲染卡片，每张卡片显示对应的**用户需求**（需求文本、时间、模型）与状态标记。
- **进行中**（本地 Strata / 提供方流式生成中）：卡片实时展开显示思考内容，状态为「思考中」。
- **完成后**：自动折叠，只显示对应的需求与「已折叠」标记，不再显示思考正文；窄屏合并视图同样不显示已折叠的思考正文。
- 高亮卡片整行使用面板高亮背景并带 ▶ 标记与「★ 高亮·展开 / ★ 高亮·折叠」状态；普通已展开卡片显示「▾ 已展开」。
- `Alt+T`：折叠/展开当前高亮或最近一个已完成的思考项；思考仍在生成中时会提示稍候（完成后自动折叠）。
- 历史会话中的 DSH 助手消息视为已完成思考，同样默认折叠。

### 历史对话选择与定位（Alt+H / /rounds）
- 在会话窗口按 `Alt+H`（或输入 `/rounds`、`/dialogues`）打开**历史对话选择器**：左侧列出当前会话每轮用户需求、时间、思考项数量与模型；右侧预览需求全文和最开始思考项节选。
- `↑↓ / j k / PgUp / PgDn / Home / End` 选择需求；`Enter` 或直接打开后：
  - 自动展开该需求的全部思考项；
  - 右侧思考窗格自动滚动到该需求**最开始的思考项**卡片顶部；
  - 该思考项整行高亮显示（▶ + 高亮背景 + ★ 高亮·展开），方便查看对应需求的思考过程；
  - 关闭选择器、恢复显示思考窗格（若此前隐藏）；没有思考项的需求会提示「该需求没有思考过程」并留在选择器。
- 从 **F3 历史聊天记录**（或项目选择器筛选后的历史记录）打开历史会话时，加载完成后也会自动展开、滚动并高亮该会话最开始的思考项（DSH 会话在 `DshLoaded` 后执行同样定位）。
- `Esc` 或 `q` 关闭选择器。

### 模型调用工具区域
- 思考过程窗格下方新增「模型调用工具」面板（左右分栏布局中始终显示；窄屏单栏由左侧工具调用摘要显示）。
- 面板列出当前会话所有工具调用，每项两行：
  - 第一行：状态图标/动画 + 工具名称 + 状态 + 进度条/百分比 + 耗时；
  - 第二行：执行过程摘要（运行中显示描述与原始参数；完成后显示参数/结果，失败显示错误摘要；过长自动截断）。
- 状态与进度：`执行中`（65%，spinner + 累计耗时）、`等待审批`（35%，被审批弹窗阻塞时实时显示）、`已完成`/`失败`（100%，✔/✖，显示耗时）；回合已结束但未收到 tool/result 的调用显示 `未完成`（65%）。
- 面板标题显示总数与活动状态（如「模型调用工具 · 1 个 · 1 进行中」/「全部完成」/「N 完成 / M 失败」）；有工具在执行或等待审批时边框高亮并随 tick 动画刷新。
- 数据来源：DSH 的 `assistant/message` 中 `tool-call` 块（`id` 关联）、`tool/call`（callId、名称、原始参数）与 `tool/result`（toolCallId、isError、error.reason、内容摘要）事件解析为 `ToolCallInfo`（`call_id/status/args/output/started_at/finished_at`）；旧缓存或本地模型没有工具调用时显示「暂无工具调用」。
- 说明：DSH 事件不提供细粒度执行百分比，因此进度按阶段估算（等待审批 35%、执行中 65%、完成/失败 100%），耗时取事件时间戳到当前时间。

## 项目地址与项目会话

- **每个会话的项目地址**：会话 JSON 中增加 `project_path` 字段（旧数据缺省为空）。当前会话的项目地址显示在侧栏（窗口高度 ≥34 时，过长路径保留末尾省略）、历史记录右侧预览（完整路径）、项目选择器与 `/status` 输出中。
- **设置方式**：
  - `/project <项目路径>` 直接设置当前会话项目地址（自动去除首尾空白与末尾 `/`）；
  - `/project`（或 `/projects`）打开项目选择器，按 `E` 编辑当前会话项目地址（支持粘贴，留空清除）；
  - 项目选择器中选中某个项目按 `S` 可把该项目设为当前会话项目地址。
- **项目选择器**（`/project`）：列出「全部项目」与所有已知项目路径（来源：本地会话 `project_path` + 在线 DSH 远端会话 `cwd` + 当前会话项目），每行显示会话数、最近时间、当前会话标记与筛选标记；`↑↓` 选择、`Enter` 打开该项目筛选后的历史记录（可预览并 `Enter` 打开对应会话）、`E` 编辑当前项目、`S` 设为当前项目、`R` 刷新、`Esc` 关闭。
- **历史记录按项目查看**：历史记录右侧预览始终显示项目地址；在项目选择器中 `Enter` 进入筛选后的历史记录（标题显示「项目 … · 共 N 条 · P 切换项目」），不显示「新建会话」行；按 `P` 返回项目选择器切换项目。普通 `F3` / `/history` 会清除筛选显示全部会话。
- **新建与继承**：
  - 本地 Strata / 自定义提供方：`Ctrl+N` / `/new` 新建同后端会话时继承当前会话项目地址；`/clear` 清空对话但保留项目地址；切换后端并恢复到已有会话时使用该会话自己的项目地址。
  - 在线 DSH：`/project <路径>` 在还没有活动会话时设置新会话的项目地址，发送首条消息时作为 `session/create` 的 `cwd`（未设置时回退权限工作区 / `dsh.default_cwd`）；`Ctrl+N` 新建 DSH 会话继承当前项目地址。已有远端会话的工作目录由创建时固定，修改项目地址只更新本地项目标记与缓存；刷新会话列表时会把远端 `cwd` 补进项目列表（不覆盖用户设置的非空项目地址）。
- **保存时机**：本地会话设置项目地址后立即写入会话缓存（尚未有消息的新会话在首次保存时写入）；DSH 已有活动会话会同步保存本地缓存标题、项目地址与消息；离线 DSH 缓存同样保留项目地址。

## 权限控制与审批确认

按 `F9`（或 `/permissions`）打开权限面板。权限配置保存在 `config.toml[permissions]`，对所有 DSH 会话生效，并对每次发送强制校验：

| 项目 | 说明 |
| --- | --- |
| DSH 权限预设 | 从主机 `permissionPresets/catalog` 读取（常见 `read-only` 只读、`workspace-write` 工作区可写、`danger-full-access` 完全访问，或部署自定义预设）。切换后立即通过 `commands/execute` 执行 `/permission <preset>` 写入当前 DSH 会话；新会话创建时也会应用；每次发送前若会话权限与配置不一致会强制重新应用，失败则中止本次执行。 |
| 审批策略 | `ask`：每次询问（弹窗确认）；`auto_allow`：自动批准（仍受工具类别限制）；`auto_deny`：自动拒绝。 |
| 工具类别开关 | 写入/修改文件、执行命令、网络访问、其他工具；读取始终允许。审批请求的工具按名称归类，类别被禁止时 MT 直接回传 `rejected`，不弹窗。 |
| 工作区范围 | 新 DSH 会话的工作目录（cwd），例如 `/home/user/project`；留空使用 DSH 服务端默认目录。建议使用绝对路径。 |

**审批弹窗**：在线 DSH 通过独立 API Peer 连接 `/api/remote.mux` 的 `$events` WebSocket 流；主机转发 `approval/request` waterfall 时，MT 显示「需要你的确认」弹窗，列出工具名与类别、会话/Agent、审批原因、调用标识、当前请求与剩余排队数量，并提供三项操作：

1. **确认（允许本次操作）** → 回传 `allowed-once`，工具继续执行（一次性授权）。
2. **拒绝（不允许本次操作）** → 回传 `rejected`，模型收到拒绝后调整方案或结束本轮。
3. **补充要求后重试…** → 打开补充输入框；提交后拒绝当前操作，并把「原请求 + 【补充要求】…」插入队列最前，当前回合结束后自动重试，因此可要求模型改用安全方式完成同一目标。

- 审批结果通过 `$events/result` 回传，必须使用事件流同一 Peer（同一 Cookie）——MT 事件流采用独立 `/connect` 握手并把该 Cookie 安全保存在内存中供回传使用；流断开时待确认项会被取消并在 3 秒后重连。
- 自动批准/自动拒绝/权限范围拒绝都会在状态栏提示，并继续当前回合；如果配置的权限预设无法应用，本次 DSH 回合会失败并暂停队列，避免在错误权限下执行。
- **适用说明**：目前真正执行文件/命令/网络工具的是在线 DSH 及其沙箱；本地 Strata 与自定义模型提供方是纯对话通道，不执行工具，权限配置会保存并展示但只对 DSH 会话生效。`ask_user_question` 等非审批类交互卡片仍需要到 DSH Web 中回答。
- `mt ask --backend dsh` 与会话创建同样使用 `[permissions].workspace` 与 `dsh_preset`；`mt doctor` 会打印当前权限范围与开关。

## 需求队列（排队执行）

- **自动排队**：当模型正在思考/执行（本地流式生成或 DSH 回合运行中）或队列尚未清空时，在输入框回车提交的需求不会打断当前请求，而是追加到队列尾部；当前需求完成（成功、失败或被拒绝）后自动执行下一条。
- **固定显示区**：队列非空时，输入框上方固定出现「排队请求」区域，按顺序显示编号 `1. 2. …`、选中标记与内容摘要（最多 4 行，随选择滚动）；标题显示总数与状态（自动执行中/已暂停）。
- **调整顺序 / 删除 / 查看编辑**：
  - 主界面：`Alt+↑/↓` 选择排队项，`Alt+Shift+↑/↓` 上移/下移，`Alt+E` 编辑，`Alt+D` 删除，`F10` 打开队列管理。
  - 队列管理弹层（`F10` / `/queue`）：左侧编号列表 + 右侧全文详情；`↑↓` 选择、`K / J`（或 `Shift+↑↓`）调整顺序、`Enter / E` 编辑（支持多行与粘贴）、`D / Delete` 删除、`P` 暂停/恢复、`R` 立即执行下一条。
- **取消与暂停**：手动按 `Esc` / `Ctrl+C` 取消当前请求时，队列会暂停（避免误跑后续需求）；在 `F10` 中按 `P` 或 `R` 恢复。未取消时，当前需求出错或审批被拒绝不会阻止下一条执行；权限预设应用失败属于例外，会自动暂停队列等待排查。
- **上下文保护**：队列未清空或请求正在执行时，切换后端、新建/打开历史会话、退出 DSH 登录会被阻止并提示先完成或清空队列；队列项记录提交时的后端，避免串后端。新建会话失败不会丢失当前队列。
- 队列状态仅保存在当前 MT 进程内，不跨重启持久化（已知限制）。
- 本地 Strata / 自定义提供方为纯对话模型，没有工具审批步骤，因此会直接流式回答并自动进入下一条；在线 DSH 在遇到工具审批时暂停当前回合等待用户选择，处理完毕后继续并自动运行下一条。

## 系统监控侧栏

- 位于左侧栏 Logo 下方，约每秒刷新一次（后台异步任务，不阻塞界面输入）：
  - **CPU**：总使用率、逻辑线程数与温度（使用率来自 Linux `/proc/stat` 两次采样差分；温度来自 hwmon 的 coretemp/k10temp/zenpower/cpu_thermal 等，或 thermal_zone 的 x86_pkg_temp/cpu/soc/acpitz 回退）；
  - **GPU**：利用率与温度（`nvidia-smi --query-gpu=utilization.gpu,temperature.gpu,...`）；未检测到或命令失败时显示「未检测」；
  - **显存**：已用/总显存（同样来自 `nvidia-smi`，硬件探测的显存总量会作为回退）；
  - **内存**：使用率与已用/总量（`/proc/meminfo` 的 MemAvailable）；
  - **磁盘**：使用量/总量（`statvfs`，默认主目录所在文件系统）与**硬盘温度**（取所有 NVMe Composite / drivetemp 等磁盘传感器中的最高温度；无传感器时显示「—」）。
- 温度直接追加在 CPU 与磁盘行右侧：如 `CPU  ██░░░░░░ 11% 22核 53°`、`磁盘 ██░░░░░░ 273G/952G 39°`；数字右侧固定对齐，温度 ≥70°C 显示琥珀色、≥85°C 显示红色，无传感器显示 `—`。
- 使用率条按阈值变色（<60% 绿色、60–85% 琥珀色、≥85% 红色）；无数据时显示占位符。
- 窗口高度不足 40 行时 Logo 收缩为单行，监控区仍保留；`Ctrl+B` 可隐藏/显示整个侧栏。
- 该监控是纯本地只读采样（`/sys/class/hwmon`、`/sys/class/thermal`、`/proc`、`statvfs`、`nvidia-smi`），不联网、不产生费用；非 NVIDIA GPU 暂只显示「未检测」。

## 重命名与保存聊天记录

### 重命名当前会话

- `/rename 新名称` 直接修改；`/rename` 不带参数时弹出输入框（预填当前标题，最多 80 字，支持粘贴/编辑）。也可在命令菜单里选择 `/rename`。
- 本地 Strata / 自定义提供方会话：立即更新内存标题并写入本地会话文件，侧栏与 `F3` 历史列表同步更新。
- 在线 DSH 会话：调用 `session/rename` 同步远端标题，成功后刷新会话列表；失败会恢复原标题并提示。离线缓存会话可只改本地缓存标题（会注明未同步远端）。
- 没有内容的全新会话或尚未创建的 DSH 会话会提示先发送消息。

### 保存任意聊天内容到本地

- `/save 路径` 直接保存；`/save` 不带参数时弹出保存面板，可编辑保存路径、切换「包含思考过程」「包含工具调用摘要」，移动光标后按 `Enter` 或 `Ctrl+S` 保存。保存成功后在状态栏提示实际文件路径。
- **路径规则**：支持 `~`、相对路径（相对当前工作目录）与绝对路径；指向已有目录或以 `/` 结尾时自动生成 `<会话标题>-<时间戳>.md`；没有扩展名时自动补 `.md`；路径可含空格。
- **格式**（按扩展名）：
  - `.md` / 其它：Markdown（标题、后端、模型、会话 ID、导出时间、逐轮用户/助手/系统消息、统计、可选思考过程引用块与工具调用摘要、错误）；
  - `.json`：结构化 JSON（含元数据与完整 `Message` 数组：内容、reasoning、tool_calls、error、model、stats、created_at）；
  - `.txt` / `.text`：纯文本对话。
- **默认位置**：`~/mt-exports/<标题>-<YYYYMMDD-HHMMSS>.md`；文件以 `0600` 权限原子写入，父目录自动创建。
- 本地/提供方会话直接导出完整本地消息；在线 DSH 会先从远端拉取最多 200 条消息再导出（失败时回退到当前缓存消息）。保存面板只包含当前会话的可见内容，不含未完成的 pending 消息。
- 注意：导出的 Markdown/JSON/TXT 可能包含模型思考过程、工具调用摘要与代码，请按敏感的本地文件保管。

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

文件权限：配置、DSH 凭据、会话、输入历史与聊天导出文件均以 0600 原子写入；凭据文件 `~/.config/mt/dsh_account.toml`。

## 命令行模式

```text
mt                       启动 TUI
mt doctor                环境诊断：Strata、DSH（含账号余额）、硬件与参数、权限设置、模型提供方、本地会话
mt login --url URL [--username U] [--password P] [--token T]
                         非交互式登录在线 DSH；验证成功后保存凭据（0600）
mt ask [--backend strata|dsh|provider:<id>] [--model M] [--session SID] "问题..."
                         单次提问并打印回复
```

- `mt ask` 本地 Strata / 提供方：按当前配置参数（`auto = true` 时先做一次硬件探测并采用推荐值）流式输出正文。
- `mt ask --backend dsh`：按配置或 `--model provider/model[@effort]` 选择模型；`--session SID` 继续已有会话；打印本轮最后一条用户消息之后的助手文本与 `DSH 会话：<id>`；新会话使用 `[permissions].workspace` 作为 cwd 并应用 `dsh_preset`（失败时中止）。
- `mt doctor` 在保存了 DSH 凭据时还会读取 DSH 账号资料与钱包余额（只输出掩码/规整后的金额），并列出权限范围、自动发现的提供方与会话。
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
│   ├── app.rs                 状态、启动/关闭、后台任务派发、命令与弹层入口
│   ├── app/keys.rs            全局键、编辑框、队列快捷键与 17 个弹层按键
│   ├── app/events.rs          后台事件处理（本地流/DSH/审批/导出/监控）
│   ├── app/queue.rs           排队、自动续跑、编辑/排序/删除、DSH 审批弹窗逻辑
│   ├── app/perm.rs            权限弹层（预设、审批策略、工具类别、工作区）
│   ├── app/session_ops.rs     会话重命名与聊天记录导出
│   ├── app/project.rs         会话项目地址、项目分组与项目筛选会话
│   ├── app/thinking.rs        思考折叠、历史对话定位高亮
│   ├── permissions.rs         工具类别分类、权限预设展示与范围判断
│   ├── dsh_stream.rs          $events WebSocket 客户端、转发事件与审批请求解析
│   ├── sysmon.rs              CPU/GPU/显存/内存/磁盘与温度实时采样
│   ├── export.rs              Markdown / JSON / TXT 导出与路径解析
│   ├── hardware.rs            硬件探测与参数推荐
│   ├── providers.rs           提供方探测、模型合并与余额查询
│   ├── input.rs  theme.rs  config.rs  session.rs  model.rs  util.rs
│   ├── strata.rs  openai.rs  dsh.rs
│   └── ui/ (mod.rs, overlays.rs)   分栏主界面、监控侧栏、排队固定区 + 17 个弹层
└── tests/integration.rs
```

- **事件循环**：终端 `EventStream` + 后台任务 `mpsc` 通道 + 120ms tick；渲染与输入处理在同一 `tokio::select!` 循环中完成；任务通过序号与 `session_id` 丢弃过期事件。
- **弹层**：帮助、登录、Strata 控制台、历史聊天记录、历史对话选择、项目会话、模型选择、DSH 面板、模型参数、权限控制、排队请求、审批确认、退出确认、重命名、保存聊天记录、用量与余额、后端与提供方选择（共 17 个）。
- 详见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) 与 [docs/DSH-PROTOCOL.md](docs/DSH-PROTOCOL.md)。

## 测试与验证

```bash
cargo test
cargo clippy --all-targets -- -D warnings
```

- **82 个单元测试**：Unicode 折行/截断、标题清理、金额与 token 格式、输入编辑器与历史、配置/凭据权限与脱敏、多后端键解析、模型参数裁剪、硬件档位与显存合并、SSE 解析/跨分片 UTF-8/请求体参数、DSH 信封/事件/用量/钱包/目录/权限目录/会话权限投影解析、提供方探测与余额解析、工具分类与权限判断、系统监控解析（CPU 差分、meminfo、nvidia-smi CSV、磁盘格式化、CPU/硬盘温度解析与选择）、聊天导出（Markdown/JSON/纯文本、路径解析、0600 权限）、$events WebSocket 帧解析、队列管理/暂停/自动续跑、审批弹窗/补充要求/自动策略、权限弹层持久化、会话重命名、退出确认（快捷键禁用/空闲 /quit/运行中确认/停止模型/直接退出/取消）、项目地址设置/会话继承/项目分组与筛选、DSH 工具调用事件（状态/参数/输出/耗时）解析、思考历史对话折叠/定位高亮/重置、App 调参/多提供方会话隔离/历史条目/命令菜单等。
- **8 个集成测试**（`tests/integration.rs`，进程内 HTTP Mock）：
  - 本地 SSE 流式对话（含参数透传）+ `/v1/models`/`/v1/status` 探测 + API key 错误提示；
  - DSH Basic Auth 握手 + 模型目录/会话列表 + 错误令牌/密码；
  - DSH 回合轮询、prompt 参数校验与 cancel；
  - DSH 账号资料与钱包余额（含未登录状态）；
  - 自定义提供方模型探测、DeepSeek 余额解析、错误 key / 缺少 key / 本地提供方余额不可用；
  - 通用提供方在拒绝 `stream_options` 时自动重试；
  - 转发事件结果 `$events/result` 使用事件流 Cookie 经 `/api/$events/result` 回传（校验 Cookie 与 args 形状）；
  - 假 `strata` CLI 的发现、启停/校验与失败摘要。
- **静态检查**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 全绿。
- **实时联调（开发时已执行）**：使用 `scripts/demo-mock.py` 与 `strata serve --engine mock` 验证本地对话、分栏、参数自动/手动、用量、历史、系统监控、保存/重命名、排队与 `Alt` 快捷键；使用本机 `dsh web`（模型指向 Mock 及可控工具调用 Mock）验证 DSH 登录、对话、权限目录与 `/permission` 预设切换、审批弹窗（确认/拒绝/补充要求）、工具类别自动拒绝、自动批准策略、队列与审批叠加、`$events` 事件流与 `$events/result` 回传、DSH 重命名/导出、token 与账号钱包余额、历史缓存与离线查看；使用自定义 online/local 提供方验证 F2/F5/F8 与 `mt ask --backend provider:…`；用 tmux 抓屏核对所有弹层与 120×30 小窗口布局。

## 隐私与安全

- **本地优先**：默认后端为本地 Strata；只有主动切换或配置在线提供方 / DSH 后才会访问远端。无遥测。
- **凭据**：`dsh_account.toml` 权限 0600；界面、doctor、`Debug` 均脱敏；提供方 API key 支持环境变量（`api_key_env`）；`ProviderConfig` 的 `Debug` 已脱敏。
- **HTTPS 与重定向**：远程地址建议 HTTPS（登录弹层对非本机明文 HTTP 给出警告）；DSH 客户端禁用自动重定向，避免令牌/Cookie 被带往意外位置。
- **余额与账号接口**：仅在打开 `F8`（或 DSH 面板按 U、`mt doctor` 的 DSH 段）时查询 DSH 账号资料/余额；由 DSH 主机向 DeepSeek Platform 发起请求。
- **明文凭据说明**：DSH 密码/令牌为自动重连明文保存在 0600 文件中（未接 keyring）；共享主机请使用 `/logout` 清除。
- **审批事件流**：DSH `$events` WebSocket 使用独立 `/connect?interactions=answer` 握手获得的 Cookie，仅保存在内存中，供同 Peer 的 `$events/result` 回传审批结果；断开连接时清除待确认项。未知 waterfall 只回传 `next` 委托其它 answerer。
- **导出与重命名**：`/save` 导出的聊天文件默认权限 0600，可能包含思考过程、工具调用与代码，请自行妥善保管；`/rename` 只修改当前会话标题。
- **权限边界**：MT 的权限面板约束 DSH 主机返回的审批请求（预设/策略/类别/工作区）；DSH 主机沙箱本身仍是最终执行边界，宿主机或部署方的策略变更可能影响实际生效范围。本地 Strata / 自定义提供方不执行工具。

## 已知限制与后续计划

- DSH 回合使用 HTTP 轮询（步骤级更新，非逐 token），事件拉取最多最近 32 条（载入会话 40 条，导出最多 200 条）；超长历史预览/显示会被截断。
- 审批弹窗依赖 `/api/remote.mux` 的 WebSocket 升级：若反向代理禁用了 WebSocket/`Upgrade`，审批请求无法到达 MT，需要在 DSH Web 中处理；`ask_user_question` 等问卷卡片仍由 DSH Web 处理；不支持图片/文件附件上传，DSH 原生账号 OAuth 登录仍走 DSH Web。
- 权限设置目前只约束在线 DSH 的工具审批；本地 Strata 与自定义提供方是纯对话通道，不执行文件/命令/网络工具，权限配置仅保存备用。
- 需求队列仅存在于当前 TUI 进程内，不跨重启持久化；队列未清空或请求运行中会阻止切换后端/新建/打开历史会话/退出登录；手动取消当前请求会暂停队列，需要 `F10` 恢复。审批弹窗打开期间焦点在菜单上，不能同时输入排队需求。
- 审批的“补充要求后重试”策略会先拒绝当前工具操作并等待当前回合自然结束，再自动执行包含补充要求的合并请求；若模型拒绝后仍持续请求审批或长时间不结束，可按 Esc 取消当前回合（队列会暂停）后再恢复。
- 审批回传结果失败（例如事件流刚好断开）时当前弹窗已关闭，需要重新发送需求或等待 DSH 取消；MT 会在状态栏提示错误。
- 系统监控仅采集 NVIDIA GPU（`nvidia-smi`）；AMD/Intel GPU 显示「未检测」。磁盘只显示主目录所在文件系统，不列出多磁盘/挂载点；硬盘温度取所有 NVMe/drivetemp 传感器中的最高值，不区分具体盘符；CPU/硬盘温度依赖系统 hwmon/thermal_zone 暴露的传感器（部分虚拟机/容器或未加载驱动的机器可能无读数，此时显示「—」）。采样约每秒一次，首次 CPU 读数需要一次差分（显示占位）。
- DSH 协议适配基于 `0.2.2-rc.5`；DSH 升级后需复验（权限目录、`$events`、`commands/execute` 等）。DSH 权限预设切换依赖主机提供的预设名称（如 `read-only` / `workspace-write` / `danger-full-access`）。
- 自定义提供方仅支持 OpenAI 兼容的 `/v1/chat/completions`（SSE）与 `/v1/models`；非 OpenAI 协议需经网关转换。
- 参数中的温度/top_p 等为全局共享（不按模型分别保存）；DSH 采样参数由服务端决定；辅助模型生成会话标题的请求也可能计入提供方用量。
- 导出格式：DSH 在线导出最多拉取 200 条消息，超出部分不包含；导出的 JSON/MD 不做加密；`/rename` 对离线 DSH 缓存仅改本地标题，重新连接远端后可能被远端标题覆盖。
- 工具调用面板：仅展示 DSH 工具调用；本地 Strata / 自定义提供方目前不产生工具调用事件，显示「暂无工具调用」；DSH 事件不提供实时百分比，进度按审批/执行/完成阶段估算，具体耗时依赖事件时间戳。窄屏单栏布局不显示独立工具面板。
- 思考过程：DSH 为步骤级事件，助手消息到达时思考已完成并折叠；本地流式生成期间实时展开，完成事件到达后自动折叠。
- 项目地址：DSH 已有远端会话的工作目录在创建时固定，MT 中修改仅作本地标记/缓存，不会改变远端 cwd；离线时项目列表仅包含本地缓存会话（远端未缓存会话需连接后才会出现）；项目路径为字符串精确匹配，不做真实路径/软链接归一化（仅去掉末尾 /）。
- 退出只能通过 `/quit` 命令；快捷键（Ctrl+Q / Ctrl+C / Ctrl+D）不会退出。停止在线 DSH 模型并退出时最多等待 2 秒 session/cancel 结果，超时也会退出；直接退出不会取消远端 DSH 回合。
- 不提供鼠标操作（保留终端原生选择复制）；无系统 keyring（DSH 凭据为 0600 明文）。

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

调试提示：用 `MT_CONFIG_DIR`/`MT_DATA_DIR` 指向临时目录即可隔离试验；`mt doctor` 汇总硬件、参数、权限、Strata、DSH（含余额）、提供方与会话。

## 许可

MIT License。详见 [LICENSE](LICENSE)。

MT (AI-TUI) 是独立的第三方客户端，与 DeepSeek Harness（DSH）及 Strata 项目无官方隶属关系；相关名称归各自权利人所有。
