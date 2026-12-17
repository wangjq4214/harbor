# Widget 文本输入

[English](../../widget/widget-input.md) | 简体中文

[WIDGET 首页](README.md) · 上一篇：[父级驱动的 Flex 布局](flex-layout.md) · 下一篇：[组合实战](recipes.md)

`harbor-widget` 公开了 `TextEditingController`、`EditableText` 与 `TextField`。控制器拥有编辑状态，无修饰编辑器负责输入行为，而 `TextField` 则在编辑器外组合内边距与 `BoxDecoration`。应用内搜索框使用的是同一个 `TextField` 组件；查询长度上限与搜索命令仍归应用程序所有。

```rust
use harbor_widget::{TextEditingController, TextField};

let controller = TextEditingController::new("");
let field = TextField::new(controller.clone())
    .placeholder("Search")
    .on_change(|text| {
        // Submit application intent here; do not run search while painting.
        let _ = text;
    });
```

请将控制器保存在多次构建之外，或将其保留在组件 Hook 中。如果需要编辑状态跨重建持久存在，切勿在每次重建时新建控制器。输入框本身已具备聚焦能力：请直接通过 `.focus_handle(handle)` 并借助运行时/宿主请求其聚焦，不要再额外包一层焦点节点。

## 编辑契约

- 公开的选区与合成（composition）位置使用 UTF-8 字节偏移量。控制器会将无效偏移向后钳制到最近的扩展字素簇（extended grapheme）边界。光标移动与删除操作会保持组合字符序列、国旗序列与 ZWJ 表情符号完整不被拆散。
- `set_value` 同步更新关联状态；`set_text` 还会将光标移至末尾。当文本被拒绝时，两者均返回 `false` 且不发生变更。向构造函数传入非法初始文本会触发 panic。控制字符与 Unicode 行/段分隔符会被直接拒绝，而非转换为提交事件。
- `with_acceptance(initial, predicate)` 会在选区替换后对生成的已提交文本执行校验。应用程序可以借此施加自己的字节预算限制。
- `on_change` 仅在用户主动提交文本变更时触发；程序写入、移动选区与输入法预编辑均不会调用它。`on_submit` 接收 Enter 按键修饰符；`on_escape` 允许消费方实现自己的取消逻辑。
- Windows 编辑快捷键支持 `Ctrl+A/C/X/V/Z/Y` 以及 `Ctrl+Shift+Z` 重做。方向键、`Home/End`、`Shift` 扩选、`Backspace/Delete` 及指针拖拽均在局部处理编辑与选区。无关的应用快捷键保持原有的路由。已被编辑器消费的快捷键不会触发终端复制/粘贴或向 PTY 发送输入。
- 每次通过校验的替换记为一次撤销步骤，不按时间合并。历史记录最多保留 100 步操作（而非固定字节预算）。程序整体替换文本或值会清空撤销历史；输入法瞬态预编辑更新不会记入历史步骤。
- 复制与剪切仅使用已选中的源文本。剪切仅在剪贴板写入成功后才执行删除。若在异步期间发生失焦、控制器或修订号变更、节点移除或相关模式切换，带标签的粘贴/剪切回传结果将被忽略。
- 只读输入框允许选区与复制，但不允许用户修改文本；禁用输入框不接受任何编辑，并且从焦点遍历中排除。

两层编辑器均使用共享的 `VerticalDirection::{Up, Down}` 传给 `on_vertical_navigation`。它仅在输入法处理之后观察未带修饰键的上下导航，不负责水平导航；`Up`/`Down` 分别对应旧接口的 `false`/`true`。回调保留 UI 局部捕获、已提交文本数据/顺序与 Enter 修饰符语义。

## 呈现与宿主集成

`TextField` 支持 `.placeholder(...)`、`.padding(...)`、`.decoration(...)`、`.foreground(...)`、`.disabled(...)` 与 `.read_only(...)`。`EditableText` 暴露相同的编辑回调，但不带外层边框和内边距。`padding` 返回 `Result`，接受有限非负值（含零）；`foreground` 返回 `Result`，接受有限 RGBA 分量（不限于 `[0, 1]`）。在继续链式调用其他 setter 前请先处理中间的 `Result`。前景色仅作用于已编辑文本本身，不影响边框装饰、光标或选区高亮。编辑器内容会被裁剪，水平滚动确保当前光标始终可见。光标与选区是独立的绘制原语，而非文本中的字符。

当原生文本资源已初始化时，编辑定位使用 widget 渲染器字体在当前 DPI 下的光栅字形步进。未初始化这些资源的无头运行时会使用合成回退步进；这类无头测试不能证明原生排版或 IME 候选框定位的正确性。

`WinitWindowHost` 会执行带标签的 `ClipboardEffect::Editor` 请求，并通过 `Runtime::complete_clipboard` 回传结果。自定义宿主必须遵守同一请求/结果契约（读取成功返回文本，写入成功返回空字符串，错误内容不得泄露敏感数据）。将结果发给普通的 `dispatch` 无法替代定向完成调用。旧有的应用级剪贴板副作用以及终端粘贴/OSC 授权仍各自独立。

组件测试与排障方法请参阅[测试组件](testing.md)。
