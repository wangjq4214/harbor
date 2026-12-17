# 显式布局与可失败节点

[English](../../widget/layout.md) | 简体中文

[WIDGET 首页](README.md) · 上一篇：[Widget 目录](catalog.md) · 下一篇：[父级驱动的 Flex 布局](flex-layout.md)

布局是普通的组件树，而不是附着在节点上的样式包或一套通用的 `ComponentExt` 包装方法。`.keyed(...)`、`Button` 回调以及 `TextField` 的编辑配置都应保留在各自组件局部。外部的 `Padding` 也与 `TextField` 内部的字段内边距相互独立。

## 声明组件树

普通 `view!` 既接受组件/已有 `View`，也接受包含它们的最终 `Result`。无需在每个节点上手动写 `?` 或 `unwrap`，包括带有子块、选中的 `if`/`match` 分支以及循环生成的子节点：

```rust
use harbor_widget::{Align, CrossAxisAlignment, Alignment2D, Button, Column, Expanded,
    FlexOptions, Insets, Padding, Row, SizedBox, TextEditingController, TextField, view};
use harbor_widget::TextLabel;

fn main() {
    let controller = TextEditingController::new("");
    let tree = view! {
        Align::new(Alignment2D::TOP_RIGHT) => {
            SizedBox::width(440.0) => {
                Padding::new(Insets::all(8.0)) => {
                    Column::with_options(FlexOptions { gap: 8.0, ..Default::default() }) => {
                        TextLabel::new("Search");
                        Row::with_options(FlexOptions {
                            gap: 4.0,
                            cross_axis_alignment: CrossAxisAlignment::Center,
                            ..Default::default()
                        }) => {
                            Expanded::new() => { TextField::new(controller); }
                            Button::text("Close").on_click(|_| {});
                        }
                    }
                }
            }
        }
    };
    let mut runtime = harbor_widget::runtime::Runtime::new();
    runtime.set_root(tree);
    runtime.update(std::time::Instant::now());
}
```

表达式按顺序求值一次：同级按源码顺序求值，子节点先于父节点表达式求值。未选中的分支保持惰性求值；描述一个成功的组件也不会立即执行它的 `build`。若表达式为 `Err`，会在构造期携带实际错误及对应节点的源码文件、行号与列号直接 panic。这并非可失败的 `Runtime` 或事务回滚保证。

## 在手写 Rust 中恢复错误

请求的尺寸、间距以及每一条内边距边都必须为有限且非负的值（零合法）。构造函数与原始数值设置方法返回 `LayoutConfigError`。`Insets` 与 `FlexOptions` 只是普通输入结构体，本身并不保证已校验：

```rust
use harbor_widget::{Insets, LayoutConfigError, Padding, SizedBox, view};
use harbor_widget::TextLabel;

fn padded(width: f32) -> Result<Padding, LayoutConfigError> {
    let sized = SizedBox::width(width)?.child(TextLabel::new("content"));
    Ok(Padding::new(Insets { top: 2.0, right: 4.0, bottom: 2.0, left: 4.0 })?
        .child(sized))
}
fn main() {
    assert!(padded(f32::INFINITY).is_err());
    let valid = padded(-1.0).unwrap_or_else(|_| padded(200.0).unwrap());
    let _ = view! { valid; };
}
```

宏仅自动处理**最终**表达式的 `Result`。`SizedBox::width(100.0).child(...)` 不是合法的 Rust 链式调用：请先在宏外处理该 `Result`、使用 `map`，或改用 `SizedBox::width(100.0) => { ... }`。推荐借助局部选项变量而不是一长串可失败的链式调用。`Flex` 的默认配置仍为零间距、主轴 Start 对齐和交叉轴 Start 对齐；`Flex::with_options(axis, options)` 还需要显式指定主轴方向。`Row` 与 `Column` 保持各自的组件身份并共用同一套底层引擎（包括交叉轴 Stretch）。

标量合法性与几何合法性是分开的：两条相对的 `f32::MAX` 内边距可以成功构造，但它们相加会在布局阶段失败。合法的父级上限可以是无限大。布局错误仍维持既有的原子级几何提交行为；构造函数不会把布局错误变成宏 panic。

## 尺寸、槽位与包装顺序

- `SizedBox::new(Size)` 同时请求两个轴向；`width(f32)`/`height(f32)` 仅请求单轴。`requested_width()`/`requested_height()` 返回 `Option<f32>`；未指定并不等同于零或无限大。内部配置字段私有。
- 每个请求的轴向尺寸都会先被钳制到权威的父级区间内，再作为紧约束传给子节点。例如宽度 `440` 在上限 `300` 下会变为 `300`，在紧宽度 `500` 下会变为 `500`。省略的轴向继承父级约束并跟随子节点的自然尺寸（无子节点时为零），随后再满足父级最小下限。子节点放置在原点；背景色绘制在已分配的矩形上，不会隐式裁剪，也不会创建焦点停靠点。
- `SizedBox`、`Padding` 与 `Align` 各自拥有可选的 `SingleChild` 槽位。重复调用 `.child(...)` 会覆盖前值。挂载的宏块会替换暂存内容；`{}` 会清空内容。动态超额子节点在手写 `WithChildren` 中返回 `ChildConstructionError`，在普通宏中触发 panic；静态可证明的超额在编译期失败。真正的叶子节点（例如 `TextLabel`）拒绝一切子块，哪怕是空块或最终的 `Ok(leaf)`。
- `Align` 使用仅负责定位的 `Alignment2D`（`TOP_RIGHT`、`CENTER` 或显式水平/垂直定位），不提供 Flex 的 Stretch。`.insets(Insets)` 可失败，会同时缩减子节点约束与可用定位空间。有界轴向填满可用空间，无界轴向跟随自然尺寸。对齐产生的空白区域不参与命中测试。
- `Padding` 会改变子节点约束、偏移量以及自身/背景尺寸。装饰与裁剪包装器严格保持声明顺序：`Padding => DecoratedBox` 会向内缩进绘制与裁剪框；`DecoratedBox => Padding` 则连同内边距一并绘制与裁剪。切勿仅凭外框尺寸相同就随意调换包装顺序，也不要机械地用其他包装顺序替换 `Align` 的 `insets`。
- `Expanded`/`Flexible` 元数据只属于它的**直接** `Flex`/`Row`/`Column` 父节点。`Row => Expanded => Padding` 有效；`Row => Padding => Expanded` 属于误用，元数据不会穿透中间节点。
- `ConstrainedBox` 用于真实区间限制、上限控制以及依赖当前字体度量的 `max_height_with`。固定宽度加最大高度并不等同于双轴固定尺寸。

Key 仅在稳定的父级局部 Key/类型关系下保留身份。插入包装节点或改变其类型可能会重新挂载后代；Key 不承诺跨任意树结构重写保留状态。原生焦点/IME 与热重载拆卸行为取决于宿主生命周期。

配置查询方法为 `get_insets`（`Padding` 和 `Align`）、`get_decoration`/`get_clip_behavior`（`DecoratedBox`）、`get_options`（`Row`/`Column`/`Flex`）以及 `get_requested_width`/`get_requested_height`（`SizedBox`）。请求尺寸属于配置参数，而非测量后的几何结果。不可变值类型与控制器则保留各自原有的语义查询方法名。
