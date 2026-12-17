# 心智模型：描述、身份与工作流

[English](../../widget/concepts.md) | 简体中文

[WIDGET 首页](README.md) · 上一篇：[学习 WIDGET](learn.md) · 下一篇：[Widget 目录](catalog.md)

请从三个相互独立的生命周期来思考：**描述（description）会被重建，Fiber 会被保留，宿主（host）负责呈现帧**。混淆这三者会导致编辑器被重置、订阅失效或窗口永远无法唤醒。

## 迁移思路，而非照搬 API

| 常见概念 | Harbor 的模型 | 不要误以为 |
| --- | --- | --- |
| React render / Flutter widget build | `Component::build(&self, &mut BuildCx) -> View` 用于描述 UI | 具备 DOM、Flutter 引擎、CSS 或 Material 兼容性 |
| 组件身份 / Element 身份 | 保留的 Fiber 按兼容类型与同级局部 Key/位置匹配 | 支持跨父节点迁移状态或全局 Key |
| React Hook 状态 | 按序调用 `BuildCx::use_state` 槽位，内部持有 `Signal<T>` | 具备 React 的 setter 队列、渲染快照或自动批处理语义 |
| Flutter 编辑控制器 | `TextEditingController` 拥有一致的单行编辑状态 | 支持多行、密码框或富文本编辑 |
| React Portal / Flutter Overlay | `Portal` 在根浮层中绘制子节点并保留逻辑祖先关系 | 自带模态对话框服务、原生窗口或自动焦点陷阱 |
| 渲染后副作用 | 宿主执行 `RuntimeEffects`；外部叶子提供显式回调 | 具备 `useEffect`、依赖数组或通用生命周期钩子 |

这些类比仅用于帮助你建立心智框架，并不定义 Harbor 的具体行为规范。

## 身份决定局部生命周期

`View` 是短生命周期的描述值。Fiber 则保留 Hook、订阅关系、子节点和脏标记。带代际（generational）的 `FiberId` 用于区分已保留节点与后来复用同一 arena 槽位的新节点；应用代码通常应使用 `FocusHandle`，不要把内部 ID 缓存为持久身份。

协调（reconciliation）规则严格限定在同级父节点内部：

1. 在新旧同级列表中都唯一的 Key，可以在同级位置变化时复用兼容类型的 Fiber。
2. 未指定 Key 的子节点仅能在相同位置上复用兼容类型的无 Key 子节点。
3. 类型或 Key 不匹配会挂载全新状态。重复的同级 Key 会产生诊断信息，并且不会复用歧义身份。
4. 未匹配到的旧 Fiber 会被卸载，并清理订阅与输入引用。

可直接实现 `Component::key()` 或使用 `ComponentExt::keyed` 为组件赋予身份。支持同级重排，但不承诺将带 Key 子节点移动到其他父节点后仍保留状态。`Runtime::set_root` 会替换并拆卸旧的根节点，即使新描述看起来很相似。

**构建方式很重要：** 将组件传入 `.child(...)` / `view!`（根位置或子位置）会将其 `build` 延迟到自己的 Fiber 中；已经构建好的 `View` 在任何位置都会直接透传。在组合组件实现中急切调用子组件的 `.build(cx)` 会共享调用方的 `BuildCx`，这在某些组合场景下是有意为之，但它不构成独立的 Hook 边界。`BuildCx::stub()` 仅用于预构建描述，并不是带持久订阅的已挂载运行时。

## Signal 是拉取式的共享单元，而非渲染快照

`Signal<T>` 是 UI 线程上的 `Rc<RefCell<_>>` 句柄。多个克隆指向同一个值。`read()` 借用**当前**值；单纯调用 `read()` 不会自动订阅当前组件。外部拥有的 Signal 请调用 `cx.track(&signal)`，已发布的应用状态请调用 `store.watch(cx)`，Hook 创建的 Signal 则由 `cx.use_state(...)` 自动订阅其所属 Fiber。

`set(value)` 会立即替换值、递增版本号并标记已订阅的 Fiber 为脏。普通 Signal 即使写入相等的值也会触发上述流程；若 `T: PartialEq`，`Signal::new_distinct` 会抑制相等值的替换通知。在一次 `update` 之前多次写入会合并脏标记；下一次构建拉取到的是最新值，而非逐个中间值。这与 React 的渲染快照或排队更新器语义不同。

请在写入同一个 Signal 之前释放 `read()` 借用守卫；跨回调或跨写入长期持有借用可能会引发 panic。闭包若捕获 Signal 句柄，读取时看到的是最新值；若捕获拷贝出的标量值，则只持有该标量副本。请明确你需要哪种语义。

Signal 不是跨工作线程的消息机制。后台线程向 UI 发送意图应使用宿主通道或动作分发器并配合独立的宿主唤醒，在 UI 线程上修改 UI 状态。

## Hook 与生命周期：精确的公开边界

公开的状态 Hook 是 `BuildCx::use_state<T: Clone + 'static>(init: impl FnOnce() -> T) -> Signal<T>`。初始化函数仅在新建槽位时运行。槽位按调用顺序保留，因此请确保 Hook 调用是无条件且类型稳定的。`BuildCx::track<T: 'static>(&Signal<T>)` 用于追踪外部依赖；`theme()` 读取继承的主题。目前没有公开的 `use_effect`、`use_memo`、`use_ref`、`on_mount` 或通用的组件 `dispose` Hook。

不要把下列现有回调误认为通用 Hook 系统：

| 公开接口 | 使用场景与目的 |
| --- | --- |
| `ExternalSurface::on_unmount(Arc<ExternalUnmountFn>)`，其中 `ExternalUnmountFn = dyn Fn()` | 当保留的外部绘制叶子离开已挂载树时执行清理 |
| `ExternalSurface::on_draw`、`schedule_with`、`ime_with`、`on_input` | 外部渲染器、按需/截止时间调度、聚焦 IME 与树内输入适配器，而非组件挂载副作用 |
| `BuildCx::register_external_draw`、`register_external_schedule`、`register_external_ime` | 每次构建时的外部注册；通常通过 `ExternalSurface` 构建器提供 |
| `LayoutObserver::new(callback)` | 观察已提交的布局几何信息；不能替代构建期间执行业务逻辑 |
| `WindowPlatformHooks::configure_attributes`、`window_created`、`surface_ready` | 原生宿主构建期设置（与宿主生命周期绑定的保留状态），并非每个组件的 Hook |

请为长生命周期资源指定明确的所有者。替换根节点会拆卸组件局部状态；需要在根节点之外继续存活的状态应放在外部保留，并妥善清理外部注册和回调。

## 输入消费是返回值，而非副作用

路由输入遵循 捕获（capture）→ 目标（target）→ 冒泡（bubble）流程。处理函数返回 `EventHandled::Handled` 会在返回后停止后续遍历；返回 `Ignored` 则继续遍历。`PrimitiveLeaf::handle_event` 与 `ExternalSurface::on_input` 使用同一套契约。已经执行过的捕获阶段处理函数不会被撤销。常规外层激活控件会先让后代处理输入；而像滚动条接管自身浮层轨道这样有意在捕获阶段拦截的场景依然可行。

`EventCtx` 会累积焦点、指针捕获/释放、剪贴板、重绘和外部输入请求。即使事件被消费，这些请求依然会提交；返回 `Ignored` 的处理函数同样可以请求副作用。`Handled` 不会自动触发重绘；`invalidate_paint()` 也不会自动消费输入。公开的 `stop_propagation()` 方法已移除：请将输入处理函数迁移为直接返回 `Handled`，而不是寻找替代的上下文标志位。

悬停 `Enter`/`Leave` 与焦点切换通知属于独立投递。消费其中一个不能取消其他接收者应得的通知，也不能取消紧随悬停记录之后的标准 `Move` 事件。悬停重绘同样不能跳过 `Move` 自身的命令提交。消费某个事件不会自动消费后续的 `Up`/`Cancel`/`KeyUp`/IME 事件；这些序列仍由显式的指针、快捷键与输入法合成所有权规则控制。

`on_click`/`on_activate` 上报激活事件，`on_enter`/`on_exit` 观察边界变化；这些无返回值的回调不决定事件是否继续传播，由所属的输入处理函数做出该决定。具体示例可参考 `ExternalSurface::on_input` 的 `ExternalInputFn` 文档中可编译的消费/透传示例，以及 `tests/event_consumption.rs` 中的挂载回归测试。

## Action 是意图，而非状态

`Store<S, A>` 将状态 Signal 与先进先出（FIFO）动作收件箱结合在一起。`Dispatcher<A>` 可克隆且只写；当动作类型满足要求时可以跨线程传递。它自身不拥有归约器或副作用执行器。宿主或应用在安全的事件轮次边界排空动作、决定其业务含义、执行业务副作用并通过 `set_state` 发布新状态。

`ShortcutMap<A>` 将按键组合（key chord）映射到类型化动作；`ActionHandler<A>` 提供兼容的祖先处理函数。`ActionOutcome::Consumed` 会阻止触发该动作的键盘事件继续传播，而 `PassThrough` 表示放弃处理并允许路由继续。这类同步路由机制不同于 `Store` 的 FIFO 队列——处理函数可以将 `Store` 意图入队，但仍需宿主后续排空。

特别注意：**入队操作不会自动唤醒运行时**。对于后台生产者，发送动作与唤醒原生事件循环是两个独立的职责。即使在 UI 线程轮次内，也要显式安排归约/发布与运行时失效标记，不要假设 `dispatch` 会直接改变屏幕画面。

可运行示例请参阅[学习 WIDGET 中的计数器例子](learn.md)。

## 失效、副作用与画面呈现是不同阶段

```text
输入 / 后台结果
    → 意图入队 → 应用排空并归约 → 发布状态
    → 标记运行时工作 → update / reconcile / layout / paint
    → RuntimeEffects + 保留场景 → 宿主渲染并呈现
```

构建、布局、绘制和命中测试的脏标记用于区分不同类别的工作，但它们并不保证仅孤立执行某个组件：构建脏标记目前可能会从根节点重新构建。仅布局失效与重建组件是分开的；不要因为假定构建次数而在 `build` 中放入业务副作用。

`RuntimeEffects` 描述了重绘、等待/截止时间、光标、IME 与剪贴板请求。核心代码不直接执行原生平台副作用：`WinitWindowHost` 负责应用这些副作用并管理渲染表面结果；自定义宿主必须承担相同职责。带标签的编辑器剪贴板请求通过 `Runtime::complete_clipboard` 完成，而不是通过普通事件分发完成。

空闲的宿主应当进入等待状态，不要用持续轮询来掩盖遗漏的唤醒或失效接线。重绘请求不等于已呈现的帧。详见[组合实战](recipes.md)与[测试组件](testing.md)。
