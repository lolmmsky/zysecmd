# zysecmd：类 Warp 终端 —— 初版方案（Spec）

> 状态：已定稿 v1.0（2026-12-30）
> 范围：初版（v1）只做 Windows，前端采用 Svelte 5，默认 shell 为 `cmd.exe`（`pwsh 7` 等可选），`Ctrl+R` 默认由 zysecmd 接管，会话恢复只恢复布局与目录（不恢复屏幕输出），不集成 AI。
> 实现计划：[2026-12-30-zysecmd-v1.md](file:///l:/aisoft/rustcmd/docs/superpowers/plans/2026-12-30-zysecmd-v1.md)

---

## 1. 目标与边界

### 1.1 v1 要做到的三件事

| 需求 | v1 的落地方式 |
| :--- | :--- |
| **多窗口** | 三层：多个系统窗口 → 每个窗口多标签页 → 每个标签页可任意左右/上下分屏 |
| **简便** | 开箱即用：默认启动 `cmd.exe`，自动识别本机其他 shell（`pwsh 7`、Windows PowerShell、Git Bash、WSL），零配置可用；常用操作全有快捷键，也都能从命令面板搜到 |
| **记住我的常用** | 命令历史按"使用频率 + 最近使用"排序（frecency），常用目录可快速跳转，收藏命令（支持参数），重开软件时恢复上次的窗口/标签/分屏布局和各自所在目录 |

### 1.2 从 Warp 吸收的优点（去掉 AI 和账号/云同步）

| Warp 特性 | v1 | 说明 |
| :--- | :---: | :--- |
| Blocks（命令与输出成块） | ✅ 轻量版 | 每条命令有边界标记；支持退出码的 shell 失败命令左侧红条；`Ctrl+↑/↓` 在命令之间跳；一键复制上一条命令的输出 |
| 命令面板 `Ctrl+Shift+P` | ✅ | 所有动作、收藏命令、启动配置、切换 shell 都能搜 |
| 历史搜索 `Ctrl+R` | ✅ | 默认接管；模糊匹配，按 frecency 排序，同目录加权；设置里可关 |
| Workflows（带参数的收藏命令） | ✅ | 例：`git checkout -b {{branch:feat/demo}}`，选中后弹出参数填写框 |
| Launch Configurations（启动配置） | ✅ | 把一套窗口/标签/分屏/目录/启动命令存成模板，一键打开 |
| 会话恢复 | ✅ | 恢复布局 + profile + 目录，不恢复进程，也不恢复屏幕输出内容 |
| 长命令完成通知 | ✅ | 后台标签里超过 N 秒的命令结束时，系统通知 + 标签打点 |
| 路径/URL 可点击 | ✅ | `Ctrl+单击` 安全打开 |
| 主题 | ✅ | 内置深/浅色多套，支持导入 Windows Terminal / iTerm 配色 |
| 品牌图标 | ✅ | 定制 `zysecmd` 矢量图标并生成 Tauri 全套 Windows 图标（`.ico` / 多尺寸 `.png`） |
| 灰色自动补全提示（类 fish） | ⏳ v2 | 依赖可靠拿到"当前输入行" |
| IDE 式输入编辑器 | ⏳ v2 | 工作量大，放到 v2 做可选"输入框模式" |
| 固定命令头（sticky header） | ⏳ v2 | |
| Warp Drive 云同步 / 团队共享 | ❌ | 不做；配置为本地文件 |
| AI 相关 | ❌ | 按要求不做 |

### 1.3 非目标（v1 明确不做）

- 不自研终端渲染引擎（使用 xterm.js）
- 不恢复上次关闭前的屏幕输出内容
- 不做 SSH 管理器、不做插件系统
- 不做 macOS/Linux 打包（代码保持跨平台，v1 只验证 Windows 10 1809+ / Windows 11）

---

## 2. 技术选型

### 2.1 路线

采用 **Rust + Tauri 2 + Svelte 5 + xterm.js 5**：
- **Rust 后端**：单进程管理所有窗口的 PTY、OSC 解析、Shell 集成脚本、SQLite 存储、模糊搜索、配置热重载。
- **前端 WebView**：Svelte 5 负责标签栏、分屏树、命令面板、历史搜索、收藏、目录跳转和设置界面；xterm.js 负责终端渲染与 IME。
- 以后若迁移到纯 Rust GPU 渲染（`wgpu`），Rust 后端可整体复用。

### 2.2 依赖清单

**Rust（`src-tauri`）**

| crate | 用途 |
| :--- | :--- |
| `tauri` 2.x | 窗口、IPC、打包 |
| `tauri-plugin-window-state` | 记住窗口位置/大小 |
| `tauri-plugin-notification` | 长命令完成通知 |
| `tauri-plugin-single-instance` | 二次启动时在已有进程里开新窗口 |
| `portable-pty` | 跨平台 PTY（Windows 下走 ConPTY） |
| `rusqlite`（feature `bundled`） | 历史、收藏、目录、会话存储 |
| `nucleo-matcher` | 模糊匹配 |
| `serde` / `serde_json` / `toml` | 配置与 IPC 序列化 |
| `directories` | 定位 `%APPDATA%\zysecmd` |
| `notify` | `config.toml` 热重载 |
| `regex`、`base64`、`uuid`、`parking_lot`、`thiserror`、`tracing`、`tracing-subscriber`、`tracing-appender`、`open` | 常规工具与隐私正则/日志/外链打开 |

**前端（`src`）**

| 包 | 用途 |
| :--- | :--- |
| Vite + TypeScript + **Svelte 5** | 构建与界面 |
| `@xterm/xterm` 5.x | 终端渲染 |
| `@xterm/addon-webgl` | GPU 渲染（WebGL 上下文受限/隐藏标签时回退 canvas/DOM 并释放） |
| `@xterm/addon-fit` | 自适应尺寸 |
| `@xterm/addon-unicode11` | 中文/emoji 宽度 |
| `@xterm/addon-web-links` | URL 可点击 |
| `@xterm/addon-search` | `Ctrl+F` 输出内搜索 |
| `vitest`（dev） | 前端纯逻辑单元测试 |

**本机环境（2026-12-30 实测）**：Rust `1.89.0`、Node `v22.15.1`、`cmd.exe`、`pwsh.exe`（`C:\Program Files\PowerShell\7\pwsh.exe`）、`powershell.exe`、Git Bash（`D:\Program Files\Git\usr\bin\bash.exe`）、`wsl.exe` 均已存在；`tauri-cli` 尚未安装（任务 1 安装 `tauri-cli ^2`）。

---

## 3. 总体架构

```mermaid
flowchart LR
    subgraph FE["前端 WebView（每个系统窗口一份）"]
        L["布局树<br/>标签 / 分屏"]
        X["xterm.js 实例<br/>每个 pane 一个"]
        P["命令面板 / 历史搜索 /<br/>收藏 / 目录 / 设置"]
    end

    subgraph BE["Rust 后端（单进程）"]
        PM["PtyManager<br/>会话表"]
        SC["OSC 扫描器<br/>解析 Shell 集成标记"]
        HS["HistoryStore<br/>frecency 计算"]
        SS["SessionStore<br/>布局持久化"]
        CF["Config<br/>config.toml 热重载"]
        DB[("SQLite<br/>data.db")]
    end

    SH["shell 进程<br/>cmd（默认）/ pwsh / bash / wsl"]

    X -- "invoke: pty_write / pty_resize" --> PM
    PM -- "ConPTY" --> SH
    SH -- "输出字节流" --> SC
    SC -- "Channel: 原始字节（8ms/64KB 批量）" --> X
    SC -- "event: 命令边界/目录/prompt-ready" --> L
    SC --> HS
    X -. "cmd Enter 捕获（仅 PromptReady）" .-> HS
    HS --> DB
    SS --> DB
    P -- "invoke: history_search 等" --> HS
    L -- "invoke: layout_save" --> SS
```

### 3.1 关键数据流

1. **输出**：每个 PTY 一个读线程 → 经 OSC 扫描器（只识别、不删改字节）→ 按 **8 ms 或 64 KB** 先到者批量 → 通过 `tauri::ipc::Channel<Vec<u8>>` 推给对应 pane。
2. **输入**：xterm `onData` → `invoke("pty_write", { paneId, data })`。
3. **尺寸**：pane 尺寸变化 → fit addon 计算行列 → 50 ms 防抖 → `invoke("pty_resize", { paneId, cols, rows })`。
4. **Shell 事件**：扫描器识别到命令边界、退出码、当前目录 → 更新 SQLite + 通过 `emit_to(window_label, ...)` 发给所属窗口。

---

## 4. 多窗口 / 标签 / 分屏设计

### 4.1 布局模型

```text
App
└─ Window[]                 系统窗口，各自一个 WebView
   └─ Tab[]                 标签页
      └─ PaneNode           二叉分屏树
         ├─ Split { id, dir: 'h' | 'v', ratio: 0.15~0.85, a: PaneNode, b: PaneNode }
         └─ Leaf  { id, paneId, profile, cwd, title }
```

- 分屏用二叉树，拖拽分隔条只改 `ratio`（钳制在 `0.15..=0.85`）。
- 关闭 Leaf 时兄弟节点上提替代父 Split；关闭最后一个 pane 时关闭该标签；关闭最后一个标签时关闭该窗口。
- 布局快照只存 `profile`、`cwd`、`title`、树结构（不存 `paneId` 和屏幕内容）。

### 4.2 默认快捷键（全部可在 `config.toml` 覆盖）

| 动作 ID | 默认快捷键 | 说明 |
| :--- | :--- | :--- |
| `new_tab` | `Ctrl+Shift+T` | 新建标签（默认 profile） |
| `new_window` | `Ctrl+Shift+N` | 新建系统窗口 |
| `close_pane` | `Ctrl+Shift+W` | 关闭当前 pane |
| `split_right` | `Ctrl+Shift+D` | 左右分屏 |
| `split_down` | `Ctrl+Shift+E` | 上下分屏 |
| `focus_left/right/up/down` | `Alt+方向键` | 在分屏间移动焦点 |
| `resize_left/right/up/down` | `Ctrl+Alt+方向键` | 调整当前所在 Split 比例（±0.05） |
| `toggle_zoom` | `Ctrl+Shift+Enter` | 当前 pane 最大化/还原 |
| `next_tab` / `prev_tab` | `Ctrl+Tab` / `Ctrl+Shift+Tab` | 切换标签 |
| `tab_1..9` | `Ctrl+1..9` | 跳到第 N 个标签 |
| `command_palette` | `Ctrl+Shift+P` | 命令面板 |
| `history_search` | `Ctrl+R` | 全局历史搜索（默认接管，可关闭） |
| `favorites` | `Ctrl+Shift+R` | 收藏 / Workflows |
| `dir_jump` | `Ctrl+Shift+G` | 常用目录跳转 |
| `prev_block` / `next_block` | `Ctrl+↑` / `Ctrl+↓` | 上一条/下一条命令 |
| `copy_or_copy_block` | `Ctrl+Shift+C` | 有选区复制选区；无选区复制上一条命令输出 |
| `paste` | `Ctrl+Shift+V` | 粘贴 |
| `find` | `Ctrl+F` | 当前 pane 输出内搜索 |
| `open_settings` | `Ctrl+,` | 打开设置 |

### 4.3 界面草图

```text
┌──────────────────────────────────────────────────────────────┐
│ [cmd ~/proj ●] [pwsh D:\ ] [bash ~ ]  +                ─ □ × │  ← 标签栏，●=后台命令已完成
├─────────────────────────────┬────────────────────────────────┤
│ ▍L:\aisoft\rustcmd> dir     │ ▍PS> cargo test                │
│ ▍  docs   src   src-tauri   │ ▍  test result: ok.      ✓ 0.8s│
│ ▍                           │ ▌PS> cargo check         ✗ 101 │  ← 支持退出码时红条+退出码
│ L:\aisoft\rustcmd> _        │ PS> _                          │
├─────────────────────────────┴────────────────────────────────┤
│ L:\aisoft\rustcmd   cmd   zysecmd                            │  ← 可选状态栏
└──────────────────────────────────────────────────────────────┘
```

---

## 5. Shell 集成

### 5.1 使用的 OSC 序列

| 序列 | 含义 |
| :--- | :--- |
| `OSC 133;A ST` | 提示符开始 |
| `OSC 133;B ST` | 提示符结束，进入 `PromptReady` 状态 |
| `OSC 133;C ST` | 命令开始执行 |
| `OSC 133;D;<exit> ST` | 命令结束，带退出码 |
| `OSC 7;file://<host>/<path> ST` | 当前目录（兼容 Windows `\` 与 `%XX` URL 编码） |
| `OSC 6973;cmd;<base64> ST` | 完整命令行（UTF-8 base64） |

ST 同时兼容 `BEL`（`\x07`）与 `ESC \`（`\x1b\\`）。原始字节原样透传给 xterm.js。

### 5.2 各 shell 支持程度

| Shell | 注入方式 | 命令文本 | 退出码 | 目录 | 说明 |
| :--- | :--- | :--- | :---: | :---: | :--- |
| **cmd.exe（默认）** | 通过环境变量设置 `PROMPT=$E]133;A$E\$E]7;file:///$P$E\$P$G$E]133;B$E\`（不改用户环境、不用 `/k`） | 尽力而为：仅在 `PromptReady` 且用户按 Enter 时，读取 xterm 当前逻辑行中 `133;B` 光标列之后的文本，上报 `history_record_best_effort`（可正确捕获 `↑` 回溯、`Tab` 补全与中文 IME；命令运行中的交互输入如密码不记录） | ❌（`NULL`） | ✅ | 收到 Enter 时前端标记/后端记录命令开始，下次 `133;A` 到达时结束并计算耗时，因此 Blocks、跳转、复制输出和长命令通知在 `cmd.exe` 下同样可用 |
| PowerShell 7 / Windows PowerShell | `-NoExit -Command ". '<zysecmd.ps1>'"`（路径单引号转义为 `''`），包装原有 `prompt` 与 PSReadLine `AddToHistoryHandler` | ✅ 准确 | ✅ | ✅ | 可选主力 |
| Git Bash / WSL bash | `--rcfile <zysecmd.bash>` 先 source 用户 `~/.bashrc`，再挂 `PROMPT_COMMAND` 与 `DEBUG` trap | ✅ 准确 | ✅ | ✅ | WSL 内经 `bash -c` 或复制脚本到可访问路径 |

集成脚本通过 `include_str!` 内嵌进二进制，启动时释放到 `%APPDATA%\zysecmd\shell-integration\`（版本一致时跳过写入），**便携版只需单个 `zysecmd.exe`**。不修改用户的 `$PROFILE` / `.bashrc`。

---

## 6. 品牌图标设计

- **风格**：克制、几何、现代终端感，与 Warp 的简洁风格协调，无 AI 星光元素。
- **元素**：
  - 底板：深曜石渐变圆角方形（`#0F172A` → `#1E293B`），微弱内描边 `#334155`。
  - 主符号：青蓝渐变（`#2DD4BF` → `#38BDF8`）锐利命令行提示符 `>` 与右侧简洁水平光标块 `_`（隐喻 "command + block"）。
  - 细节：左下或顶部微弱的两条块级竖条纹暗示多窗格/分屏（低对比度，缩小到 16×16 依然清晰可辨）。
- **产物**：
  - 源图：`src-tauri/icons/app-icon.svg`
  - 高清位图：`src-tauri/icons/app-icon.png`（1024×1024）
  - 通过 `cargo tauri icon` 生成全套 Tauri 图标（`icon.ico`、`icon.png`、`32x32.png`、`128x128.png`、`128x128@2x.png` 等）并用于窗口图标、任务栏与 NSIS 安装包。

---

## 7. 数据与配置

### 7.1 存储位置

```text
%APPDATA%\zysecmd\
├─ config.toml
├─ data.db
├─ shell-integration\
│  ├─ zysecmd.ps1
│  └─ zysecmd.bash
└─ logs\                 # 保留 7 天
```

### 7.2 SQLite 表结构

```sql
CREATE TABLE command_runs (
  id          INTEGER PRIMARY KEY,
  command     TEXT    NOT NULL,
  cwd         TEXT,
  shell       TEXT    NOT NULL,
  exit_code   INTEGER,
  started_at  INTEGER NOT NULL,
  duration_ms INTEGER
);
CREATE INDEX idx_runs_started ON command_runs(started_at);

CREATE TABLE commands (
  command     TEXT    PRIMARY KEY,
  run_count   INTEGER NOT NULL,
  fail_count  INTEGER NOT NULL,
  last_used   INTEGER NOT NULL,
  last_cwd    TEXT
);

CREATE TABLE dirs (
  path        TEXT    PRIMARY KEY,
  visit_count INTEGER NOT NULL,
  last_visit  INTEGER NOT NULL
);

CREATE TABLE favorites (
  id          INTEGER PRIMARY KEY,
  name        TEXT    NOT NULL,
  template    TEXT    NOT NULL,
  description TEXT,
  tags        TEXT,
  shell       TEXT,
  sort_order  INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE layouts (
  name        TEXT    PRIMARY KEY,  -- '__last_session__' 为自动快照
  json        TEXT    NOT NULL,
  updated_at  INTEGER NOT NULL
);
```

### 7.3 排序算法（frecency）

$$
\text{score} = \text{count} \times w(\Delta t),\quad
w = \begin{cases}
4 & \Delta t < 1\,\text{小时} \\
2 & \Delta t < 1\,\text{天} \\
0.5 & \Delta t < 1\,\text{周} \\
0.25 & \text{更久}
\end{cases}
$$

- 同目录（大小写不敏感、规范化分隔符比较）加权 `×1.5`
- 失败率 `fail_count / run_count > 0.5` 降权 `×0.5`
- 有查询词时：`nucleo-matcher` 分数与 frecency 相乘；空查询时纯按 frecency 降序。

### 7.4 隐私与清理

- 默认忽略以空格开头的命令（可配置 `ignore_leading_space = true`）
- 默认忽略正则：`["(?i)password=", "(?i)token=", "(?i)\\s-p\\s+\\S+"]`
- 支持删除单条历史与清空全部历史
- 启动时清理超过 `retention_days`（默认 180）天的 `command_runs` 流水（`commands` 聚合表永久保留）

### 7.5 会话恢复

- 布局变化 2 秒防抖保存 `__last_session__`；窗口关闭前再写一次。
- 只保存所有窗口的标签、分屏树、profile、cwd、标题；**不保存屏幕输出内容**。
- 启动首个主窗口时按 `restore_session`（`always` / `ask` / `never`，默认 `always`）恢复。
- 目录不存在时退回用户主目录，并在该 pane 顶部打印一行提示。

### 7.6 默认配置示例

```toml
# %APPDATA%\zysecmd\config.toml

[general]
default_profile       = "cmd"
restore_session       = "always"
confirm_close_running = true
notify_after_secs     = 10
show_status_bar       = true

[appearance]
theme       = "zyse-dark"
font_family = "Cascadia Mono, Sarasa Mono SC, Consolas, monospace"
font_size   = 14
line_height = 1.2
opacity     = 1.0
cursor      = "bar"

[history]
capture_from_shell   = true
ignore_leading_space = true
ignore_patterns      = ["(?i)password=", "(?i)token=", "(?i)\\s-p\\s+\\S+"]
retention_days       = 180
ctrl_r_takeover      = true

# 首次启动自动探测并写入：cmd 排第一作为默认，其次 pwsh 7 / Windows PowerShell / Git Bash / WSL
[[profiles]]
name = "cmd"
command = "cmd.exe"
args = []
shell_integration = true

[[profiles]]
name = "pwsh"
command = "pwsh.exe"
args = ["-NoLogo"]
shell_integration = true

[keybindings]
"ctrl+shift+d" = "split_right"
"ctrl+shift+e" = "split_down"
```

Shell 自动探测顺序：`cmd.exe` → `pwsh.exe`（PATH 与 `C:\Program Files\PowerShell\7\pwsh.exe`）→ `powershell.exe` → Git Bash（注册表 `HKLM\SOFTWARE\GitForWindows`、`git.exe` 所在目录反推、`C:\Program Files\Git`、`D:\Program Files\Git`）→ `wsl.exe -l -q`（按 **UTF-16LE** 解码并去 BOM/NUL）。

---

## 8. 工程结构

```text
rustcmd/
├─ docs/
│  ├─ PLAN.md
│  └─ superpowers/plans/2026-12-30-zysecmd-v1.md
├─ package.json / vite.config.ts / tsconfig.json / index.html
├─ src/
│  ├─ main.ts
│  ├─ App.svelte
│  ├─ layout/
│  │  ├─ tree.ts
│  │  ├─ TabBar.svelte
│  │  └─ PaneView.svelte
│  ├─ terminal/
│  │  ├─ TerminalPane.ts
│  │  ├─ cmdCapture.ts
│  │  └─ blocks.ts
│  ├─ overlays/
│  │  ├─ CommandPalette.svelte
│  │  ├─ HistorySearch.svelte
│  │  ├─ Favorites.svelte
│  │  ├─ DirJump.svelte
│  │  ├─ LaunchConfigs.svelte
│  │  └─ template.ts
│  ├─ settings/
│  │  ├─ Settings.svelte
│  │  └─ themes.ts
│  ├─ keymap.ts
│  └─ ipc.ts
└─ src-tauri/
   ├─ Cargo.toml
   ├─ tauri.conf.json
   ├─ icons/
   │  ├─ app-icon.svg
   │  └─ (app-icon.png / icon.ico / 32x32.png / 128x128.png ...)
   ├─ resources/shell-integration/
   │  ├─ zysecmd.ps1
   │  └─ zysecmd.bash
   └─ src/
      ├─ main.rs
      ├─ lib.rs
      ├─ ipc.rs
      ├─ pty/
      │  ├─ manager.rs
      │  ├─ session.rs
      │  └─ osc.rs
      ├─ shell/
      │  ├─ detect.rs
      │  └─ integration.rs
      ├─ store/
      │  ├─ db.rs
      │  ├─ history.rs
      │  ├─ dirs.rs
      │  ├─ favorites.rs
      │  └─ layouts.rs
      └─ config.rs
```

### 8.1 IPC 契约（参数统一使用 Tauri 2 默认 camelCase）

| 命令 | 参数 → 返回 |
| :--- | :--- |
| `pty_spawn` | `{ profile, cwd?, cols, rows, onData: Channel<number[]> }` → `{ paneId, warning }` |
| `pty_write` | `{ paneId, data }` → `void` |
| `pty_resize` | `{ paneId, cols, rows }` → `void` |
| `pty_kill` | `{ paneId }` → `void` |
| `pty_has_child_process` | `{ paneId }` → `boolean` |
| `history_record_best_effort` | `{ command, cwd?, shell }` → `void` |
| `history_search` | `{ query, cwd?, limit }` → `HistoryHit[]` |
| `history_delete` | `{ command }` → `void` |
| `history_clear` | `{}` → `void` |
| `dirs_search` | `{ query, limit }` → `DirHit[]` |
| `favorites_list` | `{}` → `Favorite[]` |
| `favorites_upsert` | `{ item }` → `Favorite` |
| `favorites_delete` | `{ id }` → `void` |
| `layout_save` | `{ name, json }` → `void` |
| `layout_load` | `{ name }` → `string \| null` |
| `layout_list` | `{}` → `LayoutSummary[]` |
| `layout_delete` | `{ name }` → `void` |
| `config_get` | `{}` → `AppConfig` |
| `config_update` | `{ config }` → `void` |
| `config_open_file` | `{}` → `void` |
| `profiles_list` | `{}` → `ShellProfile[]` |
| `window_new` | `{ layoutName?, initialState? }` → `void` |
| `open_external` | `{ target }` → `void` |

事件（`emit_to` 所属窗口）：`shell://prompt-ready`、`shell://command-start`、`shell://command-end`、`shell://cwd`、`pty://exit`、`config://changed`。

---

## 9. 已锁定决策

| 编号 | 决策项 | 结论 |
| :---: | :--- | :--- |
| 1 | 前端框架 | Svelte 5 |
| 2 | 目标平台 | v1 仅 Windows（代码保持跨平台） |
| 3 | 默认 shell | `cmd.exe`；`pwsh 7`（及 Windows PowerShell、Git Bash、WSL）可选 |
| 4 | `Ctrl+R` 归属 | 默认由 zysecmd 接管（设置里可关闭交还 shell） |
| 5 | 会话恢复 | 仅恢复窗口/标签/分屏布局 + profile + cwd，不恢复屏幕输出 |
| 6 | 软件名与图标 | `zysecmd`，定制矢量图标并生成全套 Tauri Windows 图标 |
