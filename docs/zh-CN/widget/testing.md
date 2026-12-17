# 测试组件

[English](../../widget/testing.md) | 简体中文

[WIDGET 首页](README.md) · 上一篇：[组合实战](recipes.md)

使用无头运行时测试验证状态、协调、布局与路由事件；使用原生窗口宿主验证剪贴板/IME、字体度量、DPI 与实际画面呈现。

全仓库范围的测试命令以及 GPU/原生测试分类详见[开发者测试指南（英文）](../../developer/testing.md)。

## 一个小巧的确定性测试

下面这个独立的 Rust 示例演示了显式订阅与拉取语义。它在构建函数中记录重建次数仅作为测试观测手段，切勿将这种做法当作生产环境 `build` 函数中执行业务副作用的模式。

```rust
use harbor_widget::{runtime::Runtime, signal::Signal};
use harbor_widget::{BuildCx, Component};
use harbor_widget::TextLabel;
use std::{cell::RefCell, rc::Rc, time::Instant};

fn main() {
    let state = Signal::new(0_u32);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let input = state.clone();
    let observations = seen.clone();
    let mut runtime = Runtime::new();
    runtime.set_root(move |cx: &mut BuildCx| {
        cx.track(&input);
        let value = *input.read();
        observations.borrow_mut().push(value);
        TextLabel::new(format!("{value}")).build(cx)
    });
    let _ = runtime.update(Instant::now());
    state.set(1);
    state.set(2);
    assert_eq!(*state.read(), 2); // immediate shared-cell value, before a build
    assert!(runtime.update(Instant::now()).request_redraw);
    assert_eq!(&*seen.borrow(), &[0, 2]); // build pulls latest value
}
```

编写交互测试时，请通过 `Runtime` 路由 `UiEvent` 事件，而不是直接跳过输入系统调用动作分发器。请按需覆盖约束与窗口缩放、焦点遍历与禁用行为、Unicode 选区与编辑、以及浮层裁剪与关闭等场景。

## 运行文档示例

在仓库根目录执行：

```bash
python scripts/docs/check_examples.py --include-readmes
```

该脚本会在 `target/docs-examples` 下的独立 Cargo 验证工程中，依据工作区路径依赖编译并运行 Markdown 文档中的示例。单独运行 `cargo test -p harbor-widget --doc` 不会覆盖这些指南文档。原生事件循环示例标记为 `rust,no_run`：它会参与编译检查，但不会打开窗口。无头示例不会运行原生剪贴板、IME 或 GPU 呈现。

对于原生组件，请额外检查真实按键输入、IME 组合与取消、剪贴板、窗口缩放以及小数 DPI 缩放。对于背景滤镜组件，请在动态变化的内容之上测试，并确认前景文字始终保持清晰锐利。

## 按边界定位问题

- **状态改了但界面没有重建：** 外部 `Signal` 是否调用了 `cx.track`？`Store` 是否调用了 `watch`？入队的动作是否已排空并发布？后台生产者是否唤醒了宿主？
- **编辑器状态被意外重置：** 是否在 `build` 中新建了控制器、改变了 Key/类型/父节点，还是用 `set_root` 替代了状态发布？
- **浮层位置对了但焦点不对：** `Portal` 不自动提供初始焦点、外部点击关闭或模态拦截，请显式检查 `FocusHandle` 归属与路由配置。
- **无头几何正确但原生光标位置不对：** 检查实际字体资源、DPI 与宿主 IME 定位；合成回退度量不能验证原生排版。
- **玻璃效果看起来只是普通半透明：** 检查背后是否有真实且有变化的背景内容、绘制顺序是否正确以及是否经过了完整的 `Runtime::encode_frame` 编码路径；纯色背景很难观察到模糊效果。

进一步契约请参阅[Widget 文本输入](widget-input.md)与[父级驱动的 Flex 布局](flex-layout.md)。
