# zysecmd

轻量、多窗口的 Windows 终端（基于 Rust + Tauri 2 + Svelte 5 + xterm.js 5），纯本地运行，不含云同步或联网账号功能。

## 主要特性（v1）

- **多窗口 / 多标签 / 任意分屏**：支持多个系统窗口、每窗口多标签页、标签内二叉树左右/上下分屏与比例拖拽、单窗格缩放。
- **单实例启动**：重复启动 `zysecmd.exe` 时会在现有进程中打开新窗口。
- **轻量 Blocks**：按 OSC 边界标记每条命令与输出；支持退出码的 shell 会标出失败状态与红条；支持 `Ctrl+↑` / `Ctrl+↓` 跳转、一键复制上一条命令输出、后台标签长命令完成系统通知与打点。
- **命令面板**：`Ctrl+Shift+P` 统一搜索动作、收藏命令、启动配置与切换 shell。
- **历史模糊搜索（frecency）**：`Ctrl+R` 默认接管历史搜索（可在设置中关闭并透传给 shell），结合 `nucleo-matcher` 模糊匹配、频率与最近使用加权（同目录加权、高失败率降权）。
- **常用目录跳转**：`Ctrl+Shift+G` 按访问频率快速 `cd` 到历史目录。
- **Workflows（收藏命令）**：支持 `{{param:default}}` 模板参数，选中后弹出表单填写并发送。
- **启动配置与会话恢复**：可将窗口/标签/分屏/目录/启动命令保存为模板；重开软件时按配置（`always` / `ask` / `never`）恢复布局、profile 与目录（若旧目录不存在则回退到用户主目录并提示）。
- **主题与配置热重载**：内置 `zyse-dark`、`zyse-light`、`tokyo-night`、`catppuccin-mocha`，支持导入 Windows Terminal JSON 与 iTerm2 配色；修改 `config.toml` 自动热重载（语法错误时保留上一次有效配置）。
- **安全外链打开**：`Ctrl+单击` 仅允许 `http://`、`https://` 或非危险扩展名的本地已存在文件。

## 支持的 Shell

- **默认**：`cmd.exe`（通过进程级 `PROMPT` 环境变量注入 OSC 标记，不修改系统环境或用户配置；支持目录追踪、Blocks、长命令通知与尽力而为的命令历史捕获，不支持退出码）。
- **自动探测的可选 Shell**：
  - `pwsh`（PowerShell 7）与 `powershell`（Windows PowerShell）：准确捕获命令文本、退出码与目录。
  - `git-bash`（Git Bash）：探测注册表、`git.exe` 路径与常见安装盘符，准确捕获命令文本、退出码与目录。
  - `wsl:<distro>`：解析 `wsl.exe -l -q`（支持 UTF-16LE 与 UTF-8），可在配置中按需启用 `shell_integration`。

所有 shell 集成脚本均内嵌于可执行文件中，启动时自动释放到数据目录，**不会修改用户的 `$PROFILE` 或 `~/.bashrc`**。

## 默认快捷键

所有快捷键均可在 `%APPDATA%\zysecmd\config.toml` 的 `[keybindings]` 中覆盖（设为 `""` 可解绑）。

| 快捷键 | 动作 | 说明 |
| :--- | :--- | :--- |
| `Ctrl+Shift+T` | `new_tab` | 新建标签（默认 profile） |
| `Ctrl+Shift+N` | `new_window` | 新建系统窗口 |
| `Ctrl+Shift+W` | `close_pane` | 关闭当前 pane（最后 pane 关闭标签，最后标签关闭窗口） |
| `Ctrl+Shift+D` | `split_right` | 左右分屏 |
| `Ctrl+Shift+E` | `split_down` | 上下分屏 |
| `Alt+方向键` | `focus_left/right/up/down` | 在分屏间移动焦点 |
| `Ctrl+Alt+方向键` | `resize_left/right/up/down` | 调整当前分屏比例 |
| `Ctrl+Shift+Enter` | `toggle_zoom` | 当前 pane 最大化/还原 |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | `next_tab` / `prev_tab` | 切换上一个/下一个标签 |
| `Ctrl+1..9` | `tab_1..9` | 跳转到第 1～9 个标签 |
| `Ctrl+Shift+P` | `command_palette` | 打开命令面板 |
| `Ctrl+R` | `history_search` | 全局历史模糊搜索（`ctrl_r_takeover = false` 时透传给 shell） |
| `Ctrl+Shift+R` | `favorites` | 打开收藏 / Workflows |
| `Ctrl+Shift+G` | `dir_jump` | 打开常用目录跳转 |
| `Ctrl+↑` / `Ctrl+↓` | `prev_block` / `next_block` | 跳转到上一条/下一条命令块 |
| `Ctrl+Shift+C` | `copy_or_copy_block` | 有选区时复制选区；无选区时复制上一条命令输出 |
| `Ctrl+Shift+V` | `paste` | 粘贴 |
| `Ctrl+F` | `find` | 在当前 pane 输出内查找 |
| `Ctrl+,` | `open_settings` | 打开设置界面 |

## 数据目录结构

数据默认保存在 `%APPDATA%\zysecmd\`：

```text
%APPDATA%\zysecmd\
├─ config.toml                  # 应用配置（支持热重载）
├─ data.db                      # SQLite（历史、目录、收藏、布局快照）
├─ shell-integration\
│  ├─ zysecmd.ps1               # PowerShell 集成脚本
│  └─ zysecmd.bash              # Bash 集成脚本（LF 换行）
└─ logs\
   └─ zysecmd.log.YYYY-MM-DD    # 每日滚动日志，默认保留最近 7 个文件
```

日志默认过滤级别为 `zysecmd=info,zysecmd_lib=info,warn`，可通过环境变量 `RUST_LOG` 覆盖。

## 隐私与安全

- 默认忽略前导空格开头的命令（`ignore_leading_space = true`）。
- 默认忽略正则：`(?i)password=`、`(?i)token=`、`(?i)\s-p\s+\S+`（可在配置中自定义）。
- `cmd.exe` 仅在 `PromptReady` 状态下按 Enter 时读取当前提示符之后的输入文本，命令执行中的交互输入（如密码）不会被记录。
- 支持删除单条历史或清空全部历史；`command_runs` 流水默认保留 180 天（`retention_days`），启动时自动清理。
- 会话恢复**仅保存布局、profile、目录与标题，不保存屏幕输出内容**。
- 所有数据仅存储在本地 `%APPDATA%\zysecmd\`，不修改用户 shell 配置文件。

## 开发、测试与打包

环境要求：Windows 10 1809+ / Windows 11、Rust `1.89.0`（`src-tauri/Cargo.toml` 与 `package.json` 均已锁定匹配的 Tauri crate / npm 包版本以保证 MSRV 兼容）、Node.js 22+、`tauri-cli ^2`。

```bash
# 安装前端依赖
npm install

# 开发模式启动
cargo tauri dev

# 类型检查与全部单元测试
npm run check
npm test
cargo test --manifest-path src-tauri/Cargo.toml
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings

# Windows Release 与 NSIS 安装包构建
cargo tauri build
```

构建产物位置：
- 便携版单文件：`src-tauri/target/release/zysecmd.exe`
- NSIS 安装包：`src-tauri/target/release/bundle/nsis/zysecmd_*_x64-setup.exe`

## 跨平台构建（GitHub Actions）

仓库已配置 `.github/workflows/release.yml` 与 `.github/workflows/ci.yml`：

- 推送版本标签（例如 `git tag v0.1.0 && git push origin v0.1.0`）时，自动在 GitHub Actions 上构建并发布以下平台的安装包到 Releases：
  - **Windows x64**：NSIS 安装包（`.exe`）
  - **Linux x64**：`AppImage` 与 `.deb`
  - **macOS**：Apple Silicon（`aarch64-apple-darwin`）与 Intel（`x86_64-apple-darwin`）`.dmg`
- 也可在 GitHub 仓库的 **Actions → Release** 页面点击 **Run workflow** 手动触发全平台编译并下载构建产物（Artifacts）。

## 许可协议

本项目采用 **[PolyForm Noncommercial License 1.0.0](LICENSE)**（源码可见 / 非商用许可）：

- 允许个人学习、研究、测试及非商业用途下的使用、修改与分发（须保留本协议与版权声明）。
- **未经作者书面许可，禁止用于商业用途或闭源商业二次分发。**

Copyright (c) 2026 一根大师 (`lolmmsky`)
