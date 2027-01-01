# VT 参考：已实现行为与刻意限制

[English](../../terminal/vt.md) | 简体中文

[终端核心](README.md) · [核心概念](concepts.md) · [嵌入指南](embedding.md) · **VT 参考** · [兼容性](compatibility.md) · [安全边界](security.md)

本参考文档说明常见的受支持转义序列、应答格式以及设计限制。实际应用表现同时取决于宿主、渲染器与传输链路；请参阅[兼容性](compatibility.md)。

## 记法与帧格式

- `ESC` = 字节 `0x1b`；`CSI` = `ESC [`；`OSC` = `ESC ]`；`DCS` = `ESC P`；`ST` = `ESC \`。
- 下文示例使用 7 位前导符与 UTF-8 文本。解析器提供了可选的 8 位 C1 控制符处理能力，但 `Terminal` 默认**不**启用。UTF-8 文本不构成将续接字节重新解释为 C1 控制符的依据。
- `Ps` 表示数值参数；`Pn` 通常表示计数。省略参数、显式传 `0` 以及冒号子参数在不同命令间语义各异，不可随意互换。
- OSC 接受 BEL 或 ST 结束。DCS/APC/PM/SOS 使用字符串帧边界；CAN/SUB 会取消未完成的序列。增量输入可以在任意位置分片，包括 UTF-8 序列、ESC 或 ST 内部。
- 对未知字符串家族执行有界消费属于**安全丢弃**，并不代表实现了其内部承载的功能。参见[资源限制](security.md#资源限制与非边界项)。

## 文本、光标与编辑

支持以下控制与编辑序列家族：

| 类别 | 常见线协议形式 | 契约与细节 |
| --- | --- | --- |
| 基础控制符 | BS, HT, LF/VT/FF, CR, SO/SI | 退格、制表符、换行、回车、字符集切换。BEL/ENQ 会被消费，但不在核心内产生响铃/应答副作用。 |
| 光标移动 | `CSI Pn A/B/C/D`, `E/F`, `G`, `H/f`, `d`；别名 `a/e` 与 HPA | 线协议中的行号与列号均从 1 开始；活动边距与原点模式会约束移动范围。 |
| 保存/恢复 | `ESC 7/8`, `CSI s/u`, `?1048 h/l` | 当启用左右边距模式时，`CSI s` 改为设置左右边距。 |
| 擦除 | `CSI Ps J/K`, `CSI Pn X`, 选择性 `CSI ? Ps J/K` | 擦除遵循当前的空白格与保护策略；显示擦除模式 `3` 处理回滚区。 |
| 字符编辑 | `CSI Pn @/P/b` | 插入、删除、重复字符。宽字符文本单元必须保持整单元不变式。 |
| 行编辑/滚动 | `CSI Pn L/M/S/T`, `ESC D/E/M` | 插入/删除行、滚动区域、IND/NEL/RI。 |
| 边距/制表位 | `CSI top;bottom r`, `CSI left;right s`, `ESC H`, `CSI Ps g`, `CSI Pn I/Z` | 滚动区域、左右边距、设置/清除制表位及前后制表跳转。 |
| 字符集/对齐 | `ESC (/)/*/+` 指定, `ESC N/O`, `ESC # 8` | 支持的字符集包含 DEC 图形集，但并非所有 ISO-2022 字符集。DECALN 用 `E` 填满可见网格。 |
| 矩形/保护 | `CSI ... $ z/{/x/v/r/t`, `CSI Ps " q` | DECERA/DECSERA/DECFRA/DECCRA/DECCARA/DECRARA；DECSCA 选择性擦除保护。 |
| 重置 | `ESC c`, `CSI ! p` | RIS 与 DECSTR 语义不同。不要假设软重置会清除会话元数据、调色板或嵌套的同步输出状态。 |

## 样式属性（SGR）与模式

SGR 支持基本色/高亮色/256 色/RGB 真彩色、粗体/亮度、斜体、反显、隐藏（conceal）、删除线、上划线以及现代下划线样式与颜色。典型形式包括 `31`、`38;5;n`、`38;2;r;g;b`、`4:0..5`、`58:2::r:g:b`、`24`、`59` 与 `0`（末尾接 `m`）。冒号形式与分号形式的颜色参数各自具有独立校验规则。存储 `blink` 等属性并不代表承诺文本闪烁动画契约。隐藏属性不会移除源文本。

| 模式 | 已实现用途 |
| --- | --- |
| 标准模式 `4`, `20` (`CSI Ps h/l`) | 插入模式与换行模式。 |
| 私有模式 `?1`, `?66`; `ESC =/>` | 应用光标键/小键盘状态及传统输入编码。 |
| 私有模式 `?6`, `?7`, `?25`, `?69` | 原点模式、自动换行、光标可见性、左右边距。 |
| 私有模式 `?47`, `?1047`, `?1048`, `?1049` | 备用缓冲区与光标保存家族；参见[缓冲区概念](concepts.md#主缓冲区与备用缓冲区)。 |
| 私有模式 `?1000`, `?1002`, `?1003` | 独立的按键/按键移动/任意移动鼠标追踪标志，生效优先级 `1003 > 1002 > 1000`。 |
| 私有模式 `?1005`, `?1015`, `?1006`, `?1016` | UTF-8、urxvt、SGR 单元格与 SGR 物理像素鼠标编码。生效优先级 `1016 > 1006 > 1015 > 1005 > 传统`。仅设置编码不会开启追踪。 |
| 私有模式 `?1004` | 边沿触发的焦点报告 `CSI I/O`；仅启用模式或重复观察到相同焦点不会发出多余序列。 |
| 私有模式 `?2004` | 仅在实际粘贴输入前后包裹括号粘贴（bracketed paste）帧边界。 |
| 私有模式 `?2026` | 嵌套式同步输出对普通呈现的抑制（不抑制解析）。超时恢复呈现由宿主负责。 |
| 私有模式 `?9001` | 会话持有的 ConPTY `win32-input-mode`（`CSI Vk ; Sc ; Uc ; Kd ; Cs ; 1 _`，含抬起事件以及 `ENHANCED_KEY` / 锁定键位）。在备用缓冲区切换与 `DECSTR` 期间保持，仅在 `RIS` 时清除。仅当 Kitty 键盘标志与 `modifyOtherKeys` 均未启用时生效。 |
| `CSI Ps SP q` | 光标形状与闪烁选择（DECSCUSR）。 |
| `CSI > 4 ; Ps m`, `CSI > 4 m`, `CSI ? 4 m` | 缓冲区局部 xterm `modifyOtherKeys`（`0` 关闭、`1` 特殊按键、`2` 除纯 Shift 文本外的带修饰按键；`CSI > 4 m` 重置为 `0`）。`CSI ? 4 m` 应答 `CSI > 4 ; <n> m`。在 `DECSTR` / `RIS` 时清除。 |
| `CSI > Ps u`, `CSI < Ps u`, `CSI = Ps;mode u`, `CSI ? u` | Kitty 键盘协议标志 `1 \| 2 \| 4 \| 8 \| 16`（消歧、报告事件类型、报告替代键、报告全部按键、报告关联文本）。缓冲区局部有界栈（主/备用缓冲区各容量 64，在 `RIS` / `DECSTR` 时重置）。受传输门控：仅在原生 Windows VT 输入（`ENABLE_VIRTUAL_TERMINAL_INPUT`）与直连 WSL 上验证通过；不支持经典控制台输入、`tmux` 与未验证的 SSH 路径。 |

键盘输入编码优先级为 `Kitty keyboard > modifyOtherKeys > win32-input-mode (?9001) > legacy`。

模式通过 `h/l` 设置与重置；不受支持的模式查询返回 unknown。未实现 `?9` 仅按下 X10 追踪；在受支持的追踪模式下使用传统 `CSI M` **编码**属于另一项能力。传统编码中超过 223 的坐标以及 UTF-8 编码中超过 2015 的坐标会被静默抑制，而非回绕。

## 查询与应答

| 请求 | 当前应答 / 限制 |
| --- | --- |
| `CSI 5 n` | `CSI 0 n`（状态正常）。 |
| `CSI 6 n`, `CSI ? 6 n` | 标准/私有 CPR，返回遵循当前原点/边距规则的 1 起始光标坐标。 |
| `CSI c` 或 `CSI 0 c`, `ESC Z` | Primary DA / DECID：`ESC [ ? 62 ; 6 ; 17 ; 22 ; 28 c`。 |
| `CSI > c` 或 `CSI > 0 c` | Secondary DA：`ESC [ > 1 ; 1 ; 0 c`。固定协议身份标识，而非应用构建版本号。 |
| `CSI Ps $ p`, `CSI ? Ps $ p` | DECRQM/DECRPM 模式状态查询；仅接受受支持的请求格式。 |
| `DCS $ q Pt ST` | DECRQSS，支持已实现的 SGR、滚动/边距、光标样式与保护状态字符串；不返回任意终端状态。 |
| `DCS + q hex-names ST` | XTGETTCAP 注册表：`TN=xterm-256color`、`RGB=8/8/8`、数值型 `Co/colors=256`、数值型 `U8=1`，以及仅名称布尔值小写 `u8` 与 `Su`。未知或畸形名称将被跳过；无匹配或溢出时产生定义好的失败帧。 |
| `CSI ? u` | 查询当前缓冲区的 Kitty 键盘有效标志：`CSI ? <flags> u`（`flags` 取值 `0..=31`）。 |
| `CSI ? 4 m` | 查询当前缓冲区的 xterm `modifyOtherKeys`（`XTQMODKEYS`）：`CSI > 4 ; <level> m`（`level` 取值 `0..=2`）。 |

Tertiary DA（`CSI = c`）与 XTVERSION（`CSI > q` / `CSI > 0 q`）刻意不产生任何应答；尽管支持 Kitty 键盘与静态图形扩展，Harbor 并不宣称 Kitty 或 Ghostty 终端身份与版本。数值型 XTGETTCAP 值是先转为十进制文本再进行十六进制编码（`Co=256` → `436F=323536`，`U8=1` → `5538=31`），而非仅名称布尔值。大写 `U8` 控制 UTF-8 区域下优先使用 Unicode 制表符而非 ACS 线条字符；传统小写 `u8` 与之不同，且在 ncurses 中存在已知命名冲突。多名称查询的处理行为与 xterm 遇到首个未知项即停止的方式不同。它不是完整的 terminfo 数据库。

应答属于字节输出，**而非** `TerminalOutputEvent` 事件值。在带队列的实时/自定义 I/O 路径中，会话会从 `Screen` 排空应答并写入输入端点。直接调用 `Terminal::put_bytes`/`process_output` 仅执行解析，不实现外部应答传输。较底层的解析器/屏幕集成方可以调用 `Screen::drain_replies` 排空应答，但同时也必须自行处理缓冲区切换和其他所有集成义务。当前的 `Terminal` 门面类型不提供直接排空应答的公开方法。参见 [I/O 应答处理](../../../crates/harbor-terminal/src/io.rs)。

## OSC 与字符串家族

| 家族 | 已实现语义 / 边界 |
| --- | --- |
| OSC `0/1/2` | 经校验的标题变更/重置事件。核心内部不执行原生窗口标题修改。 |
| OSC `4/104` | 会话持有的索引调色板设置/查询/重置。畸形请求不会产生部分修改；合法操作按顺序执行。 |
| OSC `10/11/12`, `110/111/112` | 默认前景色/背景色/光标 RGB 设置/查询与显式重置。设置保留配置的透明度（alpha）；查询应答保持与请求相同的 BEL/ST 结束符。 |
| OSC `7` | 经校验的工作目录 URI 元数据，而非 chdir 或文件系统权限。宿主校验拒绝远程/UNC/路径遍历/映射网络盘形式，允许受控本地重解析点（OneDrive/Junction/符号链接，经 `GetFinalPathNameByHandleW` 与句柄身份校验确认仍位于本地 DOS 卷），并通过 `harbor_pty::local_directory` 固定规范祖先目录句柄（同时保留逻辑路径用于面向用户的命名与展示）。可与 `OSC 9;9` 原生配合，无需 `scripts/shell/harbor-project.ps1` 或修改用户配置文件。 |
| OSC `9;9` | Windows 标准工作目录上报（`OSC 9;9;<path>`，`BEL`/`ST` 终止）。接受不带引号或成对外层双引号包裹的 Windows 盘符绝对路径（原始 UTF-8，不做百分号解码，保留路径内分号；将 `\` 归一化为 `/` 并补前导 `/`）、单前导 `/` 的 POSIX 绝对路径，以及仅白名单放行的 WSL UNC 路径（`\\wsl.localhost\<distro>\...` / `\\wsl$\<distro>\...`，仅用于 `wsl.exe --cd` 分屏继承），上限 `2048` 字节。空载荷 `OSC 9;9;` 触发工作目录重置；裸 `OSC 9;9`、`OSC 9;9;""`、畸形、超长、含控制字符、非法 UTF-8、未闭合/内嵌引号、相对路径、盘符相对路径、非 WSL UNC 与 Win32 设备/扩展路径会被直接忽略，且**绝不**回退为 `OSC 9` 通知。与 `OSC 7` 共享会话 `working_directory`（后到达的有效上报覆盖前者；`RIS` 重置）；WSL UNC 绝不会被视为 Win32 本地目录。 |
| OSC `8` | 有界的单元格关联超链接。解析与渲染绝不会打开或拉取 URI 目标。 |
| OSC `52` | 仅支持有界 UTF-8 系统剪贴板**写入请求**子集；不支持读取、非系统选区或由终端直接访问操作系统剪贴板。 |
| OSC `133` | 主屏幕上的提示符/命令标记 A/B/C/D 及可选退出码（有界 `256` 条记录的 `ContentAnchor` 追踪器）；驱动 `PreviousPrompt`/`NextPrompt` 导航、可点击的滚动条通过/失败命令标记（存在回滚历史时复用终端主题 ANSI 绿/红渲染，重叠时优先失败标记）、双向失败命令跳转（`shell.previous-failed-command` / `shell.next-failed-command`）、已完成命令执行耗时追踪（基于 `OSC 133;C` 到 `D` 计算，运行中无定时重绘，紧凑 `<1ms`/`ms`/`s`/`m s`/`h m` 格式，v1 无新增配置项）并以非侵占式右对齐终端层胶囊显示在可见提示符行与粘性提示符头右侧（复用当前终端主题、避让滚动条并在内容接近时自动隐藏，不改变 PTY 网格行列或复制文本）及标签栏 Tooltip、回滚时可点击的粘性提示符头（终端层叠加最多 2 行主缓冲区提示符并保留 ANSI 与字体样式，仅在滚动查看某命令输出内部时显示并共享 `focused_command_id`，备用屏幕、`view_offset == 0`、过矮视口或无 OSC 133 的普通 Shell 下自动隐藏）、按非换行语义提取的 `CopyCommandOutput` 以及状态元数据，既不执行命令，也不跨备用屏幕泄露。Harbor 默认为交互式 `pwsh.exe`/`powershell.exe`、`cmd.exe`（仅 `OSC 9;9`）、WSL（`bash`/`zsh`/`fish`）与 Git Bash 自动注入内置 `OSC 9;9` / `OSC 7` / `OSC 133` 上报（不修改用户配置文件）；可通过 `[shell].integration = false` 关闭或使用 `[profiles.<id>].integration` 按配置覆盖。 |
| OSC `9;4` | 进度指示器状态 `0`（隐藏）、`1`（正常）、`2`（错误）、`3`（不确定）与 `4`（暂停），附带可选 `0..=100` 整数百分比。畸形 `9;4;...` 载荷会被直接忽略，绝不会回退为 `OSC 9` 通知。驱动 `tab_rail` 紧凑进度条及活动窗格的 Windows 任务栏 `ITaskbarList3` 进度；`RIS` 与会话退出会重置为 `0`。 |
| OSC `9` / OSC `777;notify` | 有界且不含控制字符的 UTF-8 终端通知（`OSC 9;<message>` 排除 `9;4;...` 与 `9;9;...`，上限 `1024` 字节；`OSC 777;notify;<title>;<body>` 标题上限 `256` 字节、正文上限 `1024` 字节并保留正文中的分号）。非法、超长或含控制字符的载荷会被直接忽略。服务端实施滑动窗口限流（单会话 `3 / 5s`，全局 `10 / 5s`）。前台且聚焦窗格仅显示不抢占焦点的应用内 `NotificationCard`；后台/分离或非聚焦窗格通过 `Shell_NotifyIconW`（`NIF_INFO`）系统托盘气泡通知，点击气泡可唤醒并聚焦源窗格。 |
| OSC `777;harbor;1` | 有界的可选环境/当前目录/Agent 元数据；参见[线协议边界](../../../scripts/shell/README.md#protocol-and-verification-boundary)。与 `OSC 777;notify;...` 共存。解析本身无副作用；仅当用户显式触发分屏、保存预设或启动操作时才会使用。声明的 WSL/SSH 目标不代表经验证的远程身份。 |
| OSC `7501` | 严格白名单程序状态 `OSC 7501;<state>[;<message>]`，仅接受 `running`、`waiting_input`、`idle` 或 `error`，可选不含控制字符的 UTF-8 消息（上限 `256` 字节）。未知状态或畸形载荷会被直接忽略。在 `tab_rail` 上优先于 `OSC 133` 徽章显示，在 `idle`、`RIS` 或会话退出时回退至 `OSC 133`。多窗格标签页与标签组按严重度汇总：`waiting_input` > `error` > `running` > `idle`。 |
| OSC `7577` | 面向本地 Windows 会话的程序恢复协议（v0.6，`OSC 7577 ; body ST`，`BEL`/`ST` 终止）。使用每 PTY 独立 CSPRNG 生成的 `OSC7577_TOKEN` 与纯小写十六进制 **`SHA-256(body_before_mac + ":" + token)`**（非 RFC 2104 HMAC）校验，`mac` 必须为最后一个键。强制执行 `±60s` 时钟窗口、按 `pid` 单调时间戳、严格键/Base64/UTF-8/控制字符/Windows 绝对路径与裸命令名/`need` 校验，复用 `4096` 字节普通 OSC 上限（支持 `>= 64` 个 `argv` 元素）。`mac`/时间/回退/截断/`?` 失败会被**忽略**且不影响既有记录；通过 `mac` 与时间校验后的语法/语义错误会被**拒绝**并清除该 `pid` 的全部记录。未认证的 `RIS`、`DECSTR`、备用屏幕切换、擦除与 `OSC 133` 绝不会清除恢复记录；仅在收到已认证 `clear=1`、拥有者进程退出（保留约 2s 宽限期）或用户主动关闭标签/窗格时清除。 |
| `APC G` (`ESC _ G ... ST`) | 受传输门控的静态 Kitty 图形子集：直传（`t=d`）、分块（`m=0/1`）、`f=24`/`32`/`100`、`o=z`（zlib 压缩）、`a=q/t/T/p/d`、`q=0/1/2`，以及两个 Z 轴层带（`z < 0` 位于文本下方，`z >= 0` 位于文本上方）。流式 Kitty APC 路径绕过 `4096` 字节上限，同时强制执行单图 `16 MiB` 编码载荷 / `4096x4096` 尺寸 / `16 MiB` 解码 RGBA、单会话 `64 MiB` / `128` 张图像 / `256` 个放置实例（LRU）以及前端 `128 MiB` GPU 显存 LRU 预算。主屏幕放置跟随逻辑行锚点；备用屏幕放置相互隔离并在退出时清除。拒绝不经宿主文件权限的 `t=f/t/s`。仅在原生 Windows VT 输入（`ENABLE_VIRTUAL_TERMINAL_INPUT`）与直连 WSL 上验证通过。 |
| 其他 DCS/APC/PM/SOS | 帧界定/丢弃路径（`MAX_STRING_BYTES = 4096`）不实现 Sixel、任意透传或非图形 APC 命令。 |

## 安全示例

以下字节序列使用受控文本，可直接喂给[无头示例程序](README.md#最小无头模式示例)中的 `Terminal::put_bytes`。切勿在生产交互式会话中喂入实验性序列；光标、擦除与备用缓冲区命令会修改其显示状态。

```rust
use harbor_terminal::Terminal;

fn main() {
    let mut terminal = Terminal::new_headless(3, 20);
    terminal.put_bytes(b"\x1b[31mred\x1b[0m");
    assert_eq!(terminal.screen().cell(0, 0).raw_text(), "r");

    // CUP 移动至第 2 行第 3 列，随后输出普通源文本。
    terminal.put_bytes(b"\x1b[2;3Hok");
    assert_eq!(terminal.snapshot().cell_char(1, 2), 'o');

    // 带独立 RGB 下划线颜色的波浪下划线。
    terminal.put_bytes(b"\x1b[3;1H\x1b[4:3;58:2::255:80:80mcurve\x1b[0m");
    assert_eq!(terminal.snapshot().cell_char(2, 0), 'c');
}
```

纯线协议查询示例（需要实际具备读取应答能力的传输链路，而非上方的直接无头注入）：

```text
send:    ESC [ 6 n
receive: ESC [ row ; col R

send:    ESC P + q 544E ESC \        # 十六进制 "TN"
receive: ESC P 1 + r 544E=787465726D2D323536636F6C6F72 ESC \
```

## 不支持的特性

以下特性不属于当前支持契约：Kitty 图形非直传模式（`t=f`、`t=t`、`t=s`）、动画帧、相对位置/Unicode 占位符、Sixel 渲染、iTerm 风格 OSC 1337 文件/图像传输、OSC 52 剪贴板读取、tmux DCS 透传包装以及宽泛的窗口操纵控制序列。Kitty 键盘协议与静态 Kitty 图形协议均严格门控于原生 Windows VT 输入（`ENABLE_VIRTUAL_TERMINAL_INPUT`）与直连 WSL；明确排除经典控制台输入（`!ENABLE_VIRTUAL_TERMINAL_INPUT`）、`tmux` 与未验证的 SSH 路径。合法成帧载荷被安全丢弃，不代表返回了正面的能力确认。复杂脚本塑形与字体连字同样位于当前文本契约之外。切勿因 Kitty 键盘/图形或其他现代扩展可用而对外宣称 Kitty/Ghostty 终端身份。
