# 兼容性与故障排查

[English](../../terminal/compatibility.md) | 简体中文

[终端核心](README.md) · [核心概念](concepts.md) · [嵌入指南](embedding.md) · [VT 参考](vt.md) · **兼容性** · [安全边界](security.md)

兼容性取决于完整的应用、传输层、解析器、渲染器与宿主输入链路。当前已实现的实时后端为 Windows ConPTY；原生 Unix PTY 后端尚未实现。

## TERM、terminfo 与终端身份

[Windows 环境构建器](../../../crates/harbor-pty/src/windows.rs)为派生子进程设置 `TERM=xterm-256color`，并拒绝通过配置将 `TERM` 覆盖为其他值（包含不区分大小写的环境变量名检查）。这一身份只是兼容性基线，并非承诺完整复刻全部 xterm 行为或提供穷尽的 terminfo 实现。

[XTGETTCAP 注册表](../../../crates/harbor-terminal/src/parser/xtgettcap.rs)响应 `TN=xterm-256color`、`RGB=8/8/8`、数值型 `Co/colors=256` 与 `U8=1`，以及仅名称布尔值小写 `u8` 与 `Su`。数值以十进制文本的十六进制编码返回：`Co` 应答 `436F=323536`，`U8` 应答 `5538=31`。大写 `U8` 表示在 UTF-8 区域设置下优先使用 Unicode 制表符而非 ACS 线条字符（见 [ncurses user_caps(5)](https://invisible-island.net/ncurses/man/user_caps.5.html)）；它不是通用的 UTF-8 布尔标记。传统小写 `u8` 与之独立，且存在已知的 ncurses 命名冲突。该注册表不会在宿主或远程机器上安装 terminfo 数据库。[DA 应答](vt.md#查询与应答)返回的是固定的保守协议身份，而不是 Cargo 包版本号。

实用原则：

- 保留默认提供的终端身份。不要设置 `TERM=ghostty`、`xterm-kitty` 或其他更丰富的名称来强行启用 Harbor 尚未实现的图形/键盘特性。
- 在类 Unix **客体系统或远程系统**上，应用程序需要在该环境中拥有对应的 terminfo 条目。`infocmp xterm-256color` 可用于检查可用性；`tput colors` 报告的是该数据库的声明值，而非实测的 Harbor 能力。这些都是诊断命令，而非 Harbor 原生 Unix 启动指南。
- 在应用中显式强制启用真彩色或下划线样式可以验证渲染能力，但不能证明自动特性探测已经生效。报告结果时请如实记录所有显式覆盖项。
- 在 tmux 内部，`TERM` 通常描述 tmux 的虚拟终端，而非 Harbor。不要用外层终端名称去全局覆盖它。请分别诊断外层与内层声明。
- WSL/SSH/tmux 内部观察到的环境变量值可能不同于最初启动 Windows 子进程时的环境。请在发生故障的具体层级直接观察，切勿假设环境变量必然原样继承。

### 光标键与 Home/End

[输入编码器](../../../crates/harbor-terminal/src/input.rs)根据 DECCKM（`?1`）状态发送以下无修饰按键序列，该行为独立于数字小键盘模式：

| 按键 | 普通模式 (`?1l`) | 应用模式 (`?1h`) |
| --- | --- | --- |
| Up / Down / Right / Left | `CSI A/B/C/D` | `SS3 A/B/C/D` |
| Home / End | `CSI H/F` | `SS3 H/F` |

此处 `SS3` 为 `ESC O`。标准 `xterm-256color` 条目中的 `kcuu1/kcud1/kcuf1/kcub1/khome/kend` 描述的是应用模式，由 `smkx`（`CSI ?1h ESC =`）启用、由 `rmkx`（`CSI ?1l ESC >`）清除。在未进入 `smkx` 的情况下把条目中的 `khome=ESC OH` 与 Harbor 普通模式的 `ESC [H` 直接比较并不构成不匹配。带修饰键的输入在两种模式下均使用 `CSI 1;M final`（Shift 2、Alt 3、Ctrl 5；组合修饰键按位相加）。在 tmux 内部，内层 terminfo 可能改为将 Home/End 规定为 `CSI 1~/4~`；由 tmux 负责翻译外层输入。切勿把外层字节序列或外层 `TERM` 强加给内层应用。

## ConPTY 是一个主动转换层

当前实现的原生会话路径使用随包分发的 ConPTY API/宿主配对组件。[加载代码](../../../crates/harbor-pty/src/windows/conpty.rs)要求可执行文件同级存在完整的 `conpty` 分发目录（包括对应架构的子目录），并通过受限搜索路径加载固定 DLL。当目录包不完整时，它不会静默回退到系统内置版本。使用该后端分发的自定义可执行文件必须随附完整匹配目录；不要随意从 `PATH` 复制单个 DLL。

ConPTY 会转换 Windows 控制台操作与输入。最终到达 Harbor 的字节流不一定等于应用直接向 Unix PTY 写入的字节。读取线程的尺寸变更屏障只对已完成的读取块排序，并不构成操作系统管道内所有字节的全局边界。直接喂入字节的终端单元测试会绕过这一转换层。

实时 ConPTY 主缓冲区在调整尺寸时有意保留顶部实时生产者的几何视图，并可能裁剪纯样式溢出；历史区/非 ConPTY 重排以及备用屏幕矩形尺寸变更的行为各不相同。拉宽窗口后普通行尾空白缺失或溢出装饰被裁剪，不一定意味着解析器存在缺陷。参见[保留概念](concepts.md#空白格与保留语义)及[样式尾部测试](../../../crates/harbor-terminal/tests/conpty_styled_tail_resize.rs)。

在排查鼠标或输入问题时，请区分读取经典控制台记录的 Windows 应用与使用 `ENABLE_VIRTUAL_TERMINAL_INPUT` 读取 VT 字节的应用。两条输入路径会呈现截然不同的观测结果。在 `#171` 针对随包 ConPTY `1.24.260710001` 的实测探针中：

- ConPTY 面向 Harbor 的管道始终保持 UTF-8，并依据当前活跃的控制台代码页（如 `936`、`65001`、`437`）转换控制台句柄（`WriteConsoleA`/`ReadConsoleA`/`WriteFile`/`ReadFile`），即使在运行中执行 `chcp` 切换也是如此；而 `WriteConsoleW`/`ReadConsoleW` 保持 UTF-16/UTF-8。若应用在 `ConsoleOutputCP != 65001` 时输出 UTF-8 字节，或经由旧版 Windows PowerShell 5.1 管道重定向，则在到达 Harbor 解析器之前就会产生乱码（mojibake）。
- 在未启用 `ENABLE_VIRTUAL_TERMINAL_INPUT`（经典控制台输入）时，ConPTY 会将 Kitty `CSI u` 序列拆解为逐代码单元的合成 `vk=0` 字符 `KEY_EVENT` 记录，并将入站 APC 序列吞没并退化为 `0x5c`（`Alt+\`）。对于本地 `pwsh` / PSReadLine 等经典控制台应用，Harbor 支持会话持有的 ConPTY `win32-input-mode`（`CSI ? 9001 h/l`），使带修饰按键（例如 `Ctrl+Enter` 以带 `LEFT_CTRL_PRESSED` 的 `VK_RETURN`、`Shift+Enter` 以带 `SHIFT_PRESSED` 的 `VK_RETURN`）完整送达 `ReadConsoleInputW`。键盘编码优先级为 `Kitty keyboard > modifyOtherKeys (CSI > 4 ; Ps m) > win32-input-mode (?9001) > legacy`，因此主动协商 Kitty 或回退至 `modifyOtherKeys` 的应用不会被 ConPTY 会话级 `?9001h` 覆盖。Harbor 仅在**原生 Windows VT 输入（`ENABLE_VIRTUAL_TERMINAL_INPUT`）**与**直连 WSL** 上实现传输门控的 Kitty 键盘协议（标志 `1 | 2 | 4 | 8 | 16`）与静态直传 Kitty 图形协议（`t=d`、`m=0/1`、`f=24/32/100`、`o=z`、`a=q/t/T/p/d`、`q=0/1/2`）；经典控制台输入、`tmux`、未验证的 SSH 路径、`t=f/t/s`、动画及 Unicode 占位符均保持不受支持。

## WSL、SSH 与 tmux：路径区分而非笼统承诺

| 路径 | 可确认的事实 | 需单独验证的内容 |
| --- | --- | --- |
| 经由 ConPTY 的原生 Windows 子进程 | 当前已实现的实时后端。 | 具体应用版本、输入模式、字体/缩放、尺寸调整与宿主副作用表现。 |
| 从 Windows 会话启动的 WSL | 可通过 Windows 进程/ConPTY 路径访问客体系统内的应用。这并非 Harbor 原生 Linux PTY 后端。 | 发行版、区域设置（locale）、客体 `TERM`/terminfo、转发及输入/尺寸调整行为。 |
| 会话内运行的 SSH 客户端 | 远程输出依然是不可信终端输出，并经过客户端与传输链路。 | 远程 terminfo、协商环境、区域设置、客户端版本以及 OSC/查询转发情况。 |
| 客体或远程会话内的 tmux | Harbor 实现了终端应用常用的多项协议前提。 | tmux 虚拟终端声明、版本/配置以及外层/内层行为。未实现 DCS tmux 透传包装。 |
| 原生 Unix Harbor 进程 | [Unix PTY 源码](../../../crates/harbor-pty/src/unix.rs)明确将派生 Shell 拒绝为未实现。 | 未来后端以及目标平台特定的构建/运行验收；无头测试无法替代两者。 |

切勿仅凭 XTGETTCAP 就推断 tmux 兼容性：tmux 本身不会发出该查询，嵌套在其中的应用仍可能遭遇序列过滤或不受支持的透传包装。

如需执行有界的精确字节查询、terminfo 按键比对以及干净的 Vim 光标移动检查，请使用[能力协商探针与实时 ConPTY 宿主](../../../scripts/README.md#capability-negotiation-across-conpty-wsl-and-ssh)。外层与 tmux 内层结果彼此独立；仅被捕获但未断言的应答，以及未实际执行的 SSH 路径，均不构成兼容性通过证明。

## 跨环境分屏

[分屏工作区](../app/panes.md)可使用主动启用的当前上下文去请求新建独立的本地/WSL/直连 SSH Shell。遇到未知上下文或继承启动失败时，会回退并启动已验收的默认 Shell；出现回退结果并不证明已成功进入远程环境。Bash 集成脚本仅上报用户显式声明的目标，而非自动发现或验证它。本地 `pwsh` 的观测结论不能推及 WSL/SSH、tmux 或嵌套环境。受控的远程目标、正常的身份认证与预先显式安装的集成脚本仍然是运行时验收的前提条件。Harbor 不会自动安装集成脚本，也不会自动重放凭据、历史或环境快照。

## 按边界分类的故障排查

| 现象 | 首选检查项 | 避免做法 |
| --- | --- | --- |
| Shell 启动失败 | 精确的可执行文件路径/参数/cwd；完整匹配的 ConPTY 分发目录；启动错误信息与 CPU 架构。 | 随意替换系统 DLL 或反复更改 `TERM` 直到报错消失。 |
| 转义文本按字面字符打印出来 | 抓取受控生产者输出的原始字节；确认 ESC 为 `0x1b` 字节而非字面量 `\\x1b`；检查输出模式、换行与帧边界。 | 把不受支持载荷被安全消费当成已实现其语义。 |
| 颜色或下划线缺失 | 应用配置、客体/远程 terminfo、实际输出的 SGR 字节，再核对调色板/渲染器表现。对照受控 [VT 示例](vt.md#安全示例)。 | 依据强制启用真彩色的测试固件就宣称自动探测成功。 |
| 编辑器中光标或输入错误 | 当前应用光标/小键盘模式、结构化输入路由、IME 重复提交、过期视口坐标映射、传输层输入模式。 | 对同一次操作同时发送原始字节与 `TerminalEvent`。 |
| 鼠标变成局部选中或坐标偏移 | 追踪标志与编码标志、输入前排空队列输出、缩放与内容原点、单元格单位与物理像素单位、应用控制台/VT 模式。 | 把 `WheelPixel` 滚轮增量等同于 `?1016` 鼠标坐标。 |
| 画面冻结或显示过期 | 输出排空状态、`wake` 返回值、`ordinary_present_eligible`、宿主同步输出恢复截止时间、保留/实时几何以及确认调用。 | 为了掩盖调度器缺陷而强行清零 damage 或重置嵌套的 `?2026`。 |
| 调整尺寸时文本偏移或消失 | 实际接受的网格尺寸与 resize 返回错误、主/备用缓冲区状态、保留历史边界及既定尾部裁剪策略。 | 以为读取屏障确认就等于操作系统管道内所有字节都已排空。 |
| 剪贴板请求无反应 | 受支持的写入选区与编码、传递策略、活跃实时源及当前前台资格；确认弹窗生命周期与原生剪贴板副作用错误。 | 削弱权限校验或在日志中输出剪贴板原始内容。 |
| 链接或工作目录异常 | URI 元数据与本地路径差异、远程主机名、允许的协议方案与宿主授权。裸 `http://`/`https://` URL 仅限可见视口检测，需 Ctrl+悬停与 Ctrl+左键触发；显式 OSC 8 超链接保持直接左键点击且优先级更高。 | 自动把远程 `file:` URI 或 UNC 路径当作受信任的本地路径打开。 |
| 搜索结果过期 | 会话与查询门控、缓冲区代次、行凭证以及显式续读重基准/覆盖范围。 | 复用可见行坐标，或把部分扫描结果当作完整无匹配结论。 |

定位问题边界时请使用受控的公开测试文本。切勿将任意富含转义序列的日志粘贴到受信任终端中，也不要仅为了测试成帧就开启剪贴板或 URI 副作用。策略边界详见[安全边界](security.md)。

## 问题反馈要求

一份有用的问题报告应包含：代码修订号与脏工作区范围、构建特性、操作系统与架构、随包 ConPTY 版本、应用与 Shell 版本、完整传输链路、每一层的 `TERM` 值、相关配置、网格/字体/缩放参数、受控预期与实测字节或显示表现，以及最小复现步骤。请分别说明该问题是在直接无头输入、原生 ConPTY、WSL、SSH 还是 tmux 中复现。提交前请对隐私文本与 URI 脱敏，切勿附上剪贴板载荷或凭据信息。
