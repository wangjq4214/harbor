# Widget 目录

[English](../../widget/catalog.md) | 简体中文

[WIDGET 首页](README.md) · 上一篇：[心智模型](concepts.md) · 下一篇：[显式布局与可失败节点](layout.md)

按你需要完成的界面任务浏览。下表列出了当前可用的公开 API 及其约束边界。

## 内容布局

| 需求 | 可用构件 | 约束说明 |
| --- | --- | --- |
| 横向或纵向组合 | `Row`、`Column`、`Flex`、`FlexOptions`、`MainAxisAlignment`、`CrossAxisAlignment` | 共用受约束 Flex 引擎；选项与间距构造可失败；参见[父级驱动的 Flex 布局](flex-layout.md) |
| 分配弹性空间 | `Expanded`、`Flexible`、`FlexFit`、`Spacer` | 受限于直接 Flex 父子关系及有界/无界约束 |
| 指定尺寸、内边距或对齐 | `SizedBox`、`ConstrainedBox`、`Padding`、`Align` | 使用逻辑像素；`Align` 可定位浮层内容而不让空白区域参与命中测试 |
| 叠放普通子节点 | `Stack` | 共享父级分配空间，并非通用的锚点弹窗引擎 |
| 将横向工具栏项分组为独立岛区 | `Toolbar`、`ToolbarSpacer`、`ToolbarSeparator` | 遇到 `ToolbarSpacer` 自动拆分分段；使用 `Theme` / `ControlStyle` 样式 |
| 滚动单个子树 | `ScrollView`、`ScrollController`、`ScrollMetrics` | 垂直裁剪视口、仅在溢出时显示的可拖拽滚动条、轨道翻页与控制器可见几何；不是虚拟化列表/树/表格 |
| 观察已提交的分配区域 | `LayoutObserver`、`LayoutChangedCallback` | 仅提供几何通知，并非应用窗口缩放策略 |
| 添加分隔线 | `Separator` | 布局/视觉原语 |

`ScrollController::requested_offset()` 报告归一化后的请求偏移；`controller.metrics().offset()` 报告最近一次成功布局的位置。在成功布局完成裁剪与提交之前，请求值可能与已提交偏移不同。

`ScrollView` 取代了旧名称 `ScrollArea` 及旧模块名（现为 `widgets::scroll_view`），不再保留旧名别名。滚轮/按键移动和滚动条拖拽均会保留焦点。`ScrollController::reveal_range(start, end)` 会依据已提交度量最小化滚动以露出局部垂直区间；常规焦点遍历同样会自动滚入视口外控件。`ConstrainedBox::max_height_with` 可依据当前 `TextMetrics` 限制视口或外围布局最大高度，无需硬编码字号。

`SizedBox`、`Padding`、`Align`、`Insets` 与 `Alignment2D` 均已在 crate 根模块导出；`Stack` 和 `TextLabel` 同样可从根模块导入。校验规则、槽位替换与包装顺序详见[显式布局与可失败节点](layout.md)。

## 显示与交互激活

| 需求 | 可用控件 | 约束说明 |
| --- | --- | --- |
| 单行文本 | `TextLabel`、`.foreground(...)`、`.ellipsis()` | 按渲染器字形步进测量的文本标签，并非富文本或通用排版引擎 |
| 内置矢量图标 | `Icon`、`LucideIcon` | 内置 Lucide 图标集，不支持加载任意 SVG |
| 可组合激活按钮 | `Button::new()`、`Button::text(text)`、`Button::icon(icon, text)` | 单个可替换内容槽位；支持 `.on_click`、`.disabled`、`.selected`、`.focus_handle`、`.style` |
| 纯图标按钮 | `IconButton::new(icon, label)` | 仅图标显示；`label` 为不绘制的元数据，不代表已接通原生无障碍桥接 |
| 布尔开关 | `Switch::new(checked)` | 调用方受控；支持点击、拖拽阈值、键盘（`Space`/`Enter`/方向键）；使用 `ControlStyle` 且零玻璃原语 |
| 标量范围调节 | `Slider::new(value)` | 调用方受控 `[min, max]` 滑块，支持磁性刻度、步长量化、甩动惯性与键盘步进；使用 `ControlStyle` |
| 二维 XY 调节 | `Pad::new(x, y)` | 调用方受控 `[0.0, 1.0]` XY 面板，支持可选 `Paint` 填充与键盘步进；使用 `ControlStyle` |
| 单选分段与标签栏 | `SegmentedControl`、`TabBar`、`TabItem` | 横向选项条与图标+标签栏；支持循环键盘导航，`TabBar` 自动跳过禁用项并附带胶囊过渡动画 |
| 组合自定义激活外观 | `InteractiveRegion`、`InteractionState`、`ControlStyle` | 提供悬停/按下/聚焦/禁用/选中状态与 `.child_with(...)`/`.child(...)`；不是手势识别套件 |
| 指针专用响应 | `MouseRegion` | 偏底层的指针钩子与光标行为；若目标是一般激活交互，优先使用现成控件 |
| 可关闭的瞬态提示 | `NotificationCard` | 可复用的消息组件，并非全局通知中心、定时器服务或系统 Toast API |

`Button`/`IconButton` 的 `on_click`、`IconButton` 的 `foreground_with`、`MouseRegion` 的 `on_enter`/`on_exit` 以及 `NotificationCard` 的关闭回调均接受 UI 局部的 `Fn(...) + 'static` 闭包（通过 `Rc` 存储）。局部 UI 状态请直接捕获 `Signal`，业务意图请使用 `Dispatcher`，参见[学习 WIDGET](learn.md)。`Button` 和 `IconButton` 可直接在其内置交互区域上调用 `.focus_handle(handle)`，无需再包一层 `Focus`。

### 按钮内容与外观

旧的直接接收文本的构造函数已移除，请使用 `Button::text(text)`。`Button::new()` 初始为空，可通过 `.child(...)` 传入组件或已有 `View`。以下四种内容形式都是常规的延迟描述：

```rust
use harbor_widget::{Button, Column, LucideIcon, view};
use harbor_widget::Component;
use harbor_widget::TextLabel;
use harbor_widget::scene::primitive::Color;

let controls = view! { Column::new() => {
    Button::text("Save");
    Button::icon(LucideIcon::Plus, "New");
    Button::new() => { TextLabel::new("Custom").foreground(Color::GREEN); }
    Button::new().child_with(|cx, state| {
        TextLabel::new(if state.pressed { "Release" } else { "Press" })
            .foreground(Color::BLUE).expect("finite foreground").build(cx)
    });
}};
```

快捷构造、`.child(...)`、`.child_with(...)` 以及宏块都指向**同一个槽位**：后设置的选择会覆盖先前的选择，重复的子节点不会追加，而空宏块会清空即便是快捷构造或构建器设置的内容。静态可证明的多余子节点会在编译期失败，否则在构造期失败（手写链返回 `ChildConstructionError`；普通 `view!` 触发 panic）。`.child_with` 的内容构建闭包在属于自己的子 Fiber 上运行并接收 `InteractionState`，拥有独立的 Hook 与订阅。

`Button` 默认使用 `theme.button`；`IconButton` 默认使用 `theme.icon_button`。两者共用表面与交互机制，可通过 `.style(ControlStyle)` 覆盖局部角色样式。内置 `Button` 的文本与图标前景色遵循同一套样式和交互状态；自定义子节点则保留各自显式设置的颜色，不会自动继承前景色。基于状态的自定义内容可以自行按状态选择呈现样式。

内置 `Button` 内容居中、单行显示，由 `TextLabel` 按渲染器字形步进（无字体资源时使用常规回退宽度）进行测量。空间狭窄时会优先保留图标与主题间距，然后对文本应用基于字素簇边界的省略号（`ellipsis`）；空间变宽后会恢复保留的完整文本。父级约束始终具有最高权威，即使小于内边距与图标尺寸之和也是如此。自定义子节点自行决定换行或截断策略。`IconButton` 始终只绘制图标：其 `label` 仅作元数据，而 `Button::icon(icon, text)` 会绘制可见文本。`IconButton` 的 `icon_size` 和 `foreground_with` 覆盖项保持原有作用域与交互时机，可通过 `get_label()` 查询未绘制的标签元数据。现有已设置样式的 `InteractiveRegion` 组合无需额外表面包装。

### 外观参数校验

直接传入的外观输入参数会返回 `Result`：包括 `Icon::size`、`IconButton::icon_size`、`TextField::padding`、`Separator::thickness`、常规 `foreground` 设置方法、`SizedBox`/`Align`/`Padding`/`Row`/`Column`/`Flex`/`Stack` 的 `::background`、`Separator::color`、控件 `style` 设置方法以及 `ThemeProvider::new`。尺寸与主题间距必须为有限且非负的数值（零合法）。纯色要求 RGBA 分量为有限浮点数（不限制必须在 `[0, 1]` 区间）。`ControlStyle::validate()` 会校验每个状态颜色及焦点环颜色；`Theme::validate()` 还会同时校验两个角色及间距。公开的配置结构体属于原始输入值，而非已校验令牌；报错信息会明确指出字段名与违背的规则。

`ThemeProvider::from_signal` 在每次消费主题值（包括第一次）时都会校验整个主题；`IconButton::foreground_with` 会在每次消费返回值时进行校验。动态产生的无效值会直接伴随字段名 panic，不存在静默回退或 panic 后的运行时恢复保证。这些提供器保持其原有的 UI 局部捕获与求值时机。

在挂载子节点或回调之前请先处理直接调用产生的错误。普通 `view!` 仅自动处理**最终节点**的 `Result`（出错时携带错误与源码位置 panic），不会自动解包链式调用的中间结果：

```rust
use harbor_widget::{Icon, LucideIcon, SizedBox, Theme, ThemeProvider, view};
use harbor_widget::scene::primitive::Color;

// Recoverable direct calls (inside a Result-returning function):
let icon = Icon::new(LucideIcon::Plus).size(18.0)?;
let icon = icon.foreground(Color::WHITE)?;
let themed = ThemeProvider::new(Theme::default())?.child(icon);

// Final fallible nodes work without an intermediate unwrap:
let box_view = view! { SizedBox::width(40.0).unwrap().background(Color::BLACK); };
# Ok::<(), Box<dyn std::error::Error>>(())
```

单个合法的有限标量并不保证派生组合后的布局数值仍在 `f32` 范围内：实际数值溢出仍会在布局阶段报错，该检查位于父级裁剪之前。合法的无限大父级上限及现有布局标量规则保持不变。

## 单行文本编辑

| 层级 | 可用 API | 职责范围 |
| --- | --- | --- |
| 一致编辑状态 | `TextEditingController`、`TextEditingValue`、`TextSelection` | 文本、选区/光标、输入法合成、修订版本、撤销历史与接受谓词 |
| 无修饰编辑器 | `EditableText` | 编辑输入、焦点、光标/选区几何、水平滚动与裁剪 |
| 带修饰输入框 | `TextField` | 在同一编辑器外组合内边距与 `BoxDecoration`；支持占位符、禁用与只读模式 |

`TextField` 和 `EditableText` 默认处于启用状态。`.disabled(true)` 禁用，`.disabled(false)` 启用；旧的 `.enabled(value)` 已移除（请迁移为 `.disabled(!value)`）。只读模式（`read_only`）独立控制，允许选中与复制。请使用 `TextField::new(controller.clone())`，不要另行维护一套平行的应用字符串编辑器。它本身已具备聚焦能力，直接调用 `.focus_handle(handle)` 即可，无需再外包一层焦点节点。

当前行为包括字素簇安全的导航/替换/删除、拖拽选区、Windows 常用编辑快捷键、撤销/重做以及带标签的剪贴板完成回传。公开位置索引是**对齐到扩展字素簇边界的 UTF-8 字节偏移量**，而非字符计数。`on_change` 仅在用户提交文本变更时触发；程序写入、移动选区及输入法预编辑（preedit）均不会触发。`on_submit` 接收 Enter 键修饰符；`on_escape` 将取消策略交由消费方处理。

这仅是单行纯文本编辑，不支持多行、密码掩码或富文本编辑。详情参见[Widget 文本输入](widget-input.md)。

## 路由焦点与命令

| 需求 | 可用 API | 约束说明 |
| --- | --- | --- |
| 稳定焦点请求 | `FocusHandle`、`Focus`；`Runtime::request_focus` / `WinitWindowHost::request_focus` | 保留句柄、将其挂载到目标控件，并向宿主/运行时请求聚焦 |
| 焦点遍历或运行时内模态路由 | `FocusScope`、`.modal(true)` | 单个运行时内的 Tab/Shift+Tab 与模态路由，并非跨窗口对话框方案 |
| 类型化快捷键路由 | `ShortcutMap<A>`、`KeyChord`、`ActionHandler<A>`、`ActionOutcome` | 最近的兼容祖先动作处理器可消费或放行；独立于 `Store` 队列 |
| 底层事件行为 | `input::event::UiEvent`、`input::event_ctx::EventCtx` | 捕获/目标/冒泡路由、焦点/指针捕获/重绘命令 |

使用 `KeyChord::new(key, modifiers)` 构造按键组合，并通过 `key()` / `modifiers()` 读取（字段为私有）。ASCII 字符键会归一化为小写，不改变修饰键，也不合并普通键与小键盘键；非 ASCII 字符保持原样。在同一个 `ShortcutMap` 实例中，第一个匹配的绑定生效（包括仅 ASCII 大小写不同的重复绑定）。这不会放宽 Harbor 在应用层的重复/冲突校验。

`View::new` 以及 `Signal` 的 `subscribe` / `unsubscribe` 均为内部接口，并非公开的构建或追踪 API。请通过 `Component` / `IntoChildView`、组件子节点设置方法或 `view!` 进行组合，需要显式身份时使用 `.keyed(...)`。扩展原语叶子请使用 `View::leaf`。在已挂载构建中通过 `BuildCx::track` 或 `Store::watch` 追踪外部状态，使用 `BuildCx::use_state` 管理 Hook 状态。单纯读取不会订阅，发布状态也不会自动唤醒宿主。通过 `Runtime::arena` 进行只读检查依然可用。

`Focus::new()`、`ShortcutMap::new()` 与 `ActionHandler::new(handler)` 初始均无子节点；`.child(...)` 会替换其单子槽位。宏块同样执行替换（`{}` 会清空）。`Focus` 使用 `.focus_handle(handle)`、`.tab_order(order)` 与 `.focusable(bool)`：不可聚焦并不代表一刀切地禁用子树输入，禁用控件与只读编辑各自保留独立策略。

`LayoutObserver::new(callback)` 必须传入回调；`from_shared_callback(handle)` 会保留共享回调句柄本身。通知仍在布局、绘制与脏状态收敛成功之后执行，而非测量过程中执行。

`Focus` 与标签未实现 Windows UIA、语义无障碍树或屏幕阅读器支持。应用快捷键优先级与跨窗口策略仍由应用程序自己控制。

## 表面样式

| 需求 | 可用 API | 约束说明 |
| --- | --- | --- |
| 继承的控件外观 | `ThemeProvider`、`Theme`、`ControlStyle`、`ControlColors`、`ControlVisualState` | 主题继承与单控件样式，并非本地化/书写方向/环境框架 |
| 填充、边框、圆角、外阴影、子裁剪 | `DecoratedBox`、`BoxDecoration`、`Border`、`BorderRadius`、`BoxShadow`、`ClipBehavior` | 布局中立装饰；绘制顺序为 阴影 → 背景 → 子节点 → 边框 |
| 可复用渐变填充或描边 | `Paint`、`LinearGradient`、`GradientStop` | 归一化盒坐标；2–8 个严格递增的色标；预乘线性 RGBA 插值 |
| 在表面后方渲染原生 Liquid Glass | `GlassStyle`、`GlassVariant`、`GlassToneMode`、`GlassTone`、`BackdropFilter::glass`、`GlassSurface`、`GlassGroup` | 基于共享 Mipmap 金字塔的真实局部背景采样，前景清晰且支持不透明回退；光学内部实现保持封装不外露 |
| Liquid Glass 浮层控件 | `GlassButton`、`GlassSwitch`、`GlassSlider`、`GlassPad`、`GlassSegmentedControl`、`GlassTabBar`、`GlassToolbar`、`GlassMenu`、`GlassContextMenu` | 在共享控件交互内核上叠加可配置的 `GlassStyle` 与抬升 `Lens`/`Morph` 动效；`.glass_enabled(false)` 回退到不透明绘制 |

带滤镜的场景必须通过 `Runtime::encode_frame` 渲染；仅绘制普通场景矩形无法走通完整的滤镜路径。

材质调参、半透明按钮样式、对比度与几何形状由使用方自行决定。本库不提供预设的 `Glass` 组件或搜索面板模板。详见[组合实战中的玻璃浮层例子](recipes.md)。

## 跳出常规绘制或布局

| 需求 | 可用 API | 约束说明 |
| --- | --- | --- |
| 根级浮层 | `Portal` | 跳出直接父节点的布局槽位、绘制顺序与裁剪；保留逻辑祖先与生命周期；不自动处理焦点、关闭或模态范围；[源码](../../../crates/harbor-widget/src/widgets/portal.rs) |
| 外部渲染/输入集成 | `ExternalSurface` | 提供 `on_draw`、`schedule_with`、`ime_with`、`on_input`、`on_unmount`；通过 `ExternalDrawId` 关联提供方；应用程序拥有嵌入的渲染器 |
| 标准原生窗口 | `winit::WinitWindowHostBuilder`、`WinitWindowHost`、`SharedGpu` | 受 `winit` feature 控制的单窗口宿主；应用程序拥有事件循环、业务逻辑与多窗口策略 |

浮层不是操作系统窗口。如需嵌入终端，请参阅[终端核心](../terminal/README.md)。

## 需要提前规划的能力边界

目前不提供通用模态对话框/菜单/弹出框服务、UIA 无障碍桥接、虚拟化集合视图、流式换行/网格/绝对定位布局套件、任意 SVG/图片/矢量路径/滤镜、完整富文本或并发渲染 API。
