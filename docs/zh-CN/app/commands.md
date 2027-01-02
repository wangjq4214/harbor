# 命令与快捷键

[English](../../app/commands.md) | 简体中文

[应用指南](README.md) · [配置参考](configuration.md) · [用户工作流](getting-started.md)

## 内置快捷键

快捷键均采用同时按下的组合键，不支持多段按键序列（chord chain）。下表中的名称为**应用命令 ID**，并非 Shell 命令或 CLI 子命令（脚本控制请参见 [CLI 控制面](cli.md)）。

窗格切换默认使用美式键盘布局中 `]` / `[` 键位对应的逻辑符号 `}` / `{` 配合 `Ctrl+Shift`。若在 TOML 中显式覆盖绑定，请使用 `key = "}"` / `key = "{"` 与 `modifiers = ["ctrl", "shift"]`。标点符号按键盘布局实际报告的字符匹配，不会自动剥离 Shift 转换回未按 Shift 时的字符；普通输入和显式配置的 `[` / `]` 绑定保持其各自语义，使用其他语言键盘布局时可按需重绑。

| 命令 ID | 默认快捷键 | 说明与上下文 |
| --- | --- | --- |
| `app.command-palette` | Ctrl+Shift+P | 打开或聚焦命令面板 |
| `app.reload-configuration` | Ctrl+Shift+R | 对当前配置文件路径执行严格热重载（独立于文件监听） |
| `app.export-diagnostics` | 无 | 导出脱敏诊断包（含 `summary.json` 及受限日志尾部） |
| `app.new-tab` | Ctrl+T | 使用 `[shell]` 配置新建并激活标签页 |
| `app.open-profile` | 无 | 打开共享的命名配置选择器 |
| `app.tab-group-new` | 无 | 新建垂直标签组（可设置名称、可选默认目录与是否持久化） |
| `app.tab-group-edit` | 无 | 编辑当前标签页所属标签组的名称与可选默认目录 |
| `app.tab-group-toggle-collapse` | 无 | 在垂直标签栏中折叠或展开当前标签页所属标签组 |
| `app.tab-group-toggle-persistent` | 无 | 切换当前标签页所属标签组是否持久化保存至 `tab-groups.json` |
| `app.tab-group-clear-color` | 无 | 清除当前标签组的预设颜色标记 |
| `app.tab-group-set-color.red` / `orange` / `yellow` / `green` / `cyan` / `blue` / `purple` | 无 | 为当前标签组设置预设颜色标记（组内成员标签页继承展示） |
| `app.tab-group-delete` | 无 | 删除当前标签页所属标签组定义（成员标签页保留并转为未分组） |
| `app.close-pane` | Ctrl+W | 关闭当前聚焦窗格；最后一个窗格关闭时关闭所属标签页 |
| `pane.restart` | *（未绑定）* | 原地重启当前聚焦的已退出窗格（聚焦时亦可直接按 `Enter`） |
| `app.close-active-tab` | Ctrl+Shift+W | 关闭整个当前标签页及其中全部会话；最后一个标签页关闭窗口 |
| `app.split-horizontal` | Ctrl+Shift+D | 按当前源上下文左右分屏，或回退至默认 Shell |
| `app.split-vertical` | Ctrl+Shift+E | 按当前源上下文上下分屏 |
| `app.next-pane` | Ctrl+Shift+] | 按创建顺序循环切换至下一窗格 |
| `app.previous-pane` | Ctrl+Shift+[ | 按创建顺序循环切换至上一窗格 |
| `app.focus-pane-left` | Alt+Left | 按几何布局聚焦左侧最近窗格（多窗格；最大化时自动恢复） |
| `app.focus-pane-right` | Alt+Right | 按几何布局聚焦右侧最近窗格（多窗格；最大化时自动恢复） |
| `app.focus-pane-up` | Alt+Up | 按几何布局聚焦上方最近窗格（多窗格；最大化时自动恢复） |
| `app.focus-pane-down` | Alt+Down | 按几何布局聚焦下方最近窗格（多窗格；最大化时自动恢复） |
| `app.resize-pane-left` | Alt+Shift+Left | 将最近水平祖先分割线调整 `-0.05`（多窗格；最大化时自动恢复） |
| `app.resize-pane-right` | Alt+Shift+Right | 将最近水平祖先分割线调整 `+0.05`（多窗格；最大化时自动恢复） |
| `app.resize-pane-up` | Alt+Shift+Up | 将最近垂直祖先分割线调整 `-0.05`（多窗格；最大化时自动恢复） |
| `app.resize-pane-down` | Alt+Shift+Down | 将最近垂直祖先分割线调整 `+0.05`（多窗格；最大化时自动恢复） |
| `app.toggle-broadcast-input` | 无 | 开关当前标签页的跨窗格键盘/IME/粘贴广播输入（需多窗格且未最大化） |
| `app.maximize-pane` | Ctrl+Shift+M | 最大化或恢复当前聚焦窗格 |
| `app.toggle-scratchpad` | Ctrl+Shift+J | 开关窗口级浮动临时终端（打开/聚焦或最小化为右下角浮动药丸） |
| `app.promote-scratchpad-to-tab` | 无 | 将存活的浮动临时终端无损提升为普通标签页（不重启 PTY） |
| `app.close-scratchpad` | 无 | 关闭并终止当前浮动临时终端会话 |
| `app.next-tab` | Ctrl+Tab | 循环切换至下一标签页 |
| `app.previous-tab` | Ctrl+Shift+Tab | 循环切换至上一标签页 |
| `tab.rename` | 无 | 打开当前标签页的重命名弹窗（留空提交即恢复动态标题） |
| `tab.clear-name` | 无 | 清除当前标签页的自定义名称并立即恢复其动态标题 |
| `tab.toggle-pin` | 无 | 固定或取消固定当前标签页（关闭前二次确认并按容器置顶） |
| `tab.clear-color` | 无 | 清除当前未分组标签页的预设颜色标记 |
| `tab.set-color.red` / `orange` / `yellow` / `green` / `cyan` / `blue` / `purple` | 无 | 为当前未分组标签页设置对应预设颜色标记（`Red`、`Orange`、`Yellow`、`Green`、`Cyan`、`Blue` 或 `Purple`） |
| `app.toggle-tab-rail-compact` | Ctrl+Shift+\ | 在展开（`200dp`）与紧凑（`56dp`）之间切换停靠标签栏 |
| `app.toggle-tab-rail-hidden` | Ctrl+Shift+B | 将停靠标签栏隐藏为左上角浮动按钮，或恢复上次记住的停靠状态 |
| `app.next-attention-pane` | Ctrl+Shift+A | 按标签栏与窗格顺序循环跳转待处理注意窗格，自动展开已折叠标签组并清除目标注意标记 |
| `app.resume-sessions` | 无 | 打开应用内确认浮层，查看、恢复或丢弃已持久化的 OSC 7577 会话恢复记录 |
| `app.select-tab-1` | Ctrl+1 | 选择第 1 个标签页（若存在） |
| `app.select-tab-2` | Ctrl+2 | 选择第 2 个标签页（若存在） |
| `app.select-tab-3` | Ctrl+3 | 选择第 3 个标签页（若存在） |
| `app.select-tab-4` | Ctrl+4 | 选择第 4 个标签页（若存在） |
| `app.select-tab-5` | Ctrl+5 | 选择第 5 个标签页（若存在） |
| `app.select-tab-6` | Ctrl+6 | 选择第 6 个标签页（若存在） |
| `app.select-tab-7` | Ctrl+7 | 选择第 7 个标签页（若存在） |
| `app.select-tab-8` | Ctrl+8 | 选择第 8 个标签页（若存在） |
| `app.select-tab-9` | Ctrl+9 | 选择第 9 个标签页（非最后一个） |
| `app.appearance-system` | 无 | 将应用外观切换为跟随系统预设（临时会话级覆盖） |
| `app.appearance-dark` | 无 | 将应用外观切换为深色（Dark）预设（会话级覆盖） |
| `app.appearance-light` | 无 | 将应用外观切换为浅色（Light）预设（会话级覆盖） |
| `app.appearance-high-contrast` | 无 | 将应用外观切换为高对比度（High contrast）预设（会话级覆盖） |
| `app.appearance-toggle-reduced-transparency` | 无 | 为当前会话切换“减弱透明度（不透明表面回退）”开关 |
| `app.appearance-toggle-reduced-motion` | 无 | 为当前会话切换“减弱动态效果”开关 |
| `app.appearance-reset` | 无 | 清除会话级外观覆盖并恢复配置文件中的 `[appearance]` 基准 |
| `terminal.copy` | Ctrl+Shift+C | 复制当前选区（无选区时复制空文本），并清除选区 |
| `terminal.copy-or-interrupt` | Ctrl+C | 有非空选区时复制，否则透传中断键给子进程 |
| `terminal.paste` | Ctrl+V | 粘贴系统剪贴板内容（文本优先与多行确认；无文本且开启 `[clipboard].paste_image_path` 时回退注入剪贴板截图 PNG 路径） |
| `terminal.page-up` | PageUp | 主缓冲区向上翻页；备用屏幕中透传给子程序 |
| `terminal.page-down` | PageDown | 主缓冲区向下翻页；备用屏幕中透传给子程序 |
| `terminal.scroll-to-top` | Home | 滚回主缓冲区顶部；备用屏幕中透传给子程序 |
| `terminal.scroll-to-bottom` | End | 滚回主缓冲区底部；备用屏幕中透传给子程序 |
| `terminal.zoom-in` | Ctrl+= | 放大当前客户端会话的终端字体（步长 `+2.0`，上限 `144.0`；不改写 `config.toml`） |
| `terminal.zoom-out` | Ctrl+- | 缩小当前客户端会话的终端字体（步长 `-2.0`，下限 `6.0`；不改写 `config.toml`） |
| `terminal.zoom-reset` | Ctrl+0 | 将终端字体重置为当前 `config.toml` 中的 `[font].size` 基准值 |
| `terminal.clear-scrollback` | 无 | 清空主缓冲区历史回滚（保留当前活动屏幕）；备用屏幕中透传给子程序 |
| `terminal.reset` | 无 | 在不终止运行中 Shell 的前提下执行安全终端硬重置（`RIS`） |
| `terminal.search` | Ctrl+Shift+F | 打开或聚焦会话搜索 |
| `terminal.search-next` | F3 | 当前范围内的下一条匹配项（支持跨窗格/标签页循环并自动展开折叠标签组） |
| `terminal.search-previous` | Shift+F3 | 当前范围内的上一条匹配项（支持跨窗格/标签页循环并自动展开折叠标签组） |
| `terminal.search-toggle-case-sensitive` | 无全局绑定 | 在已打开的搜索栏中切换 Unicode 区分大小写匹配（`Aa`） |
| `terminal.search-toggle-regex` | 无全局绑定 | 在已打开的搜索栏中切换有界线性时间单行正则表达式匹配（`.*`） |
| `terminal.search-cycle-scope` | 无全局绑定 | 在已打开的搜索栏中循环切换搜索范围（`Current pane` → `Current tab` → `All tabs`） |
| `terminal.search-close` | 无全局绑定 | 关闭并取消搜索，恢复终端焦点 |
| `terminal.quick-select` | Ctrl+Shift+Space | 在当前聚焦终端的可见区域中为 URL、路径、UUID、IP 与 Git SHA 叠加键盘提示标签（小写复制，Shift/大写直接粘贴） |
| `terminal.vi-copy-mode` | Ctrl+Shift+X | 在主屏幕进入 Vi / Copy 模式进行键盘 scrollback 导航（`hjkl`、单词/行/翻页移动）、可视选择（`v`/`V`/`Ctrl+V`，`o` 交换端点）与复制退出（`y`/`Enter`/`yy`） |
| `shell.previous-prompt` | Ctrl+Shift+Up | 滚动主缓冲区至上一条已追踪的 OSC 133 提示符；备用屏幕透传 |
| `shell.next-prompt` | Ctrl+Shift+Down | 滚动主缓冲区至下一条已追踪的 OSC 133 提示符；备用屏幕透传 |
| `shell.previous-failed-command` | 无默认绑定 | 滚动主缓冲区至上一条失败的 OSC 133 命令（`D;<nonzero>`）；备用屏幕透传 |
| `shell.next-failed-command` | 无默认绑定 | 滚动主缓冲区至下一条失败的 OSC 133 命令（`D;<nonzero>`）；备用屏幕透传 |
| `shell.copy-command-output` | Ctrl+Shift+O | 选中并复制定位到的或最近一条 OSC 133 命令的未折行输出；备用屏幕透传 |
| `shell.open-output-in-editor` | 无默认绑定 | 在外部编辑器中打开定位到的、选区命中的或最近一条 OSC 133 命令的未折行输出；无可用输出或处于备用屏幕时回退为当前可见视口（只读；按 `[editor]` → `$VISUAL` → `$EDITOR` → `notepad.exe` 解析） |

即使当前未打开搜索或没有匹配结果，搜索快捷键仍会被消费；如需让子程序接收这些按键，请将其显式解绑。在搜索框内按 `Escape` 可关闭搜索（若正处于输入法组合则先取消组合）；在输入框内按 `Enter`/`Shift+Enter` 可跳转匹配项。Harbor **没有全局 `Escape` 绑定**。

搜索栏全部控件均为仅图标按钮，悬停提示会动态反映当前开关状态与搜索范围：

- **区分大小写（`Aa`，默认开启）：** 在字面量与正则模式下切换 Unicode 大小写折叠。
- **正则表达式（`.*`，默认关闭）：** 使用有界 NFA/DFA 大小上限编译（线性时间，无回溯 / 无 ReDoS），仅在单个逻辑行内匹配（软换行跨页拼接，硬换行重置匹配器）。零宽匹配不会生成空选区或死循环。语法错误显示 `Invalid regex`，超限模式显示 `Regex too large`，同时清除高亮并保留可编辑查询文本。
- **范围循环（`Current pane` → `Current tab` → `All tabs`，默认 `Current pane`）：** 按标签栏顺序 → 窗格布局顺序 → 行/列顺序确定性排列匹配项，跨窗格总匹配数上限为 `1024`（触达时显示 `partial/limited`）。单逻辑行超过 `64 KiB` 扫描缓冲上限时同样报告 `partial/limited`。跨窗格或跨标签页跳转时会自动切换焦点、滚动至经重新校验的目标匹配、自动展开包含目标标签页的折叠标签组，并保持搜索栏打开；当前标签页内所有存在匹配的可见窗格会同时显示高亮。
- **协作式状态反馈：** 查询长度上限为 `128` UTF-8 字节，搜索在服务端/宿主 tick 上协作式推进；耗时超过 `200 ms` 时显示 `Searching…`。从关闭状态重新打开搜索时，`Aa`、`.*` 与范围重置为默认值（`case_sensitive = true`、`regex = false`、`scope = Current pane`）。

### 注意标记与状态通知

非聚焦窗格在收到 `OSC 7501` 的 `waiting_input`/`error`、`OSC 9`/`OSC 777;notify` 通知，或 `OSC 9;4` 的 `error`（`2`）/`paused`（`4`）时会被标记为待处理注意状态。聚焦该窗格（或通过 `app.next-attention-pane` / **Ctrl+Shift+A** 跳转）会清除其注意标记。通知在 `harbor-server` 侧执行有界限流（默认单会话 `3 / 5s`，全局 `10 / 5s`）：前台且聚焦窗格仅显示不抢占焦点的应用内 `NotificationCard`；后台/分离或非聚焦窗格通过 `Shell_NotifyIconW`（`NIF_INFO`）发送托盘气泡通知，点击可唤醒并聚焦源窗格。活动窗格的 `OSC 9;4` 进度会通过 `ITaskbarList3` 同步到 Windows 任务栏，并在 `0`、`RIS`、窗口分离或切换至无进度窗格时清除。

## 命令面板

按 **Ctrl+Shift+P** 打开或聚焦命令面板。内置命令目录涵盖：配置重载、诊断包导出（`app.export-diagnostics`）、标签页、垂直标签组（`app.tab-group-*`）与窗格的创建/关闭/方向聚焦（`app.focus-pane-*`）/分隔线缩放（`app.resize-pane-*`）/广播输入开关（`app.toggle-broadcast-input`）/顺序导航、窗格最大化/恢复、浮动临时终端控制（`app.toggle-scratchpad`、`app.promote-scratchpad-to-tab`、`app.close-scratchpad`）、数字键切标签（1–9）、应用外观即时切换（`app.appearance-*`）、运行时终端字体缩放（`terminal.zoom-in`、`terminal.zoom-out`、`terminal.zoom-reset`）、清空历史回滚（`terminal.clear-scrollback`）与安全硬重置（`terminal.reset`）、终端复制/粘贴与主缓冲区滚动、OSC 133 提示符导航、命令输出复制与外部编辑器查看（`shell.previous-prompt`、`shell.next-prompt`、`shell.previous-failed-command`、`shell.next-failed-command`、`shell.copy-command-output`、`shell.open-output-in-editor`）以及当前会话搜索控制。其中 `terminal.copy-or-interrupt` 刻意不列入面板：从面板触发复制始终执行复制语义（即使无选区）。命名配置启动、快速保存（Quick Save）以及中断会话恢复审核（`app.resume-sessions`）工作流也可从面板进入。外观命令与终端字体缩放均应用即时的**会话级内存覆盖**，不会改写 `config.toml`；重载配置（`app.reload-configuration` 或保存 `config.toml`）会清除会话覆盖并恢复配置文件基准。请参阅[配置参考](configuration.md#应用外观)与[分屏工作区](panes.md)。

输入显示名称或命令 ID 的**不区分大小写子序列**即可进行模糊匹配过滤。结果按确定性评分排序，优先匹配前缀、连续字符及词首边界，并优先于仅命中 ID 的结果。结果行会高亮标签中的匹配字符；若查询仅命中命令 ID，该命令仍会被纳入并排序，但不会在标签上高亮无关字符。空查询会按默认目录顺序展示全部命令；无匹配时显示空状态且不可执行。使用上下方向键选中行，按 Enter 触发一次。每行会显示当前实际**生效的**快捷键（包含多个备选绑定或 `Unbound`），而非被覆盖前的默认值。热重载成功后会即时更新显示；重载失败则保持原有绑定。打开面板的命令 ID 为 `app.command-palette`，同样支持自定义绑定。

当前上下文不可用的命令会以禁用状态呈现（不附带额外原因文案或悬浮提示），例如在备用屏幕中滚动、跳转不存在的标签页序号或关闭未打开的搜索。真正执行前会再次校验上下文，因此触发被拒绝的命令不会把 Enter 或方向键漏给终端。成功或无变更操作不弹出通知，关闭面板及动作自身效果即反馈；失败或被拒绝的操作会弹出带命令名与原因的 3 秒通知（后续成功执行会自动清除）。重载错误使用独立通知，同样 3 秒自动消失。

查询输入框复用通用单行编辑器：支持光标定位与选区、Unicode 安全编辑、Ctrl+A/C/X/V、Ctrl+Z 撤销及 Ctrl+Y/Ctrl+Shift+Z 重做。输入框内的剪贴板快捷键仅作用于查询文本，不影响终端。输入法组合预编辑（preedit）期间不会触发过滤，确认候选词也不会误触发命令；按 Escape 先取消输入法组合，再次按 Escape 关闭面板。

取消命令面板会返回终端交互。标签页动作会聚焦到目标终端；关闭最后一个标签页将请求关闭窗口；打开或跳转搜索会把焦点移至搜索框；关闭搜索会恢复终端焦点；复制、滚动与重载返回终端交互；粘贴在触发多行确认时会保留确认窗口及输入门控，而不会把焦点抢回面板。窗口失焦时命令面板自动关闭。注意在部分高对比度终端背景上，面板半透明玻璃下方的文字可能轻微透出影响可读性；当前验证记录请参阅[开发进度（英文）](../../developer/progress.md)。

## 命名配置选择器

通过命令面板选择 **New session from profile…**（`app.open-profile`，默认无快捷键），或在标签栏点击 **New from profile…** 即可进入二级选择器。该界面沿用命令面板尺寸，首行包含左箭头返回图标、过滤输入框以及右侧确认对勾图标。过滤支持名称与稳定 ID 的不区分大小写子序列模糊匹配与确定性排序，并在配置名称与 ID 两处分别高亮各自命中的字符；按上下方向键选择，按 Enter、点击对勾或点击条目即可启动一次。无有效选择或启动中时确认按钮保持禁用。按 Escape 先取消输入法组合，再返回主命令列表，再次 Escape 关闭面板；鼠标后退键同样可返回上一级。

配置热重载成功后会刷新候选列表；重载被拒绝时保留既有列表。被移除的配置不会因位置顺延而误选其他配置；正在编辑或已删除的条目会被拒绝执行。成功启动会聚焦新建终端，创建失败则弹出通知并保持已有会话不受影响。在命令面板与搜索栏之间切换会销毁旧编辑态而不会挂起保留，原有确认浮层的输入门控规则保持不变。

## 快捷键作用域

- 无选区时 `Ctrl+C` 直达 Shell。`PageUp`/`PageDown`/`Home`/`End`、`terminal.clear-scrollback`（若绑定快捷键）、`terminal.vi-copy-mode`（**Ctrl+Shift+X**）与 Shell 工作流快捷键（`shell.previous-prompt`、`shell.next-prompt`、`shell.previous-failed-command`、`shell.next-failed-command`、`shell.copy-command-output`）作用于主缓冲区，在备用屏幕应用中透传给子程序；`terminal.reset` 与字体缩放快捷键在主屏和备用屏幕下均可用；`terminal.quick-select`（**Ctrl+Shift+Space**）同样在主屏和备用屏幕下作用于当前聚焦终端（含展开的浮动临时终端）：进入时冻结当前可见匹配，按提示字符逐级过滤（`Backspace` 回退前缀，`Esc`/`Ctrl+C` 或点击外部取消），末位输入小写字母时复制到剪贴板，末位按 Shift/输入大写字母时直接粘贴到终端；`shell.open-output-in-editor` 在主屏和备用屏幕下均可用，在主屏优先提取 OSC 133 命令输出，在无可用输出、输出为空/被淘汰或处于备用屏幕时回退为当前可见视口。
- 聚焦的搜索框或命令面板会接管自身的编辑快捷键（如 Ctrl+A/C/X/V/Z/Y），只修改查询文本。确认浮层打开期间，所有终端输入均会被门控阻塞。

## 自定义绑定语法

在选定的[配置文件](configuration.md#配置文件位置)中按如下格式配置：

```toml
[keybindings.app.command-palette]
bindings = [{ modifiers = ["ctrl", "shift"], key = "p" }]

[keybindings.app.new-tab]
bindings = [{ modifiers = ["ctrl"], key = "n" }]

[keybindings.terminal.paste]
bindings = [
  { modifiers = ["ctrl"], key = "v" },
  { modifiers = ["shift"], key = "insert" },
]

[keybindings.terminal.page-up]
bindings = []
```

- 省略某条命令的配置表则保留内置默认绑定；显式声明 `bindings` 数组将**完全替换**其默认绑定；设置 `bindings = []` 表示解绑；数组内多条记录表示多个备选快捷键（非连续按键序列）。
- 每条记录必须且仅能包含 `modifiers` 与 `key` 字段。
- 修饰键 token（忽略首尾空格与 ASCII 大小写）：`ctrl`/`control`、`shift`、`alt`、`meta`/`super`/`win`；同一修饰键别名不可重复；无修饰键请使用 `[]`。
- 按键 token（忽略首尾空格与 ASCII 大小写）：单个非控制字符，或 `tab`、`enter`、`space`、`escape`/`esc`、`backspace`、`insert`、`delete`、`home`、`end`、`pageup`/`page-up`、`pagedown`/`page-down`、`up`、`down`、`left`、`right`。
- **当前限制：** 内置默认支持 `F3`/`Shift+F3`，但自定义键位暂不接受 `"f3"` 等功能键名称。请省略对应表以保留默认、使用 `[]` 解绑，或改用上述受支持键名。
- 未知命令 ID、不支持的键名、同命令内重复组合以及跨命令冲突（包括与被省略命令默认快捷键的冲突）均视为错误。启动时出错会恢复全套默认绑定，热重载时出错则整份候选配置被拒绝。若需复用已被占用的按键组合，必须同时修改或解绑其原属命令。

上例中额外添加了 `Shift+Insert`，该绑定并非内置默认。
