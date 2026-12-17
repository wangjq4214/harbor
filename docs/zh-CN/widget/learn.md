# 学习 WIDGET

[English](../../widget/learn.md) | 简体中文

[WIDGET 首页](README.md) · 下一篇：[心智模型](concepts.md)

先构建组件树，再在多次构建间保留编辑器状态，最后将应用业务意图与已发布状态解耦。下面每个 Rust 代码块都是独立完整的示例，可搭配 `harbor-widget` 路径依赖直接作为 `main.rs` 运行（参见 [crate 配置说明](../../../crates/harbor-widget/README.md)）。这些示例以无头方式运行，不会打开窗口；原生窗口宿主集成请继续阅读[组合实战](recipes.md)。

## 1. 描述一个界面

组件接收 `BuildCx` 并返回 `View`。签名为 `Fn(&mut BuildCx) -> View + 'static` 的闭包本身也是组件。`view!` 宏同样生成 `View`：它会通过 `IntoChildView` 转换根节点和每个子节点，因此子组件的构建会延迟到协调阶段分配 Fiber 时进行，无需向宏传入上下文参数。`build` 阶段只负责描述界面，不应在其中启动 I/O 或执行应用命令。

```rust
use harbor_widget::{Column, runtime::Runtime, view};
use harbor_widget::TextLabel;
use std::time::Instant;

fn main() {
    let mut runtime = Runtime::new();
    runtime.set_root(view! {
        Column::new().gap(8.0) => {
            TextLabel::new("Hello, Harbor");
            TextLabel::new("A description, not a native control handle");
        }
    });
    let effects = runtime.update(Instant::now());
    assert!(effects.request_redraw);
}
```

`set_root` 接受一个组件或 `view!` 描述；根 Fiber 归 `Runtime` 所有，并在首次 `update` 时具体化该描述并收集待处理的渲染工作与副作用。请求重绘（`request_redraw`）并不等于帧已呈现——宿主必须负责渲染并呈现该场景。

`.child(component)` 会将该组件的构建延迟到协调阶段为其分配独立 Fiber 时再执行。第 3 步展示了等效的 `view!` 写法。对于带状态的子组件，应优先使用延迟构建：直接急切调用子组件的 `.build(cx)` 会把它的 Hook 放进调用方的槽位序列中，而不是赋予它独立的身份。

常用组件、`Component`/`BuildCx`/`View` 以及构建 trait（`IntoChildView`、`WithChildren`、`ComponentExt`）建议直接从 `harbor_widget` 根模块导入；详细配置结构保留在各自所属的子模块中，无需 prelude。

子节点的挂载方式由组件自身决定：叶子节点不允许子块；单子容器通过 `.child(value)` 替换其唯一槽位；`Row`、`Column`、`Flex` 和 `Stack` 通过 `.children(values)` 替换列表，通过 `.push_child(value)` / `.extend_children(values)` 追加节点。`=> { ... }` 块是一次性替换而非追加；空块会清空已有内容，而普通值语句会保留已有内容。`Align` 只拥有单个子节点（叠加层请使用 `Stack`）。`InteractiveRegion::child` 与 `.child_with` 互相替换。

单子容器的静态超额子节点以及叶子节点的任何子块都会在编译期报错。依赖运行时的动态列表会在构造期校验：手写 `.with_children(Children)` 返回 `ChildConstructionError`；普通 `view!` 会在失败时 panic，并报告接收者、允许数量及传入数量。外部自定义组件可实现公开的 `WithChildren`，将 `type Capability` 设为 `SingleChild` 或 `MultiChild`，遵循同样的替换/清空规则；`Children::into_single` 可以在不构建组件的情况下校验并替换 `Option<View>`。

**动手试试：** 再添加一个标签，或把 `Column` 换成 `Row`。在添加 `Expanded` 或滚动约束前，请先阅读[父级驱动的 Flex 布局](flex-layout.md)：这里的布局由父级约束决定，而非 CSS 模型。

## 2. 在多次构建间保留编辑状态

切勿在每次构建时重新创建编辑控制器。请将其句柄保存在 Hook 中（或存放在生命周期长于构建过程的应用自有对象中）。下例中的控制器在组件挂载期间仅初始化一次。

```rust
use harbor_widget::{TextEditingController, TextField, runtime::Runtime};
use harbor_widget::{BuildCx, Component, View};
use std::time::Instant;

struct Draft;
impl Component for Draft {
    fn build(&self, cx: &mut BuildCx) -> View {
        let retained = cx.use_state(|| TextEditingController::new("Hello"));
        let controller = retained.read().clone();
        TextField::new(controller)
            .placeholder("Write a greeting")
            .build(cx)
    }
}

fn main() {
    let mut runtime = Runtime::new();
    runtime.set_root(Draft);
    let _effects = runtime.update(Instant::now());
}
```

`use_state` 返回共享句柄 `Signal<T>`，而不是 React 风格的 `[value, setter]` 元组。这里由 `Signal` 持有控制器；控制器统一管理文本、选区、输入法合成与撤销历史，编辑器内部直接订阅其编辑状态，无需每帧把另一个字符串拷贝回输入框。

请确保每次构建时 Hook 的调用顺序和类型保持一致；同一槽位上的类型不匹配会触发 panic。卸载组件会丢弃组件局部的 Hook 保留状态；调用 `set_root` 替换根节点属于彻底拆卸重建，而不是常规的状态更新。

**在原生宿主中尝试：** 在文本中间输入、选中并替换文本，然后触发一次无关的重建——控制器状态不会被重置。

## 3. 直接更新局部 UI 状态

普通 UI 回调可以直接捕获局部 `Signal`。跨多次构建时请保留显式克隆，并在写入状态前结束读借用。纯局部计数器无需引入动作队列。

```rust
use harbor_widget::{Button, Column, runtime::Runtime, view};
use harbor_widget::{BuildCx, Component, View};
use harbor_widget::TextLabel;
use std::time::Instant;

struct LocalCounter;
impl Component for LocalCounter {
    fn build(&self, cx: &mut BuildCx) -> View {
        let count = cx.use_state(|| 0u32);
        cx.track(&count);
        let value = *count.read();
        view! { Column::new().gap(8.0) => {
            TextLabel::new(format!("Count: {value}"));
            Button::text("Increment").on_click(move |_| {
                let next = *count.read() + 1;
                count.set(next);
            });
        } }
    }
}

fn main() {
    let mut runtime = Runtime::new();
    runtime.set_root(LocalCounter);
    let _effects = runtime.update(Instant::now());
}
```

## 4. 发送业务意图并发布结果

对于业务操作，按钮应当将应用意图入队，而不是在回调中直接运行归约器或平台副作用。`Store<S, A>` 分为明确的两端：`watch(cx)` 订阅已发布状态，`dispatcher()` 为回调提供仅写动作的发送能力。

下面这个完整示例同时包含了一个极简的**应用侧**归约器。在 `main` 中直接调用分发器模拟的是宿主在事件轮次中已投递的动作，而不是模拟指针输入。

```rust
use harbor_widget::{Button, Column, Store, view};
use harbor_widget::{BuildCx, Component, View};
use harbor_widget::TextLabel;
use harbor_widget::runtime::Runtime;
use std::time::Instant;

#[derive(Clone, Copy)]
enum CounterAction { Increment }

#[derive(Clone)]
struct Counter { store: Store<u32, CounterAction> }

impl Component for Counter {
    fn build(&self, cx: &mut BuildCx) -> View {
        let count = *self.store.watch(cx); // end the borrow before callbacks run
        let actions = self.store.dispatcher();
        view! { Column::new().gap(8.0) => {
            TextLabel::new(format!("Count: {count}"));
            Button::text("Increment")
                .on_click(move |_| actions.dispatch(CounterAction::Increment));
        } }
    }
}

fn reduce_pending(store: &Store<u32, CounterAction>) {
    let actions = store.drain_actions();
    if actions.is_empty() { return; }
    let mut next = *store.state().read();
    for action in actions {
        match action {
            CounterAction::Increment => next += 1,
        }
    }
    store.set_state(next);
}

fn main() {
    let store = Store::new(0);
    let mut runtime = Runtime::new();
    runtime.set_root(Counter { store: store.clone() });
    let _ = runtime.update(Instant::now());

    store.dispatcher().dispatch(CounterAction::Increment);
    assert_eq!(*store.state().read(), 0); // dispatch did not reduce anything
    reduce_pending(&store);              // application event-turn boundary
    assert_eq!(*store.state().read(), 1);
    assert!(runtime.update(Instant::now()).request_redraw);
    assert!(store.drain_actions().is_empty()); // intent was consumed once
}
```

`Button::on_click` 在 UI 线程上接受 `Fn(&mut EventCtx) + 'static`，支持直接捕获 `Signal` 或 `Rc`。请用 `Dispatcher` 表达业务意图，而非仅仅为了满足回调的线程约束。`Signal` 始终归 UI 线程所有，切勿用 `Arc<Mutex<_>>` 包装它来与后台线程共享。

**重要：** `Dispatcher::dispatch` 只做入队操作。它不会唤醒运行时、调度帧渲染、执行副作用或发布状态。你需要在输入路由完成后排空队列、在 UI 线程执行归约、发布状态，并确保宿主处理失效通知。后台发送方还需要配合事件循环唤醒机制，仅靠收件箱无法唤醒休眠中的窗口。

## 5. 为重复子节点赋予身份

当列表项可能重排时，导入 `harbor_widget::ComponentExt` 并为组件调用 `.keyed(stable_id)`。例如 `.child(TextLabel::new("Saved").keyed("save-status"))` 指定了稳定的同级局部身份。Key 在同一父节点下必须唯一；不要在每次构建时生成新 Key，也不要把易变的显示文本当作 ID。

未指定 Key 的子节点仅在相同同级位置上匹配兼容类型。带 Key 的子节点可以在同级重排时保留局部状态，但跨任意父节点移动不保证保留状态。类型或 Key 变更会主动重置该身份。详细规则见[心智模型](concepts.md)。

## 下一步

- 从 [Widget 目录](catalog.md) 中挑选合适控件。
- 在[组合实战](recipes.md)中学习原生宿主生命周期、控制器回调与浮层组合。
- 在[测试组件](testing.md)中了解组件测试与原生集成排查方法。
