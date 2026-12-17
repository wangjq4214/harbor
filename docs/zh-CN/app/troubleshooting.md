# 故障排查与兼容性

[English](../../app/troubleshooting.md) | 简体中文

[应用指南](README.md) · [配置参考](configuration.md) · [命令与快捷键](commands.md) · [发布指南](releases.md)

## 收集有效诊断信息

反馈问题时，建议一并提供 Harbor 版本、Windows 内部版本号、所用 Shell/终端程序版本、配置文件路径、复现步骤，以及预期与实际行为的差异。如问题与屏幕缩放、窗口尺寸调整、非活动标签页、持续大量输出或输入法相关，请一并说明。分享日志与配置时请先做最小化脱敏处理，切勿公开剪贴板内容、密钥或无关的终端输出。

你可以通过以下两种方式导出已自动脱敏的诊断包：

- **命令面板：** 运行 **Export diagnostics**（`app.export-diagnostics`），右上角会弹出持续 3 秒的提示，显示导出目录路径。
- **无头命令行：** 运行 `harbor.exe --diagnostics`（可选 `--output <dir>`）。该命令不会创建窗口、GPU 设备或 PTY 子进程，并直接输出生成目录路径。

每次导出会在 `<output>/harbor-diagnostics-<utc-timestamp>/`（默认为 `<log_dir>/diagnostics/`）下生成 `summary.json`（包含版本、构建类型、操作系统与 Windows 版本、内置 `conpty/VERSION` 状态、已初始化的 GPU 适配器/后端摘要、当前选中的配置路径、`portable` 标记以及脱敏后的配置诊断信息），同时附带最近 `harbor.log*` 与 `crash-*.log` 文件末尾最多 `256 KiB` 的内容。默认排除终端屏幕/回滚缓冲区文本、剪贴板内容、环境变量值、原始 `config.toml` 内容以及完整的自定义 Shell 参数。

Harbor 会将大小受限的滚动 JSON 日志写入 `harbor.log`（单文件上限 5 MiB，最多保留 3 个轮转文件 `harbor.log.1`..`harbor.log.3`），并在发生 panic 或致命启动/GPU 故障时保留最多 10 个脱敏 `crash-*.log` 文件：

| 构建类型 | 日志位置 | 默认日志级别 |
| --- | --- | --- |
| Debug | 启动 Harbor 时的工作目录 | INFO |
| Release | `~/.harbor/`（`harbor.log`、`crash-*.log`） | WARN |

若在交互式 Windows 会话中因 panic、致命启动错误或致命 GPU 故障导致无法显示主窗口而退出，Harbor 会写入脱敏的 `crash-*.log` 并弹出原生 Windows 提示框说明故障类别与日志路径。自动化测试或非交互场景可通过设置环境变量 `HARBOR_SUPPRESS_FATAL_DIALOG=1` 抑制该弹窗。

启动前设置 `RUST_LOG` 可临时覆盖默认日志级别，例如在解压目录的 PowerShell 中执行：

```powershell
$env:RUST_LOG = "info"
./harbor.exe
```

便携模式不会改变日志输出路径。配置诊断信息会自动省略环境变量值和原始 TOML 片段，但 Shell 启动参数与其他日志事件仍可能包含敏感路径或信息，对外分享前请先检查确认。

## 无法打开可用的 Shell

- 请确保 `harbor.exe`、`harbor-server.exe` 与完整的同级 `conpty/` 目录放在一起。重新解压完整发布包，或按[快速入门中的源码步骤](getting-started.md#1-在-windows-上启动)恢复运行时；不要混用其他来源的 DLL 或依赖系统收件箱旧版运行时。
- 检查配置中的 `shell.program` 与 `shell.args`。若配置的程序无法启动，Harbor 会尝试 [Windows 默认 Shell 列表](getting-started.md#1-在-windows-上启动)，因此实际启动的 Shell 可能与预期不同。
- 检查 `shell.directory`。会话创建时该目录必须真实存在；若目录被移除，请恢复目录后重试，Harbor 不会静默回退到其他目录。

## 配置未生效

1. 核对当前实际生效的[配置文件路径](configuration.md#配置文件位置)。新增或移除 `harbor.portable` 标记后必须重启 Harbor；便携模式绝不会回退读取主目录配置。
2. 检查整份 TOML 文件语法与字段合法性。在热重载时，任意已识别字段或快捷键绑定出错都会导致整份候选配置被拒绝；而启动阶段则会按字段或区块尝试恢复默认值。
3. 核对生效时机：字体、配色与快捷键即时热重载生效；Shell 启动配置仅作用于新标签页；OSC 52 剪贴板策略更改需重启 Harbor；已运行的 Shell 不会收到新的环境变量或自动执行 `cd`。
4. 尝试按 **Ctrl+Shift+R** 手动重载。仅以相同字节内容重新保存文件不会再次触发文件监听重试；若文件被删除，已有设置仍会保留，保存一份合法的空文件可恢复默认设置。
5. 查看浮层通知与日志。未知的常规键只会触发警告，但快捷键绑定校验非常严格。如果文件监听失效，可手动重载或重启 Harbor。

所有右上角浮动通知（含错误通知）均会在 3 秒后自动关闭，也可手动提前关闭且不会抢占输入焦点。自动或手动重载成功且无变更时不会弹出成功提示；命令面板执行命令也仅在失败时报错。自动监听产生的重复相同错误可能会被去重抑制，手动按下 `Ctrl+Shift+R` 重试可重新显现错误。

## 按键、选区或粘贴行为与预期不符

- 无选区时按 `Ctrl+C` 会发送给 Shell；`Ctrl+Shift+C` 始终复制（无选区时为空文本）；成功复制会清除选区。在备用屏幕（alternate screen）应用中，`PageUp`/`PageDown`/`Home`/`End` 与 Shell 提示符导航快捷键会透传给子程序。子程序开启鼠标追踪后，可能优先接管选区与滚轮操作。
- 检查[命令与快捷键配置](commands.md)，排查键位冲突或被显式解绑（`bindings = []`）。`Shift+Insert` 并非默认粘贴快捷键；自定义绑定目前暂不支持 `"f3"` 等功能键字符串。
- 若快捷键或输入未到达终端，确认搜索栏或命令面板是否仍处于聚焦状态（其内部剪贴板快捷键仅编辑查询框）。IME 输入法组合状态可能会拦截 `Enter`/`Escape`。此外，多行粘贴或 OSC 52 确认浮层打开期间会阻塞终端输入。
- 多行粘贴确认取决于子程序是否启用了括号粘贴模式以及文本内部是否包含换行符（仅末尾换行不会触发确认）；确认预览框不代表执行安全性保证。[OSC 52 写入策略](configuration.md#剪贴板策略)独立于粘贴行为，且剪贴板读取请求始终被拒绝。

## 搜索显示 No Result、partial 或结果数变化

`No Result` 同样用于空查询和短时间后台计算等待状态，超过 200 ms 后会显示 `Searching…`。搜索为区分大小写的字面量匹配，仅扫描当前缓冲区保留内容，查询上限 128 UTF-8 字节、结果上限 1024 条。收到匹配数后不会自动滚动，需使用上/下一条导航选中。

新输出、历史淘汰、重置与窗口尺寸变化均可能导致匹配数变化或清除当前选中序号；`partial/limited` 表示覆盖不完整。搜索无法恢复已淘汰的历史、搜索磁盘文件或跨会话检索。

## 透明效果或字体显示异常

`colors.background_opacity` 仅控制终端内容区域背景透明度，不影响应用界面主题或整窗 Acrylic 底色。未设置 `background_opacity` 时，6 位十六进制背景色代表完全不透明。当系统合成器背景不可用时，宿主会回退为不透明底色。

终端字体独立于界面 UI 字体。指定的字体族不可用时会回退到系统字体；缺字回退（fallback）不代表支持复杂文字塑形（complex-script shaping）或编程连字（ligatures）。字号变化引发尺寸重算可能导致重排或裁切，历史缓冲容量也存在上限。

## 当前已知限制

- 原生 Unix Shell 会话尚未实现。这与在 Windows 会话中运行 WSL 或 SSH 不同，且无法保证与所有远程工具或全屏应用的组合完全兼容。
- 传输门控 Kitty 键盘协议与静态 Kitty 图形协议仅在经过验证的直连路径（原生 Windows VT 输入与直连 WSL）下受支持；`tmux`、经典控制台输入（Classic Console Input）及未验证的 SSH 路径暂不支持。
- OSC 52 剪贴板读取请求始终被拒绝；主机授权写入行为由[剪贴板策略](configuration.md#剪贴板策略)控制。
- 不执行零配置自动向 Shell 配置文件注入脚本；Shell 提示符工作流与分屏工作目录继承需要显式启用 OSC 133/7 集成。
- 详细的终端协议兼容性与内部验证进度请参阅[兼容性指南](../terminal/compatibility.md)和[开发进度（英文）](../../developer/progress.md)。
