# CLI 控制面（`harbor ctl`）

[English](../../app/cli.md) | 简体中文

[应用指南](README.md) · [命令与快捷键](commands.md) · [配置参考](configuration.md) · [故障排查](troubleshooting.md)

`harbor.exe ctl` 通过现有的本地 Windows 命名管道（`harbor-ipc`，`ConnectMode::Control`）暴露 `harbor-server` 的常规标签组、标签页和窗格管理能力。不会打开任何远程 TCP 监听端口。

## 全局选项与实例隔离

全局选项可放在子命令之前或之后：

| 选项 | 说明 |
| --- | --- |
| `--instance <name>` | 指定具名 Harbor 服务端实例（覆盖 `HARBOR_INSTANCE`） |
| `--pipe <name>` | 覆盖本地 Windows 命名管道路径（覆盖 `HARBOR_IPC_PIPE`） |
| `--json` | 成功时向 stdout 输出单个合法的 RFC 8259 JSON 对象（配合 `--version` 或 `ctl` 使用） |
| `-V`, `--version` | 打印版本与编译期构建元数据（配合 `--json` 输出 `version`、`display_version`、`channel`、`build_number`、`commit`）并以退出码 `0` 退出 |
| `-h`, `--help` | 打印帮助信息并以退出码 `0` 退出 |

端点解析遵循 Harbor 标准优先级：`--pipe` / `HARBOR_IPC_PIPE` > `--instance` / `HARBOR_INSTANCE` > `harbor.portable` 目录隔离 > Debug 构建目录隔离 > Release 按用户安装实例。

`harbor.exe ctl` 绝不会自动拉起 `harbor-server.exe`，也不会顶掉或断开已附着的 GUI 客户端。若目标管道上没有监听中的服务端，命令会以退出码 `1` 快速失败。

## Windows 控制台输出行为

Release 构建下的 `harbor.exe` 保持单一 GUI 子系统可执行文件（`windows_subsystem = "windows"`）。

- **重定向 / 管道调用（脚本、编辑器、AI Agent）：** stdout、stderr 与退出码均可同步捕获。
- **未重定向的交互式终端：** Harbor 对无头 CLI 模式（`ctl`、`--diagnostics`、`--quit-server`、`--version`、`--help`）执行尽力而为的 `AttachConsole(ATTACH_PARENT_PROCESS)`，但受 Windows GUI 子系统启动语义限制，不重定向输出时 Shell 会立即返回（在 PowerShell 中可通过管道或变量捕获获得同步输出）。

## 目标寻址与 `HARBOR_PANE_ID`

`harbor-server` 启动的每个常规工作区窗格都会在子 PTY 环境中注入 `HARBOR_PANE_ID=<pane_id>`（并事先剥离父进程可能残留的旧值）。

- `split`、`send`、`capture` 按以下优先级解析目标窗格：`--pane <id>` → `$HARBOR_PANE_ID` → 服务端当前活动/聚焦窗格。
- `focus` 接受互斥的 `--pane <id>` 或 `--tab <id>`；均未指定时回退至 `$HARBOR_PANE_ID`，否则以退出码 `2` 报错。
- `tab` 接受互斥的 `--tab <id>` 或 `--pane <id>`；均未指定时先回退至 `$HARBOR_PANE_ID`，再回退至服务端当前活动标签页。

## 子命令

### `ls`

列出常规标签组、侧栏顺序（`rail_order`）、`active_tab`、标签页（含 `custom_title`、`color_tag` 与 `pinned`）及前序排列的窗格（含尺寸、CWD、配置 ID、备用屏状态、未读/提醒标志及 `OSC 133` / `OSC 9;4` / `OSC 7501` 状态）。v1 不包含悬浮临时终端（Floating Scratchpad Terminal）。

```powershell
harbor.exe ctl ls --json
```

### `new`

创建新的常规标签页，返回 `tab_id`、`pane_id` 与 `session_id`。

```powershell
harbor.exe ctl new --group 1 --profile pwsh --dir C:\work\harbor --json
```

- `--group <id>`：将标签页放入指定标签组（可选）。
- `--profile <id>`：使用已配置的命名会话配置启动（可选）。
- `--dir <abs-path>`：经过校验的已存在绝对目录路径（可选）。

### `split`

切分目标窗格并返回新建的 `tab_id`、`pane_id` 与 `session_id`。

```powershell
harbor.exe ctl split --pane 2 --direction vertical --dir C:\work\harbor --json
```

- `--pane <id>`：要切分的目标窗格（可选）。
- `--direction horizontal|vertical`：切分方向（默认 `horizontal`；`-h` 保留给 `--help`）。
- `--profile <id>`：可选命名会话配置。
- `--dir <abs-path>`：可选的已存在绝对目录路径。

### `send`

将文本或具名按键精确投递到单个目标窗格。即使目标标签页开启了广播输入（`Broadcast Input`），`ctl send` 也会忽略广播；同时绕过 GUI 多行粘贴确认弹窗（由同用户本地命名管道隔离保障）。

```powershell
harbor.exe ctl send --pane 2 --enter "echo hello"
echo "git status" | harbor.exe ctl send --pane 2 --stdin --enter
harbor.exe ctl send --pane 2 --key ctrl+c --json
```

- `--pane <id>`：目标窗格（可选）。
- `--stdin`：从标准输入读取 UTF-8 文本（与位置文本参数互斥）。
- `--enter`：在载荷后追加 `\r`。
- `--no-paste`：即使启用了 bracketed paste 模式也直接写入原始字节。
- `--key <name>`：发送具名按键（`enter`、`tab`、`esc`/`escape`、`backspace`、`up`、`down`、`left`、`right`、`home`、`end`、`pageup`、`pagedown`、`ctrl+<a-z>`）。不能与文本、`--stdin`、`--enter` 或 `--no-paste` 同时使用。
- 位置文本若以 `-` 开头，请在前面加 `--`。

### `capture`

从目标窗格执行只读纯 UTF-8 文本抓取，不会修改视觉选区、提示符导航焦点或视口滚动偏移。默认模式直接向 stdout 输出纯文本；`--json` 将结果包装为包含 `pane_id`、`session_id`、`mode`、`lines` 与 `text` 的 JSON 对象。

```powershell
harbor.exe ctl capture --pane 2
harbor.exe ctl capture --pane 2 --lines 100 --json
harbor.exe ctl capture --pane 2 --last-command --json
```

- 默认：当前可见视口文本。
- `--lines <N>`：包含主屏幕回滚历史在内的末尾 `N` 行（上限为可用行数；备用屏仅返回当前视口）。
- `--last-command`：只读提取最近一条已跟踪的 `OSC 133` 命令输出。若无命令输出或处于备用屏，以退出码 `1` 失败。
- `--lines` 与 `--last-command` 互斥（退出码 `2`）。

### `focus`

更新服务端权威焦点，自动展开折叠的父标签组、在最大化标签页中切换至其他窗格时自动取消最大化，并清除 `unread` 与 `needs_attention`。仅当已有 GUI 客户端附着时发送 `FocusWindow`；无头模式下绝不会自动启动 `harbor.exe`。

```powershell
harbor.exe ctl focus --pane 2 --json
harbor.exe ctl focus --tab 1 --json
```

### `tab`

更新单个常规标签页的手动标题、预设颜色标签与/或关闭保护固定状态。合法变更会应用服务端标题规范化与容器内固定置顶排序，在启用持久化时标记 `workspace-state.json` 为脏，并向已附着的 GUI 客户端推送更新后的拓扑。

```powershell
harbor.exe ctl tab --tab 1 --title "API Server" --color green --pin --json
harbor.exe ctl tab --pane 2 --clear-title --clear-color --unpin
```

- `--tab <id>` / `--pane <id>`：目标选择器（互斥；默认回退至 `$HARBOR_PANE_ID`，再回退至当前活动标签页）。
- `--title <text>` / `--clear-title`：设置或清除自定义标题（互斥；空或仅含空白的 `--title` 以退出码 `2` 报错；服务端会剥离控制字符、裁剪首尾空白并限制最长 120 个字符）。
- `--color <red|orange|yellow|green|cyan|blue|purple>` / `--clear-color`：为**未分组**标签页设置或清除预设颜色标签（互斥；未知颜色以退出码 `2` 报错；分组内标签页继承所属标签组颜色，因此对分组标签页修改颜色返回退出码 `1`）。
- `--pin` / `--unpin`：固定或取消固定标签页（互斥）。
- 至少需要提供一个修改选项；缺少修改选项或出现冲突参数对时以退出码 `2` 报错。

## 退出码

| 退出码 | 含义 |
| --- | --- |
| `0` | 成功 |
| `1` | IPC、服务端或运行时错误（如服务端未运行、窗格不存在、无 `OSC 133` 输出） |
| `2` | CLI 用法或参数错误 |

出错时仅向 stderr 输出错误信息，stdout 保持为空。

## 当前 v1 边界

- 无未认证的远程 TCP 监听（仅限本地 Windows 命名管道）。
- v1 不包含悬浮临时终端（Floating Scratchpad Terminal）。
- `capture` 仅输出纯 UTF-8 文本（不包含 `--ansi` SGR 转义序列）。
- 不额外打包 `harbor.com` 垫片或 `harbor-ctl.exe` 可执行文件。
