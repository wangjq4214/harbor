# ⚓ Harbor

[English](README.md) | 简体中文

Harbor 是一款面向 Windows、由 Rust 编写的 GPU 加速终端模拟器，基于 `winit`、`wgpu`、DirectWrite 文本渲染、内置 ConPTY、常驻 Windows 系统托盘的客户端-服务端架构以及声明式 Widget 运行时构建。

[下载与安装](#下载与安装) · [用户指南](docs/zh-CN/app/README.md) · [配置参考](docs/zh-CN/app/configuration.md) · [Widget 工具包](docs/zh-CN/widget/README.md) · [终端核心](docs/zh-CN/terminal/README.md) · [文档总索引](docs/zh-CN/README.md)

---

## 核心特性

- **局部重绘的 GPU 渲染：** 基于 `wgpu` 与 DirectWrite，支持字体回退、彩色 Emoji 呈现、Nerd Font 图标、程序化制表符绘制、同步输出调度（`?2026`）以及 Windows Acrylic / 液态玻璃浮层材质。
- **客户端-服务端架构与常驻系统托盘：** 后台守护进程（`harbor-server`）统一托管 ConPTY 子会话、屏幕状态和系统托盘图标；关闭前端窗口时后台终端会话仍可持续运行。
- **标签页与独立分屏工作区：** 支持左右/上下分屏（`Ctrl+Shift+D` / `Ctrl+Shift+E`）、焦点切换、拖拽分割线调整比例、窗格最大化/恢复以及多标签管理。
- **Shell 集成工作流：** 有界 OSC 133 命令提示符跳转（`Ctrl+Shift+Up` / `Down`）、按原始语义复制命令输出（`Ctrl+Shift+O`）、标签栏退出码徽章，以及仅限分屏的本地 OSC 7 工作目录继承。
- **丰富的键盘与终端协议支持：** 传统 VT、SGR 与现代文本修饰、多编码鼠标上报、焦点上报、带多行确认的括号粘贴、OSC 8 超链接、主机授权的 OSC 52 剪贴板写入，以及传输门控的 Kitty 键盘协议与静态 Kitty 图形协议。
- **命令面板、会话配置与搜索：** 可搜索命令面板（`Ctrl+Shift+P`）、命名会话配置（Profiles）与快速保存（Quick Save），以及带高亮和循环导航的有界字面量搜索（`Ctrl+Shift+F`）。
- **TOML 配置热重载：** 保存即自动热重载样式、字体与快捷键（可通过 `Ctrl+Shift+R` 手动重试），并在配置出错时保护已有会话不被破坏。
- **内置诊断与崩溃报告：** 支持无头命令行 `harbor --diagnostics`、命令面板一键导出脱敏诊断包、有界滚动日志（`harbor.log`）以及脱敏崩溃日志（`crash-*.log`）。

> Harbor 当前专注于提供稳定、高效的日常 Windows 终端体验。原生 Unix PTY 生成尚未实现（`crates/harbor-pty/src/unix.rs` 为占位实现）；在 Windows 会话内使用 WSL 与 SSH 需遵循[兼容性指南](docs/zh-CN/terminal/compatibility.md)中的已知边界。

## 下载与安装

Windows x64 预编译预览包发布于 [GitHub Releases](https://github.com/wangjq4214/harbor/releases)：

| 格式 | 文件名 | 适用场景 |
| --- | --- | --- |
| **Windows 安装包** | `harbor-<version>-windows-x64.msi` | 标准当前用户或全机安装，创建开始菜单与卸载项；读取 `~/.harbor/config.toml` |
| **便携压缩包** | `harbor-<version>-windows-x64-portable.zip` | 解压即用，自带 `harbor.portable` 标记；优先读取同目录 `config.toml` |

> **关于代码签名：** 当前预览版安装包**尚未签名**，首次运行可能触发 Windows SmartScreen 或未知发布者提示。运行前请确认安装包来自官方 GitHub Releases。

移动或分发时请务必保留 `harbor.exe` 同级的完整 `conpty/` 运行时目录（以及 `harbor-server.exe`）。版本分级、升级规则与便携隔离策略请参阅 [Windows 发布与升级指南](docs/zh-CN/app/releases.md)。

## 快速上手与配置

### 常用快捷键

| 操作 | 默认快捷键 |
| --- | --- |
| 新建标签页 | `Ctrl+T` |
| 左右分屏 | `Ctrl+Shift+D` |
| 上下分屏 | `Ctrl+Shift+E` |
| 最大化 / 恢复窗格 | `Ctrl+Shift+M` |
| 关闭窗格 / 关闭标签页 | `Ctrl+W` / `Ctrl+Shift+W` |
| 打开命令面板 | `Ctrl+Shift+P` |
| 当前会话搜索 | `Ctrl+Shift+F` |
| 跳转上一条 / 下一条命令提示符（OSC 133） | `Ctrl+Shift+Up` / `Ctrl+Shift+Down` |
| 复制命令输出 | `Ctrl+Shift+O` |
| 手动重载配置 | `Ctrl+Shift+R` |

完整命令 ID 列表与键位绑定语法请参阅[快捷键与命令参考](docs/zh-CN/app/commands.md)。

### 配置文件位置

- **MSI / 标准安装：** `~/.harbor/config.toml`
- **便携版 ZIP：** 与 `harbor.exe` 及 `harbor.portable` 标记同目录的 `config.toml`

可复制仓库根目录的 [`config.example.toml`](config.example.toml) 作为起点。配置文件默认开启保存监听自动重载，各字段的即时生效/新会话生效/重启生效规则请参阅[配置参考](docs/zh-CN/app/configuration.md)。

## 从源码构建

当前可运行 PTY 会话的构建与运行需要在 Windows 环境下进行（需安装 Rust `x86_64-pc-windows-msvc` 工具链与 Visual Studio C++ 生成工具）：

```powershell
./scripts/setup/fetch_conpty.ps1
cargo run
```

如需在本地打包未签名的 Windows x64 MSI / 便携 ZIP（默认输出到 `target/dist/`）：

```powershell
./scripts/packaging/package_windows.ps1
# 或仅打包便携 ZIP（无需 WiX / .NET SDK）：
./scripts/packaging/package_windows.ps1 -Format Zip
```

架构说明、本地开发脚本、WASDK 绑定重建、测试矩阵与热重载工作流请参阅[开发者指南（英文）](docs/developer/README.md)。

## 可复用 Rust 库

Harbor 的核心子系统以预 1.0 工作区库的形式开放，可通过 Git 修订路径嵌入到你的 Rust 项目中：

- [`harbor-widget`](crates/harbor-widget/README.md)（[中文指南](docs/zh-CN/widget/README.md)）— 声明式组件树、拉取式 Signal 状态、Flex 布局、输入路由、`wgpu` 渲染及可选的 `winit` 窗口宿主。
- [`harbor-terminal`](crates/harbor-terminal/README.md)（[中文指南](docs/zh-CN/terminal/README.md)）— 增量 VT/ANSI 解析器、终端屏幕与重排、PTY I/O、输入编码、调度器及可选 `wgpu` 渲染器。

## 文档导航

- **终端用户：** [应用指南](docs/zh-CN/app/README.md) · [快速入门](docs/zh-CN/app/getting-started.md) · [配置参考](docs/zh-CN/app/configuration.md) · [命令与快捷键](docs/zh-CN/app/commands.md) · [分屏工作区](docs/zh-CN/app/panes.md) · [故障排查](docs/zh-CN/app/troubleshooting.md)
- **库集成与协议：** [Widget 工具包](docs/zh-CN/widget/README.md) · [终端核心](docs/zh-CN/terminal/README.md) · [VT 协议参考](docs/zh-CN/terminal/vt.md) · [兼容性指南](docs/zh-CN/terminal/compatibility.md) · [安全模型](docs/zh-CN/terminal/security.md)
- **项目贡献者：** [开发者指南（英文）](docs/developer/README.md) · [文档总索引](docs/zh-CN/README.md)

## 许可证

Harbor 遵循 [`LICENSE`](LICENSE) 中的条款开源。
