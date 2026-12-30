# Windows 发布与升级指南

[English](../../app/releases.md) | 简体中文

[应用指南](README.md) · [快速入门](getting-started.md) · [配置参考](configuration.md)

## 选择安装包格式

Windows 发布包采用以下命名约定：

- `harbor-<version>-windows-x64.msi`
- `harbor-<version>-windows-x64-portable.zip`

请以 GitHub Releases 页面实际列出的可下载资产为准。当前发布包均为 **x64** 架构应用，暂不提供原生 ARM64 或 x86 应用安装包。当前预览安装包**未进行代码签名**，首次启动时可能触发 Windows SmartScreen 或未知发布者警告；运行前请确认包来源可靠。

### 滚动 Nightly 预览版（Pre-release）

每次向 `main` 分支合入非纯文档改动（或手动触发 `workflow_dispatch`）都会更新单一滚动 GitHub Pre-release（固定标签 `nightly`）。该发布始终标记为 Pre-release（绝不标记为 `latest`），并提供跨 Cargo 版本号保持稳定的固定文件名，便于本地自动更新工具消费：

- `harbor-nightly-windows-x64.msi`
- `harbor-nightly-windows-x64-portable.zip`
- `manifest.json`（`schema_version: 1` 元数据，包含 `channel`、`tag`、`version`、`display_version`、`build_number`、`commit`、`published_at`、`run_url`，以及各项资产的 `name`、`sha256`、`size` 和 `download_url`）
- `SHA256SUMS.txt`（`harbor-nightly-windows-x64.msi` 与 `harbor-nightly-windows-x64-portable.zip` 的 SHA-256 校验值）

正式稳定版标签（`v<version>`）同样会在编译期注入 `channel = "stable"` 与提交元数据，并在 `harbor-<version>-windows-x64.msi` 和 `harbor-<version>-windows-x64-portable.zip` 旁发布兼容的 `manifest.json`（`schema_version: 1`）与 `SHA256SUMS.txt`。

Nightly 构建会在编译期注入 `channel`、`build_number` 与 `commit`（不改动 MSI 的 `MAJOR.MINOR.PATCH` `ProductVersion`），本地自动更新脚本可直接将已安装程序与 `manifest.json` 对比：

```powershell
$local = (harbor.exe --version --json | ConvertFrom-Json)
$remote = Invoke-RestMethod 'https://github.com/wangjq4214/harbor/releases/download/nightly/manifest.json'
if ($local.commit -cne $remote.commit) {
    Write-Output "Update available: $($local.display_version) -> $($remote.display_version)"
}
```

请前往 GitHub Releases 的 `nightly` 预发布条目查看最新构建的提交 SHA 与校验和。在非 `main` 分支手动触发 `workflow_dispatch` 时，仍会执行 `quick` 和 `package` 并上传 Actions Artifact，但会跳过发布步骤，避免覆盖滚动的 `nightly` 预发布。

### 内置频道感知自动更新

Harbor 在 Windows 上内置频道感知自动更新功能，支持手动在 `nightly` 与 `stable` 频道之间双向切换：

- **自动频道检测：** 默认 `[update].channel = "auto"` 下，打包的 `nightly` 构建检查 `https://github.com/wangjq4214/harbor/releases/download/nightly/manifest.json`（比较 `build_number` 与 `commit`），打包的 `stable` 构建检查 `https://github.com/wangjq4214/harbor/releases/latest/download/manifest.json`（比较 `MAJOR.MINOR.PATCH`）。未嵌入发布频道的本地开发构建默认跳过自动后台检查，但仍支持手动检查。
- **显式用户确认：** 后台检查仅通过不抢焦点的悬浮通知（或无窗口时的托盘气泡）提示，绝不会静默下载、安装或强制重启。窗口内确认覆盖层会展示当前与目标版本/频道、安装包格式与 MSI 作用域、SHA-256 校验状态以及重启后将关闭的活跃会话数量（默认聚焦 `Cancel`）。无窗口时从系统托盘触发更新或切换频道，会先拉起或聚焦 `harbor.exe` 并呈现统一的确认覆盖层。
- **不改写 `config.toml` 的手动频道切换：** 通过命令面板（`Update: Check for updates`、`Update: Install available update`、`Update: Switch channel to Stable`、`Update: Switch channel to Nightly`）或系统托盘菜单可在 `nightly` 与 `stable` 之间双向切换（包含同版本号跨频道切换）。UI 切换为一次性过渡加会话内运行时覆盖，绝不会修改 `config.toml`；若 `config.toml` 显式固定了另一频道，Harbor 会提示未来重启后会重新跟随配置，除非修改或改回 `"auto"`。
- **MSI 升级与引导式降级：** 升级始终保留既有安装作用域（当前用户或所有用户）及 `APPLICATIONFOLDER`，禁止自动跨作用域切换。`Harbor.wxs` 仍会阻止直接手动向更低 `MAJOR.MINOR.PATCH` 版本降级。当通过内置更新器将更高版本的 `nightly` MSI 切换到更低的 `stable` 版本时，Harbor 会给出明确降级警告，经确认后由脱离进程先卸载现有 MSI，再在同作用域和同目录下立即安装已校验的 `stable` MSI，同时保留 `~/.harbor/config.toml`。
- **便携 ZIP 原子更新：** 在 `harbor.portable` 模式下，Harbor 会在可执行文件旁解压已校验的安装包，并原子替换 `harbor.exe`、`harbor-server.exe`、`conpty/`、`LICENSE` 与 `config.example.toml`（任一步骤失败自动回滚）。`harbor.portable`、同目录 `config.toml` 及本地 JSON 状态文件均严格保留，绝不读取或写入 `~/.harbor/config.toml`。

### MSI 安装与升级

MSI 安装程序支持当前用户安装（默认，安装至用户自有目录）或所有用户安装（安装至 Program Files，需要管理员权限）。它会在 Windows **已安装的应用**（含图标与安装路径元数据）和开始菜单中注册 **Harbor** 与 **Uninstall Harbor** 快捷方式，默认不会修改 `PATH` 环境变量。配置读取启动用户的 `~/.harbor/config.toml`。

当本机已在单一作用域安装过 Harbor 时，交互运行新版或同版本 MSI 会自动识别既有作用域与记忆的安装目录，跳过作用域和目录选择页并直接进入原地升级确认。升级或卸载期间若 `harbor-server.exe` 正常驻系统托盘，它会在收到 Windows Installer 信号时优雅退出。

升级时请使用**相同安装作用域**（同为当前用户或同为所有用户）的更高版本 MSI，或连续的同版本 MSI（例如来自同一 `MAJOR.MINOR.PATCH` 版本号的滚动 `nightly` 预览版）。向更低 `MAJOR.MINOR.PATCH` 版本的严格降级仍会被阻止。如需切换安装作用域，请先通过 Windows **已安装的应用**或开始菜单 **Uninstall Harbor** 卸载旧版本，再按新作用域安装；不同作用域的安装包会相互阻止。卸载会保留用户的配置文件（`~/.harbor/config.toml`），但仍建议在跨版本升级前备份配置。

### 便携 ZIP（Portable）

将完整 ZIP 压缩包解压到你有写入权限的目录，然后运行 `harbor.exe`。同目录下的 `harbor.portable` 标记文件会指示 Harbor 无条件读取同级 `config.toml`，与当前工作目录无关。如需自定义配置，可将附带的 `config.example.toml` 复制为 `config.toml` 并编辑；Harbor 不会自动创建或覆盖该文件。如果便携模式下的配置文件缺失或无效，将走[启动恢复流程](configuration.md#启动与热重载行为差异)，**绝不会回退到用户主目录配置**。

迁移便携版时，请整体移动整个目录（包含配置、`harbor.portable` 标记和运行时文件）。新增或移除 `harbor.portable` 标记后需要重启 Harbor 才能切换配置模式。升级便携版时，请先退出 Harbor（含托盘后台进程），解压新版本完整包并保留你自己的 `config.toml`，切勿混用不同版本的 DLL 或宿主程序。

需要注意：便携模式强调的是**配置便携与隔离**，而非完全无痕沙盒——Release 模式下的日志文件仍写入 `~/.harbor/harbor.log`，子 Shell 自身也可能会在其他位置保存历史记录或数据。

## 必需的运行时文件结构

请始终将 `harbor.exe`、`harbor-server.exe` 与完整的同级 `conpty/` 目录放在一起：

```text
harbor.exe
conpty/
  conpty.dll
  x64/OpenConsole.exe
  arm64/OpenConsole.exe
  x86/OpenConsole.exe
  LICENSE
  VERSION
```

其中的 `arm64/` 与 `x86/` 目录用于在 Windows 仿真环境下匹配原生控制台宿主，并不改变 Harbor 本身的 x64 架构。两种分发格式均包含 Harbor 许可证与示例配置文件，ZIP 包额外附带 `harbor.portable` 标记。Harbor 固定从可执行文件相对路径加载内置 ConPTY 运行时，而不依赖 `PATH` 或系统自带的旧版收件箱运行时。详情参阅[运行时恢复指南（英文）](../../../third_party/conpty/README.md)。

## 本地构建安装包

在 Windows 源码检出目录中运行：

```powershell
./scripts/packaging/package_windows.ps1
```

前置条件：PowerShell 5.1+、稳定版 Rust（`x86_64-pc-windows-msvc`）、Visual Studio C++ 生成工具及下载依赖所需的网络访问。构建 MSI 还额外需要 .NET 8+ SDK 以及用于拉取 WiX 工具链的 NuGet 访问权限；仅构建便携 ZIP 则不需要 WiX 或 .NET：

```powershell
./scripts/packaging/package_windows.ps1 -Format Zip
```

构建产物默认输出至 `target/dist/`。可通过 `-Format Msi` 仅生成 MSI，或通过 `-OutputDirectory <path>` 指定其他输出路径。本地打包不需要 GitHub 凭据。

## 发布分级与明确排除项

Harbor 将 Windows 发布划分为两个就绪层级，以便发布说明如实反映已验证范围与明确边界：

### Windows 预览版（Windows Preview）

- **交付范围：** 核心终端引擎、主缓冲区重排、Unicode 宽度/Emoji/Nerd Font 渲染、客户端-服务端架构与常驻 Windows 系统托盘、配置热重载、字面量搜索、命令面板、命名配置与快速保存（Quick Save）、独立分屏窗格、有界 OSC 133 提示符/输出工作流与分屏本地 OSC 7 目录继承、传输门控 Kitty 键盘协议与静态 Kitty 图形协议、有界滚动日志与 `crash-*.log` 报告、无头 `harbor --diagnostics` 与命令面板诊断导出，以及经过校验的 x64 MSI / 便携 ZIP 打包。
- **明确排除项：** 零配置自动注入 Shell 脚本、经由 `tmux`/经典控制台/未验证 SSH 路径透传 Kitty 扩展协议、OSC 52 剪贴板读取、原生 Unix PTY 支持，以及代码签名 / SmartScreen 信誉（安装包当前未签名）。

### Windows 日常使用版（Windows Daily-use）

- **交付范围：** 满足全部 **Windows 预览版** 要求，并补充完成完整的 Windows 安装包生命周期与线上发布验收：
  - 非提权当前用户 MSI 安装、管理员全机 MSI 安装后由普通用户启动、跨不同二进制版本的同作用域升级、卸载、异作用域拦截，以及便携 ZIP 隔离/迁移/损坏配置不回退实测；
  - 基于正式稳定 Tag 的实时 GitHub Release 发布与下载产物启动冒烟验证；
  - 归档的远程 `.github/workflows/parser-fuzz.yml`（`corpus-replay` 与 `scheduled-campaign`）以及 `windows-quality-gates.yml` 全量通过记录；
  - 故障模式、日志脱敏、ConPTY 与 `dx12-warp` 韧性验证通过，并附有典型 Windows 日常使用狗粮测试观察记录。

### 配置升级策略

升级 Harbor **绝不会自动改写**用户的 `config.toml` 文件（无论是标准路径还是 `harbor.portable` 路径）。遇到未知或已移除的常规配置键时，仅在启动或重载时发出非致命警告，不会改动磁盘文件。详见[配置兼容性与非变异迁移策略](configuration.md#兼容性与非变异迁移策略)，升级前请备份 `config.toml`。
