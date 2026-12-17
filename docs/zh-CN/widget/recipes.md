# 组合实战

[English](../../widget/recipes.md) | 简体中文

[WIDGET 首页](README.md) · 上一篇：[Widget 文本输入](widget-input.md) · 下一篇：[测试组件](testing.md)

每段 Rust 代码都可以独立运行。第一个原生示例会打开真实窗口，其余示例均以无头方式运行。

## 1. 在标准原生宿主中挂载输入框

配置依赖时请启用 `harbor-widget` 的 `winit` feature，并添加 `winit = "0.30"`、`pollster = "1"` 与 `anyhow = "1"`（见 [crate README](../../../crates/harbor-widget/README.md)）。需在支持兼容 GPU 的交互式桌面环境中运行。

下面这个最小完整可执行程序由应用自己拥有事件循环，而 `WinitWindowHost` 拥有单个窗口、运行时、适配器、渲染表面与呈现生命周期。窗口关闭或发生致命帧错误时程序退出。这个小示例直接将启动失败视为致命错误；正式产品应自行决定错误界面或恢复策略。

```rust,no_run
use harbor_widget::{ControlFlowEffect, TextEditingController, TextField, view};
use harbor_widget::winit::{GpuWake, GpuWakeEvent, HostInitContext, WinitWindowHost, WinitWindowHostBuilder};
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

struct App { host: Option<WinitWindowHost>, wake: GpuWake }

fn apply_wait(event_loop: &ActiveEventLoop, wait: Option<ControlFlowEffect>) {
    if let Some(wait) = wait {
        event_loop.set_control_flow(match wait {
            ControlFlowEffect::Wait => ControlFlow::Wait,
            ControlFlowEffect::WaitUntil(at) => ControlFlow::WaitUntil(at),
            ControlFlowEffect::Poll => ControlFlow::Poll,
        });
    }
}

impl ApplicationHandler<GpuWakeEvent> for App {
    fn user_event(&mut self, event_loop: &ActiveEventLoop, _: GpuWakeEvent) {
        if let Some(fault) = self.host.as_ref().and_then(|host| host.gpu_fault()) {
            eprintln!("fatal GPU error: {fault}");
            event_loop.exit();
        }
    }
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.host.is_some() { return; }
        let builder = WinitWindowHostBuilder::new(
            Window::default_attributes().with_title("Harbor field"),
            |_context: HostInitContext<'_>, _setup: &()| {
                // A macro View needs no wrapper Component. Mount/build/hooks stay Runtime-owned.
                Ok::<_, anyhow::Error>(view! {
                    TextField::new(TextEditingController::new("")).placeholder("Type here");
                })
            },
        ).with_gpu_wake(self.wake.clone());
        self.host = Some(pollster::block_on(builder.build(event_loop))
            .expect("create native widget host"));
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop,
                    window_id: WindowId, event: WindowEvent) {
        let Some(host) = self.host.as_mut() else { return; };
        if host.window_id() != window_id { return; }
        if matches!(event, WindowEvent::CloseRequested) {
            self.host.take();
            event_loop.exit();
            return;
        }
        let outcome = host.handle_window_event(&event);
        apply_wait(event_loop, outcome.wait);
        if outcome.fatal.is_some() || outcome.frame.as_ref().is_some_and(|frame| frame.is_fatal()) {
            self.host.take();
            event_loop.exit();
        }
        // This root has no ExternalSurface and therefore no external input to drain.
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(host) = self.host.as_mut() {
            let outcome = host.about_to_wait(Instant::now(), None);
            if let Some(fault) = outcome.fatal {
                eprintln!("fatal GPU error: {fault}");
                event_loop.exit();
                return;
            }
            apply_wait(event_loop, outcome.wait);
        }
    }
}

fn main() -> Result<(), winit::error::EventLoopError> {
    let event_loop = EventLoop::<GpuWakeEvent>::with_user_event().build()?;
    let wake = GpuWake::new(event_loop.create_proxy());
    event_loop.run_app(&mut App { host: None, wake })
}
```

`build` 与 `build_with_output` 都接受 `IntoChildView + 'static` 作为根节点：普通 `Component`、宏生成的 `View` 或移入一次性工厂闭包的已有 `View` 均可。不要在工厂里手动调用 `Component::build` 去凑根节点 trait 约束。`build_with_output` 只会在宿主构造成功时一并返回应用启动输出。

可以将应用唤醒截止时间作为第二个参数传入 `host.about_to_wait(now, Some(deadline))`。即使窗口处于零尺寸或不可绘制状态，未来的宿主截止时间仍会保持为 `WaitUntil` 需求，而不会去获取/提交帧或盲目轮询动画。应用执行到期的业务工作并重新调度或移除截止时间；已过期的宿主输入会被忽略且不会请求重绘。运行时截止时间保持独立，窗口恢复后正常的合并渲染也会自动恢复。应用自身独立拥有的业务/通知定时器仍需由应用在最终等待仲裁中综合考虑。

多窗口场景下，请按 `WindowId` 路由事件、仲裁各宿主的等待请求（使用 `ControlFlowEffect::arbitrate`），并在合适时复用 `SharedGpu`。不要在窗口间共享焦点或渲染表面状态。上面的精简示例不包含多窗口管理或移动端挂起/恢复生命周期实现。

### GPU 通知与生命周期

引导创建首个宿主时必须调用 `.with_gpu_wake(GpuWake::new(proxy))`；若使用自定义用户事件类型，请在稳定可执行文件中为其实现 `From<GpuWakeEvent>`。复用 GPU 的次级宿主会继承引导 `Device` 的通知通道。该唤醒是设备级别的：收到唤醒后应检查所有相关宿主，而不仅仅是当前可见窗口。在批准关键业务动作前，请先检查事件/空闲返回值中的 `fatal`、帧结果中的 `FrameError::SharedGpu`，或显式调用非帧接口 `host.gpu_fault()`。Harbor 应用层会据此取消待确认操作并退出；widget crate 本身从不拥有进程退出策略。

设备创建后，`SharedGpu` 会立即安装真实的设备丢失（lost）与未捕获错误（uncaptured error）回调。这些回调仅持有弱引用共享状态，只记录首次分类诊断，并向代理发送一次唤醒信号。观测读取永远不会消费或重置该故障状态。内存不足（OOM）、意外设备丢失、校验错误与内部错误均视为致命故障；正常的 `Destroyed` 通知会被忽略。渲染表面丢失/过期/次优（lost/outdated/suboptimal）仍属于局部表面恢复范围，不会尝试重建 `Device`/`Queue`。

每个 `Device` 会运行一个可 `join` 的后台工作线程，每 50 ms 调用一次非阻塞的 `Device::poll(PollType::Poll)`，与 UI 是否可绘制无关。在 `wgpu-core 30` 中，即便没有重绘、动画或业务截止时间，这也能推进原生围栏（fence）进度并触发延迟回调。DX12 还会额外执行只读的 `GetDeviceRemovedReason` 查询：因为 `wgpu-hal 30` 单靠非阻塞围栏查询无法分类设备移除哨兵值。Vulkan 使用 wgpu 的围栏/时间线轮询与错误回调；物理故障检测仍取决于后端与驱动报告。该线程不会执行获取交换链、编码、提交或呈现操作，也不会引入渲染动画轮询（`Poll`）。后端/驱动的检测延迟不构成同步完成保证——一次已请求或已呈现的帧**并不**证明 GPU 已执行完毕，后续故障会在之后的唤醒或宿主边界到达。

最后一个 `SharedGpu` 所有者在销毁 `Device`/`Queue` 之前，会停止、唤醒并 `join` 该工作线程。任何回调都不会捕获 `Host`、`Runtime`、`Window` 或根工厂；代理关闭后发送唤醒是无害的。请把代理事件转换放在稳定的可执行文件中，切勿放在可热重载的世代模块里。借用外部 GPU 的调用方不得覆盖已安装的错误或设备丢失回调。先销毁 `Runtime`/根树再释放原生资源以及热重载释放屏障的规则保持不变。注意：合成校验与回调测试并不会模拟真实的驱动丢失、OOM 或 DLL 卸载条件。

### 接入应用控制器

参考[学习 WIDGET 中的计数器例子](learn.md)，将 `Store` 克隆保存在根组件之外：路由原生事件、排空并归约待处理动作，然后发布新状态。状态发布后，调用 `host.invalidate_external(ExternalInvalidation::new())` 处理构建失效，并应用返回的等待结果。后台分发方同样需要配合宿主/事件循环唤醒（例如 winit 用户事件）：线程处于休眠时失效代码无法运行。单纯调用 `host.request_frame()` 并不是状态归约器。

若嵌入了 `ExternalSurface`，请在树内 `.on_input(...)` 回调未消费该事件时，消费 `HostEventOutcome::external_input` 并交给对应桥接层。渲染器生命周期应由应用自己管理，通过 `on_draw`、`schedule_with`、`ime_with`、`on_input` 与 `on_unmount` 适配器挂接，而不是分叉改造 widget 事件循环。`schedule_with`/`ime_with` 配置的是按需查询的提供器而非事件队列：调度在空闲等待选择前被查询，IME 在聚焦时被查询，绘制仅在场景编码期间携带借用的帧作用域 GPU 访问权运行。提供器的 `Arc`/生命周期/线程约束保持不变；类型名称本身不保证跨热重载 DLL 世代的身份一致。

## 2. 将编辑控制器连接到类型化意图

将控制器与焦点句柄保留在重复构建之外。把已提交编辑、提交或取消动作作为应用意图入队；切勿在绘制期间或输入框 `build` 中执行搜索。由应用程序决定意图是代表搜索、重命名、过滤还是其他操作。

```rust
use harbor_widget::{FocusHandle, Store, TextEditingController, TextField};
use harbor_widget::runtime::Runtime;
use std::time::Instant;

#[derive(Clone)]
enum Intent { Changed(String), Submit, Cancel }

fn main() {
    let inbox = Store::<(), Intent>::new(());
    let controller = TextEditingController::new("");
    let focus = FocusHandle::new();
    let changed = inbox.dispatcher();
    let submitted = inbox.dispatcher();
    let cancelled = inbox.dispatcher();
    let field = TextField::new(controller.clone())
        .focus_handle(focus.clone())
        .placeholder("Name")
        .on_change(move |text| changed.dispatch(Intent::Changed(text.to_owned())))
        .on_submit(move |_modifiers| submitted.dispatch(Intent::Submit))
        .on_escape(move || cancelled.dispatch(Intent::Cancel));

    let mut runtime = Runtime::new();
    runtime.set_root(field);
    let _ = runtime.request_focus(&focus);
    let _ = runtime.update(Instant::now());
    assert!(controller.set_text("New name"));
    assert!(inbox.drain_actions().is_empty()); // programmatic writes do not on_change
    let _ = runtime.update(Instant::now());
}
```

在原生应用中，请调用 `host.request_focus(&focus)` 并应用返回的等待结果，不要直接丢弃运行时副作用。排空收件箱由应用程序自己负责；上例仅验证了程序写入不会触发 `on_change` 的通知边界，并不模拟用户输入或提交路由。

- `with_acceptance(initial, predicate)` 可对生成的已提交字符串施加应用级文本策略；被拒绝的替换会保持状态不变。不要默认把 Harbor 搜索框的 128 字节上限复制到无关输入框中。
- 程序替换文本或值会清空撤销历史；选区变动与 IME 预编辑不会触发已提交变更通知。如果应用发起的修改也必须触发一条业务命令，请显式发出该意图——不要指望 `on_change` 回显它。
- 公开位置索引采用对齐到字素簇边界的 UTF-8 字节偏移。请使用控制器提供的操作，不要手动做字节切片实现编辑。
- 带标签的 `ClipboardEffect::Editor` 结果必须通过 `Runtime::complete_clipboard` 回传。`WinitWindowHost` 已实现该路径；自定义宿主必须在读取成功时返回文本、写入成功时返回空字符串，并返回不含敏感内容的错误。切勿将完成结果送入普通 `dispatch`、记录到日志或复用终端粘贴授权。

完整规则见[Widget 文本输入](widget-input.md)。

## 3. 组合带局部玻璃效果的非模态 Portal

`Portal` 子节点使用根视口边界并在普通内容之上绘制，从而跳出声明位置父节点的布局槽位与裁剪区域，同时逻辑祖先与生命周期仍留在声明它的子树中。在 `Portal` 内部使用常规布局组件来定位面板；`Portal` 本身不参与命中测试，也不会自动请求焦点、点击外部关闭或建立模态作用域。

下面这个无头组合在右上角构造了一个带有真实局部背景模糊、半透明渐变填充和可选边缘折射的面板。这里的参数仅为示例消费端取值，**并非 Harbor 应用搜索框的预设材质参数**。

```rust
use harbor_widget::{BackdropFilter, BorderRadius, BoxDecoration,
    Column, DecoratedBox, EdgeRefraction, GradientStop, LinearGradient, Paint, Portal};
use harbor_widget::layout::Point;
use harbor_widget::scene::primitive::Color;
use harbor_widget::runtime::Runtime;
use harbor_widget::{BuildCx, Component};
use harbor_widget::{Align, Padding, TextLabel};
use std::time::Instant;

fn main() {
    let highlight = Color { r: 1.0, g: 1.0, b: 1.0, a: 0.12 };
    let veil = Color { r: 0.0, g: 0.0, b: 0.0, a: 0.04 };
    let gradient = LinearGradient::new(Point::new(0.0, 0.0), Point::new(1.0, 1.0),
        &[GradientStop::new(0.0, highlight), GradientStop::new(1.0, veil)])
        .expect("valid gradient");
    let radius = BorderRadius::all(12.0).expect("valid radius");
    let decoration = BoxDecoration::new().try_paint(Paint::from(gradient))
        .expect("valid paint").border_radius(radius);
    let panel = BackdropFilter::new(8.0).expect("valid blur")
        .border_radius(radius)
        .edge_refraction(EdgeRefraction::new(10.0, 2.0).expect("valid lens"))
        .child(DecoratedBox::new(decoration)
            .child(Padding::all(12.0).unwrap().child(TextLabel::new("Saved locally"))));
    let overlay = Portal::new().child(Align::new(harbor_widget::Alignment2D::TOP_RIGHT).insets(harbor_widget::Insets { top: 12.0, right: 12.0, bottom: 12.0, left: 12.0 }).unwrap()
        .child(panel));
    let mut runtime = Runtime::new();
    runtime.set_root(move |cx: &mut BuildCx| Column::new()
        .push_child(TextLabel::new("Ordinary background content"))
        .push_child(overlay.clone()).build(cx));
    let _ = runtime.update(Instant::now());
}
```

该示例仅构造界面描述，不会渲染截图。真实宿主必须通过 `Runtime::encode_frame` 编码帧（`WinitWindowHost` 已经如此）才能采样到此前已绘制的实际背景（包括嵌入的终端绘制）。纯色或单一背景自然只能看出很微弱的模糊/折射细节。前景文字会保持锐利；滤镜本身不是静态快照纹理，也不会移动命中测试几何。

### 可选具名材质输入

如需开启磨砂/色调调整与几何边缘高光（rim），可向滤镜附加材质：

```rust
use harbor_widget::{BackdropMaterial, BackdropRim, BackdropTone};

let material = BackdropMaterial::new(
    4.0, -0.1,
    BackdropTone { offset: 0.0, slope: 1.0, quadratic: 0.0, saturation: 1.02 },
    BackdropRim { highlight: 0.30, shade: 0.22 },
).expect("finite material inputs");
// filter.material(Some(material)); use None for the original blur/refraction path.
```

这些数值仅作演示，并非库内置产品预设。色调与边缘光均使用具名结构体而非位置数组。`BackdropMaterial::new` 会校验每个字段，失败时返回带有具体无效字段与规则的 `Result`。所有输入必须为有限浮点数；`sigma`、饱和度（`saturation`）与边缘光（`rim`）还必须为非负数；负的 `mix` 与色调系数仍然合法。合法输入保留既有上限：填充/模糊 `sigma` 上限 64dp，`mix` 范围 `[-1, 1]`，系数范围 `[-2, 2]`，饱和度上限 2，边缘光上限 1；折射宽度与位移上限分别为 64dp 和 32dp。超出上限的有限值会被钳制而非拒绝。默认情况下不隐式启用任何材质。只读方法 `frost()`、`tone()`、`rim()` 仅返回渲染器打包后的有效参数，它们不是按位置传参的配置入口。应用自有配方、背景采样、前景、布局及命中边界均不受影响。

请显式决定滤镜形状以及子节点的装饰与裁剪方式：滤镜圆角不会自动裁剪所有子内容。如果需要渐变描边，`Border::with_paint` 可复用同一套 `Paint` 抽象。无需新增玻璃专用组件或全窗口 Acrylic 设置。

对于交互式浮层，请保留焦点句柄、显式请求初始焦点，并自行决定关闭与焦点恢复策略。`FocusScope::modal(true)` 提供的是运行时内部路由机制，并非通用对话框产品或跨窗口输入门控。Harbor 的原生粘贴确认仍是独立的应用程序自决窗口策略。

## 4. 定位可关闭的通知卡片

该组件为 `NotificationCard`；详细输入结构位于 `harbor_widget::widgets::notification_card`。它只负责展示内容，不负责决定展示资格、消息语义、去重、超时自动关闭、关闭历史或焦点策略——这些均归应用程序所有。

```rust
use harbor_widget::{NotificationCard, Portal, PositionAlignment, view};
use harbor_widget::widgets::notification_card::{
    NotificationCardPlacement, NotificationCardStyle,
};
use harbor_widget::scene::primitive::Color;

let card = NotificationCard::new("Saved locally", || { /* caller dismisses */ })
    .title("Settings")
    .close_alignment(PositionAlignment::Start)
    .detail_foreground(Color::WHITE).expect("finite detail color")
    .placement(NotificationCardPlacement {
        horizontal: PositionAlignment::End,
        vertical: PositionAlignment::Start,
        inset: 12.0,
    }).expect("finite nonnegative inset");
let card = view! { card.style(NotificationCardStyle::default()); };
let overlay = Portal::new().child(card);
```

水平/垂直定位以及关闭按钮对齐仅接受 `PositionAlignment::{Start, Center, End}`，关闭按钮默认居中对齐（`Center`）。`Alignment2D` 使用同样的纯定位枚举；`CrossAxisAlignment::Stretch` 专用于真正的 Flex/Row/Column 交叉轴拉伸，不能将 Flex 枚举转换为定位对齐。旧代码中用于纯定位的 `Stretch` 请显式迁移为 `Start`。

样式、位置、`detail_foreground` 与显式关闭按钮样式的消费方法均返回 `Result`。字段公开的样式或定位结构体在消费时仍会再次校验，即便此前单独调用 `validate()` 已通过也是如此。所有样式尺寸与边距（`inset`）必须为有限非负数；`max_width` 必须为有限严格正数。可选的前景色/背景色、`detail_foreground` 与关闭按钮各状态颜色的 RGBA 分量必须为有限值，不限制在 `[0, 1]` 区间。单个合法大值组合后仍可能导致布局溢出错误；父级裁剪不会掩盖派生出的溢出。默认尺寸保持 `520dp` 最大宽度、`6dp` 圆角、`12dp` 左右/底部内边距、`32dp` 标题栏高度与 `36dp` 关闭按钮宽度。

只有 `view!` 宏的最终节点表达式会自动处理 `Result`（出错时携带字段与源码位置 panic）。上例中链式调用中间的可失败 setter 已显式处理；手写调用方也可选择恢复处理。过长的详情文本会自动换行并滚动，除非通过 `max_lines` 选择截断并显示省略号。`placement` 本身不会创建 `Portal`。上述无头构造仅用于校验配置；原生焦点与 GPU 实际呈现效果请在真实窗口宿主中验证。
