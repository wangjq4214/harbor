# 配置参考

[English](../../app/configuration.md) | 简体中文

[应用指南](README.md) · [命令 ID 与绑定语法](commands.md) · [故障排查](troubleshooting.md)

Harbor 使用 TOML 格式配置。可以从[示例配置文件](../../../config.example.toml)或文末精简示例入手；示例文件包含若干自定义项，并非单纯等价于出厂默认值。

## 配置文件位置

| 启动模式 | 选中的配置文件 |
| --- | --- |
| MSI 安装或未标记的可执行文件 | `~/.harbor/config.toml`（`~` 为当前用户的家目录） |
| 同目录存在 `harbor.portable` **文件**的可执行文件 | 与该可执行文件同目录的 `config.toml` |

配置路径在启动时确定一次，并持续用于文件监听、手动重载与诊断报告。新增或移除 `harbor.portable` 标记后需要重启 Harbor 才会切换模式。当前工作目录或活动 Shell 所在目录均不会影响配置文件选择。便携模式下若文件缺失或无效，**不会**回退读取 `~/.harbor/config.toml`。Harbor 的配置加载器不会自动新建目录，也不会自动生成或覆盖用户的配置文件。便携模式仅隔离配置，不隔离日志文件位置；详见[发布指南](releases.md)。

## 启动与热重载行为差异

| 条件 | 启动阶段 | 手动或监听热重载 |
| --- | --- | --- |
| 文件不存在 | 使用完整默认配置，不报错误 | 静默保留当前已接受配置，不重置为默认 |
| 文件不可读或 TOML 语法错误 | 使用完整默认配置并记录诊断信息 | 拒绝整份候选配置 |
| 已识别的常规字段值无效 | 仅恢复该字段（或所属区块），保留其他合法字段 | 拒绝整份候选配置（即使其他更改合法） |
| 任意配色 / 调色板字段无效 | 恢复**整套**内置默认调色板 | 拒绝整份候选配置 |
| 快捷键绑定格式、ID、键名无效，或存在重复/冲突 | 恢复**全部**默认应用快捷键 | 拒绝整份候选配置 |
| 未知的常规表或键 | 发出警告并忽略 | 发出警告并忽略；其余合法配置可被接受 |

绑定记录或命令表内部出现未知字段属于错误而非忽略项。一次有效热重载是一次**整份配置替换**，而非与旧文件合并：从 TOML 中删除某个选项会恢复其默认或继承值。

Harbor 默认监听所选配置文件并对连续保存做防抖合并，未完成保存的中间错误不会破坏当前生效配置。以完全相同的字节重写文件不会再次触发重载；若热重载失败，修改后保存或按 `Ctrl+Shift+R` 重试。

### 生效时机

| 配置项 | 生效方式 |
| --- | --- |
| `appearance.*`、`cursor.*`、`history.*`、`font.*`、`colors.*`、`keybindings.*` | **即时热生效**，作用于适用的既有及未来会话/界面资源 |
| `shells.<id>.*` | 供 `[shell]` 与 `[profiles.<id>]` 复用的目录；重载后仅作用于**新建会话**；不直接出现在配置选择器中 |
| `shell.shell`、`shell.program`、`shell.args`、`shell.extra_args`、`shell.environment`、`shell.directory`、`shell.integration` | 影响首次启动子进程，重载后仅作用于**新建会话**；已有子进程保持不变 |
| `profiles.<id>.*` | 仅更新**命名启动策略**及共享选择器；不影响普通启动或已有会话；Quick Save 通过显式确认写入或更新条目 |
| `clipboard.osc52_write` | **需要重启**（对运行中进程的新建标签页亦如此） |
| `clipboard.paste_image_path` | **即时热生效**，作用于后续 `terminal.paste` 操作 |
| `gpu.preference` | **需要重启客户端窗口**（在 `harbor.exe` 创建窗口时生效；热重载时原子校验，无需重启 `harbor-server`） |
| `editor.program`、`editor.args` | **即时热生效**，作用于后续 `shell.open-output-in-editor` 操作 |
| `workspace.restore_session` | 冷启动恢复；运行中热切换为开启时会标记当前布局待持久化，切换为关闭会取消待写入任务 |
| 便携标记 `harbor.portable` 变更 | **需要重启**（非 TOML 配置项） |

`[font]` 与 `[font.ui]` 的热更新相互独立，且均不会重启 Shell。终端字体变更会重建终端渲染资源与网格度量（调整尺寸可能触发主缓冲区重排或备用屏幕裁切，历史缓冲保持有界上限）；UI 字体变更仅更新界面控件渲染与布局（终端视口仅在界面边框尺寸变化时随常规布局调整）。

## 字体选项

终端内容区使用顶层 `[font]`；应用 UI / Chrome（标签栏、命令面板、搜索栏、通知、弹窗）使用 `[font.ui]`：

| 选项 | 类型与允许范围 | 默认值 | 启动无效值恢复 |
| --- | --- | --- | --- |
| `font.family` | 去除首尾空白且不含 NUL 的非空字体族名称（系统字体族名，而非字体文件路径） | 省略：由 Windows 选择等宽主字体 | 系统默认选择 |
| `font.size` | 有限整数或浮点数，闭区间 **6–144**（逻辑 dp，随显示器 DPI 缩放） | `16.0` | `16.0` |
| `font.fallback` | 去除首尾空白且不含 NUL 的非空字符串数组（有序回退字体族） | `[]` | `[]` |
| `font.ui.family` | 去除首尾空白且不含 NUL 的非空系统 UI 字体族名称 | 省略：使用系统默认 UI 主字体 | 系统默认 UI 选择 |
| `font.ui.size` | 有限整数或浮点数，闭区间 **8–32**（逻辑 dp） | `14.0` | `14.0` |
| `font.ui.fallback` | 去除首尾空白且不含 NUL 的非空字符串数组（有序回退字体族） | `[]` | `[]` |

两个区域的缺字解析顺序一致：配置的主字体族（省略时为系统默认）→ 按顺序查找配置的 `fallback` 列表（重复项按首次出现顺序去重）→ DirectWrite 系统默认回退。省略 `font.ui.family` 仅配置 `font.ui.fallback` 时，会在保留系统默认 UI 主字体的前提下补充回退字形（例如标签页标题中的 Nerd Font 图标）。

语法、类型、结构或范围错误在启动阶段按字段独立恢复，在热重载阶段整份原子拒绝。`family` 或 `fallback` 中本机未安装的字体族名只会产生 warning 并被跳过，不会阻断启动或热重载，便于跨机器复用同一份回退列表。缺字回退字体独立于主网格度量。目前不支持直接指定字体文件路径或 profile 级字体覆盖。

## 光标选项

顶层 `[cursor]` 独立于应用界面 `[appearance]`，用于配置终端默认光标样式与非聚焦表现：

| 选项 | 类型与允许范围 | 默认值 | 启动无效值恢复 |
| --- | --- | --- | --- |
| `cursor.shape` | `"block"`、`"underline"` 或 `"bar"` | `"block"` | `"block"` |
| `cursor.blink` | 布尔值（`true` 或 `false`） | `true` | `true` |
| `cursor.unfocused` | `"hidden"` 或 `"hollow"` | `"hidden"` | `"hidden"` |

`[cursor]` 下的未知字段视为错误。启动阶段按字段独立恢复默认并输出诊断信息；手动与监听热重载阶段会整份原子拒绝无效候选配置。

与终端配色（`OSC 10/11/12`）一致，光标样式采用“默认基线 + 显式覆盖”模型：

- 新会话以配置的 `cursor.shape` 和 `cursor.blink` 初始化，且无显式覆盖。
- `DECSCUSR 1–6`（`CSI 1..=6 SP q`）设置应用或 Shell 的显式覆盖。
- `DECSCUSR 0`（`CSI 0 SP q`）、省略参数的 `CSI SP q` 以及 `RIS`（`ESC c`）均会清除显式覆盖并恢复用户配置的 `cursor.shape` 与 `cursor.blink`。
- 热重载会更新活动缓冲区及已暂存/停靠的主、备用缓冲区的重置基线：未处于 `DECSCUSR 1–6` 覆盖中的缓冲区立即采用新基线；存在显式覆盖的缓冲区保持当前样式，直到收到 `DECSCUSR 0`、`CSI SP q` 或 `RIS`。
- `DECRQSS`（`DCS $ q SP q ST`）报告当前实际生效光标样式对应的规范 `1–6` 编号。
- `cursor.unfocused = "hollow"` 在非聚焦窗格中绘制常亮（不闪烁）的空心轮廓框，且不调度空闲闪烁唤醒；`"hidden"` 保持非聚焦时隐藏光标。

## 显卡选项

顶层 `[gpu]` 用于配置 `harbor.exe` 客户端窗口启动时的 GPU 适配器选择策略：

| 选项 | 类型与允许范围 | 默认值 | 启动无效值恢复 |
| --- | --- | --- | --- |
| `gpu.preference` | `"auto"`、`"low-power"` 或 `"high-performance"` | `"auto"` | `"auto"` |

- `"auto"`（默认）在 Windows DX12 下优先采用 DXGI 显示器输出归属匹配：检查窗口所在显示器并选用直接驱动该显示器的兼容硬件适配器（在核显驱动的内屏上保持使用核显以避免唤醒独显，在独显直连显示器上直接选用独显以消除跨卡拷贝）。若无匹配的硬件输出（例如虚拟显示器或 RDP），则按顺序回退至系统默认硬件选择与软件渲染（WARP）。
- `"low-power"` 与 `"high-performance"` 显式请求低功耗核显或高性能独显，并在不可用时安全回退。
- 环境变量 `HARBOR_GPU_PREFERENCE`（支持 `auto`、`low-power`、`high-performance`，不区分大小写）优先级高于 `config.toml`；若环境变量值无效，则记录警告并回退到 `config.toml`。
- `[gpu]` 下的未知字段视为错误。启动阶段按字段独立恢复默认；热重载阶段整份原子校验，并在下次创建 `harbor.exe` 窗口时生效（不支持运行中跨屏拖拽热切换 GPU）。

## 历史记录上限

| 选项 | 类型与允许范围 | 默认值 | 启动无效值恢复 |
| --- | --- | --- | --- |
| `history.max_rows` | 整数，闭区间 **0–16000**（物理历史行数） | `4000` | `4000` |
| `history.max_bytes` | 整数，闭区间 **0–16777216**（UTF-8 源文本字节数） | `4194304`（4 MiB） | `4194304` |

两个上限均为**单会话独立计算**，不跨标签页共享。设为 `0` 表示不允许历史回滚（而非无限）。负数、小数、类型错误或超限值均属无效。启动阶段按字段独立恢复，热重载阶段整份拒绝。

仅计入主缓冲区历史（包括切换到备用屏幕时暂存的主缓冲区历史）；当前可见视口与备用屏幕文本不计入其中。字节统计包含多字节字符、已接收的组合标记/变体选择符/ZWJ 后缀和保留空格，不计入宽字符占位或行尾未写填充。该数值**不等于实际分配内存**：网格元数据、临时准备缓冲、原生字体与 GPU 资源另行计算（校准依据见 [ADR 0075（英文）](../../../.grimoire/adr/0075-calibrated-history-and-text-unit-limits.md)）。

当超出任一上限时，将从**最旧的完整物理行**开始逐行淘汰，直到同时满足两项限制；不会为了凑字节数而截断多单元格文本单元。新输出与主缓冲区尺寸重排均受此上限约束，因此窗口缩窄或放大字号也可能在不产生新输出的情况下触发淘汰。热重载调小上限会立即执行淘汰且无法通过后续调大恢复已丢弃内容。

## 可复用 Shell 定义

在 `[shells.<id>]` 中集中定义常用 Shell，再由 `[shell]` 或 `[profiles.<id>]` 通过 `shell = "<id>"` 显式引用：

```toml
[shells.pwsh]
program = "pwsh.exe"
args = ["-NoLogo"]

[shells.pwsh.environment]
HARBOR_SHELL_BASE = "1"
```

表键 `<id>` 与命名配置 ID 规则一致：非空 ASCII 字母、数字、`_` 与 `-`。

| 选项 | 类型与允许范围 | 默认值 | 启动无效值恢复 |
| --- | --- | --- | --- |
| `shells.<id>.program` | 去除首尾空白后非空、不含 NUL 的可执行文件名/路径（**必填**） | — | 排除该定义并输出诊断错误 |
| `shells.<id>.args` | 不含 NUL 的字符串数组 | `[]` | 排除该定义并输出诊断错误 |
| `shells.<id>.environment` | 符合下述规则的字面量字符串映射表 | 空表 | 排除该定义并输出诊断错误 |

- `[shells.<id>]` 禁止设置 `directory`（工作目录仅归启动配置所有），禁止链式引用 `shell`，出现任意未知字段均视为错误。
- 无效的 `[shells.<id>]` 在启动阶段会被排除并输出不含敏感值的诊断；在手动或监听热重载阶段会**整份拒绝**候选配置。
- `[shells.<id>]` 仅作为可复用定义目录，**不会**直接出现在配置选择器（Profile Chooser）中；如需快速启动项，请定义引用 `shell = "<id>"` 的 `[profiles.<id>]`。

## Shell 启动选项

| 选项 | 类型与允许范围 | 默认值 | 启动无效值恢复 |
| --- | --- | --- | --- |
| `shell.shell` | 引用 `[shells.<id>]` 的合法 ID；与 `shell.program` 互斥 | 省略：使用 `shell.program` 或平台默认回退 | 平台默认回退（`program = None`、`args = []`），保留有效的 `directory` 与 `environment` |
| `shell.program` | 去除首尾空白后非空的可执行文件名/路径；与 `shell.shell` 互斥 | 省略：平台默认 Shell 回退序列 | 平台默认回退 |
| `shell.args` | 字符串数组，逐参数传递给子进程；引用 `shell` 时完全替换 `shells.<id>.args`（`[]` 清空） | `[]`（引用 `shell` 时继承 `shells.<id>.args`） | 无参数 |
| `shell.extra_args` | 追加到 `shells.<id>.args` 末尾的字符串数组；须搭配 `shell.shell` 且与 `shell.args` 互斥 | 省略 | 忽略 `extra_args`（若与 `args` 冲突则置空参数） |
| `shell.environment` | 字符串到字符串映射表（规则见下）；引用 `shell` 时覆盖/扩展 `shells.<id>.environment` | 在继承环境（或 Shell 基础环境）上覆盖，保留受保护的 `TERM` | 丢弃整张无效表，保留继承环境与 `TERM` |
| `shell.directory` | 不含 NUL 的非空路径（支持 `~` / `~/...` / `~\...` 展开为用户主目录），必须解析为可访问的已存在目录 | 省略：用户主目录 `~`（不可用时兜底为 Harbor 进程目录） | 默认目录（`~` 或进程目录兜底） |
| `shell.integration` | 布尔值（`true` / `false`），控制是否为 `pwsh`/`powershell.exe`、`cmd.exe`、WSL（`bash`/`zsh`/`fish`）与 Git Bash 自动注入 Shell 集成（不修改用户配置文件） | `true` | 启动时回退为 `true` 并报告诊断；热重载时原子拒绝 |
| `shell.exit_behavior` | 字符串：`"close"`、`"hold"` 或 `"hold_on_error"`，控制窗格进程退出后自动关闭还是保留输出并支持一键重启 | `"close"` | 启动时回退为 `"close"` 并报告诊断；热重载时原子拒绝 |

若指定的 `shell.program`（直接配置或从 `[shells.<id>]` 解析而来）启动失败，Harbor 会不带其 `shell.args` 回退尝试默认 Shell（`LegacyFallback`）。仅配置 `shell.args` 而未配置 `shell.program` 时，参数会传递给选中的默认 Shell。默认顺序见[快速入门](getting-started.md#1-在-windows-上启动)。

环境变量覆盖仅作用于新建子 Shell，不影响 Harbor 自身或已运行会话。子进程默认注入 `TERM_PROGRAM=Harbor` 与 `TERM_PROGRAM_VERSION`（会覆盖从父终端继承的值），可通过 `[shells.<id>.environment]`、`[shell.environment]` 或 `[profiles.*.environment]` 显式覆盖；`TERM` 固定保持为 `xterm-256color`（不区分键名大小写）。Windows 环境变量名不区分大小写，同一张映射表内存在大小写冲突的重复键会拒绝整张表。当启动配置引用 `[shells.<id>]` 时，启动层 `environment` 会扩展并覆盖基础 Shell 的 `environment`：在 Windows 上跨层按大小写不敏感匹配，并以启动层的键名与值替换基础层旧键，避免产生重复键。变量名不可为空或包含 `=`/NUL，值不可包含 NUL；空字符串表示设为空值而非删除继承变量。`$VAR`、`%VAR%` 与 Shell 表达式均按字面量传递。

`shell.directory` 支持前导 `~`、`~/...` 与 `~\...` 展开为当前用户主目录（不展开 `~user`）；其余相对路径相对于**当前选中配置文件的父目录**解析，而不是 Harbor 启动目录、活动标签页目录或 OSC 7 元数据。除此之外路径按字面量处理，不进行环境变量或 Shell 展开。如果目标目录不存在，新建会话将失败并保留现有会话不受影响。

## 命名配置启动契约

命名配置（Named profiles）用于定义可复用的启动预设。可通过标签栏的 **New from profile…** 或命令面板中的 **New session from profile…** 打开二级选择器启动；普通启动与 `Ctrl+T` 仍使用 `[shell]`。如需将正在运行的会话保存为可复用配置，可在命令面板（`Ctrl+Shift+P`）运行 Quick Save，在摘要预览页确认后写入 `config.toml`。

```toml
[profiles.work]
name = "Work"
program = "pwsh.exe"
args = ["-NoLogo", "-NoProfile"]
directory = "projects" # 已存在的目录，相对当前配置文件解析

[profiles.work.environment]
HARBOR_EXAMPLE = "literal value"
```

表键 `work` 为稳定 ID（非空 ASCII 字母、数字、`_` 与 `-`）；修改显示名 `name` 不会改变稳定 ID。`name` 为必填项，且显示名不可为空、含控制字符或与其他配置重复（区分大小写）；同时须在 `program` 与 `shell = "<id>"` 中**二选一**（互斥）。引用 `shell` 时：同时省略 `args` 与 `extra_args` 则沿用 `shells.<id>.args`；`args = [...]` 完全替换（`[]` 清空）；`extra_args = [...]` 追加到末尾（`args` 与 `extra_args` 互斥，未设置 `shell` 时使用 `extra_args` 会报错）。`directory` 与 `environment` 沿用上述字段规则（包括跨层启动层覆盖基础层环境变量、以及 `~` / `~/...` / `~\...` 展开；项目预设目录不展开 `~`）。可选的 `integration`（`true` / `false`）可为单个配置覆盖 `[shell].integration`（省略时继承 `[shell].integration`；`[shells.<id>]` 不支持 `integration`）。可选的 `exit_behavior`（`"close"`、`"hold"` 或 `"hold_on_error"`）可为单个配置覆盖 `[shell].exit_behavior`（省略时继承 `[shell].exit_behavior`）；热重载仅对后续退出的会话生效，不会追溯关闭已保留的窗格。项目预设（`[profiles.<id>.project]`）禁止使用 `shell` 与 `extra_args`，且启动时跳过自动集成注入；Quick Save 继续写入自包含的独立配置并保留 `[shells]` 表与注释。命名配置不继承其他 `[shell]` 启动字段或其他配置；出现不支持的字段视为错误。

任意无效命名配置会导致启动时跳过该配置并产生诊断提示，而在热重载时则会拒绝整份候选配置。启动目录解析优先级为：显式传入的绝对启动目录 → 配置的 `directory` → 所属标签组的 `default_directory`（在标签组内新建时） → 可用的本地源会话 `OSC 9;9` / `OSC 7` 目录 → 用户主目录 `~`（仅在主目录不可用时兜底为 Harbor 进程目录）。显式或配置的目录无效时直接报错，不静默回退；可执行文件启动失败也不会启动替代 Shell。

关于 `OSC 9;9` 与 `OSC 7`：这是由 Host 显式执行的策略，而非由解析器驱动 `chdir`。Host 仅接受本机磁盘路径（空主机名、`localhost` 或本机计算机名），允许受控本地重解析点（OneDrive 云占位符、本地 Junction 与符号链接，经 `GetFinalPathNameByHandleW` 与句柄身份校验确认仍位于非映射盘的本地 DOS 卷），同时保留校验前的逻辑路径供悬停建组命名等面向用户的展示使用；拒绝远程主机、非 WSL UNC/设备路径与网络映射驱动器（`resume-records.json` 状态文件仍严格拒绝重解析点）。白名单内的 `\\wsl.localhost\<distro>[...]` / `\\wsl$\<distro>[...]` 路径仅用于 `wsl.exe --cd` 分屏继承（绝不作为 Win32 本地目录），WSL `OSC 7` Linux 绝对路径接受空主机名、`localhost` 与本机计算机名。`OSC 7` 不对已完成解码的路径做二次百分号解码，`OSC 9;9` 按原始 UTF-8 解析（可选成对外层双引号，不做百分号解码）。Harbor 绝不会自动改写用户的 PowerShell/bash 配置文件，也不强制要求加载 `scripts/shell/harbor-project.ps1`。

## 应用外观

| 选项 | 类型 / 可选值 | 默认值 | 启动无效值恢复 |
| --- | --- | --- | --- |
| `appearance.mode` | 字符串：`"system"`、`"dark"`、`"light"`、`"high-contrast"` | `"system"` | `"system"` |
| `appearance.reduced_transparency` | 字符串 `"system"` 或布尔值（`true` / `false`） | `"system"` | `"system"` |
| `appearance.reduced_motion` | 字符串 `"system"` 或布尔值（`true` / `false`） | `"system"` | `"system"` |

`[appearance]` 用于配置内置应用界面外观预设（`system` 跟随 Windows 浅/深色应用模式与高对比度、`dark` 冰川深色玻璃、`light` 浅色日间玻璃、`high-contrast` 不透明高对比度）以及标签栏、命令面板、搜索栏、确认浮层和窗口背景的无障碍回退策略。`[appearance]` 不暴露模糊半径、折射率或边缘着色器等底层参数，且与[`[colors]`](#终端配色) 终端内容配色保持独立。

当 `mode`、`reduced_transparency` 或 `reduced_motion` 设为 `"system"` 时，Harbor 在启动时查询 Windows 系统设置并在收到 `WM_SETTINGCHANGE` 通知时即时响应变化（`AppsUseLightTheme`、`EnableTransparency`、`SPI_GETHIGHCONTRAST` 与 `SPI_GETCLIENTAREAANIMATION`）。当启用 `high-contrast` 或 `reduced_transparency` 时，整窗系统合成器背景与窗口内玻璃浮层均会降级为高对比/不透明纯色表面并保留清晰边框与焦点环；当启用 `reduced_motion` 时，抑制装饰性动效与光标闪烁等视觉过渡。

生效外观按以下优先级解析：[命令面板](commands.md#命令面板)会话级内存覆盖 → `config.toml` 中的 `[appearance]` 配置 → Windows 系统偏好。通过命令面板切换外观或无障碍开关仅立即作用于当前运行窗口，**不会改写 `config.toml`**；触发配置热重载或重启客户端后会清除临时覆盖并恢复配置文件基准。

已识别的 `[appearance]` 字段出现无效值时，启动阶段按字段独立恢复为 `"system"`，热重载阶段整份拒绝候选配置。`[appearance]` 内部的未知键会发出警告并被忽略；若 `appearance` 本身不是表结构，则在启动阶段恢复整节默认值，在热重载阶段整份拒绝。

## 终端配色

所有颜色字符串均须为 `#RRGGBB` 或 `#RRGGBBAA`（6 位默认不透明）。省略的字段保持内置默认。终端配色仅作用于终端内容区，**不改变**应用界面浅/深色预设（应用预设请通过 [`[appearance]`](#应用外观) 配置）。

| 选项 | 类型 / 范围 | 内置默认值 |
| --- | --- | --- |
| `colors.foreground` | 颜色字符串 | `#CDD6F4` |
| `colors.background` | 颜色字符串 | RGB `#1E1E2E`，alpha **0.85** |
| `colors.background_opacity` | 有限整数/浮点数，闭区间 **0–1** | 省略：保留有效背景 alpha |
| `colors.cursor` | 颜色字符串 | `#F5E0DCCC`（alpha 0.8） |
| `colors.selection` | 颜色字符串 | `#89B4FA38`（alpha 约 0.22） |
| `colors.selection_foreground` | 颜色字符串（可选） | 省略：保留原语法颜色，并在低对比度时自动切换高对比前景色 |
| `colors.normal.<name>` | 颜色字符串（见下表） | ANSI 槽位 0–7 |
| `colors.bright.<name>` | 颜色字符串（见下表） | ANSI 槽位 8–15 |

| `<name>` | Normal | Bright |
| --- | --- | --- |
| `black` | `#45475A` | `#585B70` |
| `red` | `#F38BA8` | `#F38BA8` |
| `green` | `#A6E3A1` | `#A6E3A1` |
| `yellow` | `#F9E2AF` | `#F9E2AF` |
| `blue` | `#89B4FA` | `#89B4FA` |
| `magenta` | `#F5C2E7` | `#F5C2E7` |
| `cyan` | `#94E2D5` | `#94E2D5` |
| `white` | `#BAC2DE` | `#A6ADC8` |

若同时设置了 `colors.background_opacity`，它将覆盖十六进制背景色中的 alpha 通道；若均未设置，默认 alpha 为 0.85；若仅显式设置 6 位 `#1E1E2E`，则背景变为**完全不透明**。索引色 16–255 使用内置色立方与灰度表。若系统合成器背景不可用，宿主仍会回退为不透明渲染。热重载会更新会话调色板基准色，但不会覆盖子程序通过 OSC 4/10/11/12 设置的运行时颜色直到子程序显式重置。

## 剪贴板策略

| 选项 | 类型 / 可选值 | 默认值 | 启动无效值恢复 |
| --- | --- | --- | --- |
| `clipboard.osc52_write` | 字符串：`"allow"`、`"deny"`、`"confirm"` | `"allow"` | `"allow"` |
| `clipboard.paste_image_path` | 布尔值（`true` / `false`） | `true` | `true` |

`clipboard.osc52_write` 仅控制终端子程序通过 OSC 52 请求**写入或清空系统剪贴板**，不影响 `Ctrl+V` 粘贴或搜索框编辑。OSC 52 写入要求当前存在活动且处于前台的会话；`"confirm"` 每次仅授权单次请求。剪贴板读取请求始终被拒绝；解码后 UTF-8 载荷上限为 4 MiB。修改 `clipboard.osc52_write` 后需重启 Harbor 生效。

`clipboard.paste_image_path` 控制 `terminal.paste`（`Ctrl+V`）的文本优先图片回退：当剪贴板无文本但包含图片时，Harbor 会将无损 PNG 写入受限的仅当前用户 DACL 临时目录（标准模式 `%TEMP%\harbor\clipboard-images`、Portable 模式 `<exe-dir>\tmp\clipboard-images`、开发/命名实例位于 `instances/<instance-key>/` 下）并注入经 Shell 转义后的文件路径。远程 SSH 会话会在写入临时文件前拒绝注入并弹出非阻塞提示。目录配额（最多 `50` 个文件 / `128 MiB` FIFO 淘汰）、单图上限（`128 MiB` 原始 RGBA / `32 MiB` PNG）与 `24h` TTL 自动清理（启动时及每次写入前执行，正常退出不清空）均为固定内部上限。

## 外部编辑器

| 选项 | 类型 / 可选值 | 默认值 | 启动无效值恢复 |
| --- | --- | --- | --- |
| `editor.program` | 不含 NUL 或换行符的非空字符串（声明 `[editor]` 时必填） | 省略：按 `$VISUAL` → `$EDITOR` → `notepad.exe` 回退 | 回退到 `$VISUAL` → `$EDITOR` → `notepad.exe` |
| `editor.args` | 不含 NUL 的字符串数组 | `[]` | 回退到 `$VISUAL` → `$EDITOR` → `notepad.exe` |

`shell.open-output-in-editor` 会将已追踪的 OSC 133 命令输出（或回退为当前可见视口）导出为未折行的纯 UTF-8 文本（不含 ANSI 转义序列或元信息头），写入临时 `.txt` 快照，并以结构化参数直接启动外部编辑器（不经 Shell 字符串插值）。解析优先级为 `[editor]` → `$VISUAL` → `$EDITOR` → Windows `notepad.exe`。若 `editor.args` 中包含字面量 `{path}`，将替换为快照路径；否则快照路径追加在参数末尾。Windows `.cmd`/`.bat` 批处理包装（如 `code.cmd`）会被拒绝并弹出非阻塞提示，请直接配置对应的 `.exe` 可执行路径。快照目录与剪贴板图片一样使用仅当前用户 DACL 并按模式/实例隔离（标准模式 `%TEMP%\harbor\editor-snapshots`、Portable 模式 `<exe-dir>\tmp\editor-snapshots`、开发/命名实例位于 `instances/<instance-key>/` 下），具备固定内部上限（单快照 `16 MiB`、最多 `50` 个文件 / `128 MiB` FIFO 淘汰、`24h` TTL 启动与写入前清理，正常退出不立即清空以便分离式编辑器继续读取）。

## 程序恢复策略（`OSC 7577`）

| 选项 | 类型 / 可选值 | 默认值 | 启动无效值恢复 |
| --- | --- | --- | --- |
| `resume.policy` | 字符串：`"confirm"`、`"allowlist"`、`"deny"` | `"confirm"` | `"confirm"` |
| `resume.allow_elevated` | 布尔值（`true` / `false`） | `false` | `false` |
| `resume.trusted_programs` | 字符串数组或 `{ program = "...", allowed_args = [...] }` 表数组 | `[]` | `[]` |

`[resume]` 控制 Harbor 面向本地 Windows 会话（不含 SSH 与 WSL）的 **OSC 7577 程序恢复协议（v0.6）** 策略：

- `"confirm"`（默认）为每个本地 PTY 注入独立 `OSC7577_TOKEN`，将经校验的记录安全持久化至 `resume-records.json`，并在重启/重新挂载（或通过命令面板运行 `app.resume-sessions`）时弹出应用内确认浮层供用户逐项或批量审核。
- `"allowlist"` 仅在记录命中显式 `trusted_programs` 规则、未触发疑似凭据检测、通过提权/SID 校验且工作目录有效时自动恢复；其余记录仍需用户确认。
- `"deny"` 禁用令牌注入与自动恢复。
- 当 Harbor 以提权（管理员）身份运行且 `allow_elevated = false` 时，禁用令牌注入与自动恢复。
- `resume-records.json` 在每次变更时原子写入，写入前施加仅当前用户 Windows DACL（拒绝重解析点，加载时校验拥有者 SID），并与 `tab-groups.json` 同样按实例隔离（标准模式 `~/.harbor/resume-records.json`、Portable 模式 `<exe-dir>/resume-records.json`、开发/命名实例 `~/.harbor/instances/<instance-key>/resume-records.json`）。
- 恢复命令在交互式 `pwsh` 7.3+ 内原样传参执行（`$PSNativeCommandArgumentPassing = 'Standard'`），拒绝 `.cmd`/`.bat` 批处理封装，程序退出后保留交互式 Shell，若显式上报的 `cwd` 已不存在则直接中止且不回退。启动失败的记录会被移除，绝不自动重试。
- 非法的已识别 `[resume]` 字段在启动时独立恢复，在热重载时整份原子拒绝；未知键发出警告并忽略。Harbor 绝不会自动修改 `config.toml`。

## 快捷键绑定

`[keybindings.<namespace>.<command>]` 下的 `bindings` 为包含 `modifiers`（字符串数组）与 `key`（字符串）的记录数组。省略的命令表保留内置默认值；`bindings = []` 表示解绑；显式指定数组会替换而非追加该命令的默认绑定。热重载成功后立即生效。完整命令与语法参见[命令与快捷键](commands.md)。

## 垂直标签组与状态隔离

垂直标签组可在左侧标签栏中通过可折叠分组标题组织标签页，支持为分组设置可选默认启动目录（`default_directory`），并支持按需在 `harbor-server` 重启间保留分组定义。

- **分屏与标签组内新建标签页的启动目录优先级：**
  - **在当前标签页内分屏：** 普通默认 Shell 标签在热重载后跟随最新已接受的 `[shell]`；命名配置按当前已接受配置解析并保留 `ExecutablePolicy::Strict` 与 `profile_id`（已删除时回退默认 `[shell]`）；一次性 Project Recipe 与 `OSC 7577` 恢复会话绝不克隆 `-Command`/`-lc` 参数（`LocalPwsh` 启动干净 `pwsh.exe -NoLogo`，`Wsl` 启动干净 `wsl.exe --distribution <distro>`，`Ssh` 与恢复会话回退默认 `[shell]`）。目录优先级：源/活动窗格经校验的 CWD（含 WSL `--cd` 与 Git Bash `/c/...` 转换，即使配置了 `[shell].directory` 仍优先继承） → 所属 `TabGroup.default_directory`（若位于组内；无效时显式报错） → 源会话 `initial_directory`（仅在未分组或组未设默认目录且仍为有效本地目录时） → `[shell].directory` → 用户主目录 `~`（或进程目录兜底）。Git Bash `/c/...` 路径转换在分屏、同组新建标签页与悬停建组间保持对称。
  - **在活动标签页所属标签组内新建标签页（`Ctrl+T` 或点击该组标题 `+`）：** 活动窗格经校验的本地 `OSC 9;9` / `OSC 7` 目录 → `TabGroup.default_directory` → `[shell].directory` → 用户主目录 `~`（或进程目录兜底）。
  - **在空组或非活动标签组内新建标签页（点击其他组 `+`）：** `TabGroup.default_directory` → `[shell].directory` → 用户主目录 `~`（不会继承其他组活动窗格的目录）。
  - **未分组新建标签页（活动标签未分组时按 `Ctrl+T`）：** `[shell].directory` → 用户主目录 `~`（或进程目录兜底）。
  - 若无可用活动窗格目录且目标/所属组显式配置了无效或缺失的 `TabGroup.default_directory`，将直接报错而非静默回退到 `[shell].directory`。`TabGroup.default_directory` 支持 `~` / `~/...` / `~\...` 展开，相对路径基于当前生效 `config.toml` 所在目录解析。
- **独立状态持久化（`tab-groups.json`）：** 创建、编辑、折叠或开启持久化保存标签组时，Harbor **绝不会改写 `config.toml`**。仅开启“持久化”的标签组定义会被原子写入与当前配置作用域隔离的 `tab-groups.json`（标准安装模式下为 `~/.harbor/tab-groups.json`，Portable 便携模式下为可执行文件同目录的 `tab-groups.json`）。重启服务后仅恢复分组定义（名称、可选默认目录、折叠状态及相对位置），不会自动复活旧终端标签或子进程。

## 工作区布局恢复（`[workspace]`）

| 选项 | 类型 / 可选值 | 默认值 | 启动无效值恢复 |
| --- | --- | --- | --- |
| `workspace.restore_session` | 布尔值（`true` / `false`） | `false` | `false` |

工作区布局恢复为**显式开启、默认关闭**，未启用时冷启动始终打开单个全新默认标签页：

```toml
[workspace]
restore_session = true
```

- **热重连与冷启动恢复分离：** `harbor-server.exe` 仍在运行时关闭并重开 `harbor.exe` 继续热重连既有在线会话，不会触发磁盘恢复。磁盘快照恢复仅在 `harbor-server.exe` 冷启动且无活跃会话时执行一次。
- **独立的 `workspace-state.json` 存储：** 快照以带版本号的 JSON（`version: 1`）原子写入到与 `tab-groups.json` 相同的隔离路径，绝不改写 `config.toml`（标准安装模式 `~/.harbor/workspace-state.json`、Portable 便携模式 `<exe-dir>/workspace-state.json`、非便携开发/命名实例 `~/.harbor/instances/<instance-key>/workspace-state.json`）。窗口位置与最大化状态仍由客户端在 `window-state.json` 中独立管理。
- **持久化节奏：** 开启 `restore_session = true` 时，拓扑与经校验的本地 CWD 变更会通过防抖定时器（750 ms）合并写入，并在正常退出服务（`TrayQuit` / `Shutdown`）时同步刷盘；普通 PTY 输出不会触发写盘。关闭最后一个标签页会立即写入空快照，确保下次冷启动打开全新默认标签页而非复活已关闭标签。
- **与 `tab-groups.json` 对账：** 来自 `tab-groups.json` 的持久化标签组按 ID 匹配，不会重复创建；仍包含打开标签页的临时分组会与 `rail_order`、活动标签页、焦点/最大化窗格及二分分屏树轴向和比例一并恢复。
- **安全回退：** 缺失或不可访问的已保存 CWD 按 `group.default_directory` → `[shell].directory` → 用户主目录 `~` 顺序回退；已移除的 `profile_id` 保留窗格槽位与分屏结构，回退为默认 `[shell]` 启动并向客户端发出非阻塞提示。快照文件缺失时静默打开默认标签页；不可读或损坏时记录警告并安全回退。
- **安全不变量与 #292 边界：** `workspace-state.json` 绝不保存已解析的环境变量、凭据或命令历史，且恢复时始终将 `broadcast_input` 重置为 `false`。v1 schema 为每个窗格预留了可选的 `resume` 扩展槽位用于未来的布局耦合恢复集成（#250 + #292）；独立的已认证 OSC 7577 程序恢复功能通过 `[resume]` 与 `resume-records.json` 配置使用，而 `workspace-state.json` 中的 `resume` 载荷目前仍会被忽略。

## 自动更新（`[update]`）

| 选项 | 类型 / 可选值 | 默认值 | 启动无效值恢复 |
| --- | --- | --- | --- |
| `update.channel` | `"auto"`、`"stable"` 或 `"nightly"` | `"auto"` | `"auto"` |
| `update.check` | 布尔值（`true` / `false`） | `true` | `true` |
| `update.check_interval_hours` | 整数 `1..=720` | `24` | `24` |

```toml
[update]
channel = "auto"
check = true
check_interval_hours = 24
```

- 在 `"auto"` 下，打包的 `nightly` 构建跟随 `nightly`，打包的 `stable` 构建跟随 `stable`。
- 未嵌入发布频道的本地开发构建默认跳过自动后台检查，但仍可通过命令面板或系统托盘手动检查与切换频道。
- UI 中的手动频道切换仅作为一次性过渡和会话内运行时覆盖，**绝不会改写 `config.toml`**。无效 `[update]` 字段在启动时按字段恢复默认值，在热重载时整份候选原子拒绝。

## 精简完整示例

以下示例调整终端字号与背景透明度，添加一个子进程字面量环境变量，并将新建标签页快捷键从 `Ctrl+T` 改为 `Ctrl+N`：

```toml
[font]
size = 22.0

[colors]
background_opacity = 0.9

[shell.environment]
HARBOR_EXAMPLE = "literal value"

[keybindings.app.new-tab]
bindings = [{ modifiers = ["ctrl"], key = "n" }]
```

请将各配置片段合并在同一份文件中，避免重复声明相同的 TOML 表头。保存后如未生效，请参阅[配置未生效排查](troubleshooting.md#配置未生效)。

## 兼容性与非变异迁移策略

Harbor 在启动、版本升级或热重载期间**绝不会自动修改、迁移或重写**用户的 `config.toml` 文件（无论标准路径还是 `harbor.portable` 路径），也没有 `schema_version` 字段。

- 已有的合法配置键在跨版本升级中保持向后兼容。
- 未知或已废弃的常规键会触发非致命警告并被忽略，其余合法设置继续保留生效。
- 若未来版本引入破坏性配置变更，升级步骤与手工迁移指南会更新在本节与[发布指南](releases.md)中；跨版本升级前请做好 `config.toml` 备份。
