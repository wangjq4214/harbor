# WIDGET — 构建原生界面

[English](../../widget/README.md) | 简体中文

[文档首页](../README.md) · **WIDGET** · [终端核心](../terminal/README.md) · [应用指南](../app/README.md)

Harbor 的 **WIDGET** 层将 Rust 组件描述转换为保留式（retained）GPU 界面。它负责布局、控件、局部编辑状态、焦点与浮层；由应用程序拥有命令和策略，并由原生宿主拥有窗口与画面呈现。

Harbor 是预 1.0 工作区工具包，并非完整的桌面应用框架。在工作区外引用时，建议锁定具体的仓库修订版本。

## 选择阅读路径

| 阶段 | 如果你想要… | 阅读文档 |
| --- | --- | --- |
| 快速入门 | 构建第一棵组件树、保留状态并提交应用意图 | [学习 WIDGET](learn.md) |
| 核心概念 | 理解组件身份、Hook、Signal、Action、Effect 与失效重绘 | [心智模型](concepts.md) |
| 控件参考 | 查找现有控件及其支持边界 | [Widget 目录](catalog.md) |
| 显式布局 | 声明尺寸、内边距与定位，并处理无效配置恢复 | [显式布局与可失败节点](layout.md) |
| 布局契约 | 理解父级驱动的 Flex 尺寸分配、换行、对齐与错误行为 | [父级驱动的 Flex 布局](flex-layout.md) |
| 输入契约 | 理解单行编辑、选区、撤销/重做与剪贴板完成机制 | [Widget 文本输入](widget-input.md) |
| 组合实战 | 接入原生宿主、编辑控制器、玻璃浮层或通知卡片 | [组合实战](recipes.md) |
| 测试排障 | 编写无头组件测试、运行文档示例并排查集成边界 | [测试组件](testing.md) |

建议从 **学习 WIDGET** 起步，然后对照目录选择现成原语，避免重复造输入、焦点或绘制基础设施。“组合实战”展示的是当前 API 的常见组合用法，而非新增控件的提案。

## WIDGET 在整体架构中的位置

```text
Application（应用层）: 命令、已发布状态、会话、搜索策略
    ↓ 组件描述与入队意图 ↑
WIDGET: 协调（reconcile）→ 布局 → 输入路由 → 保留场景（retained scene）
    ↓ 运行时副作用 / 帧工作 ↑ 原生事件
Host（宿主层）: 窗口、剪贴板、IME、渲染表面、调度、呈现
```

- `Component` 描述一个 `View`；保留的 Fiber 拥有组件身份与 Hook 槽位。
- `Signal` 持有 UI 线程状态。写入会使订阅者失效；构建过程读取当前值。
- `Store` 将已发布状态与一次性动作（Action）分离。`dispatch` 仅将意图入队；它**不会**归约状态，也不会唤醒休眠的宿主。
- `WinitWindowHost` 提供标准的原生窗口集成。裸 `Runtime` 适合确定性测试和自定义宿主，但它本身不会创建窗口。
- `ExternalSurface` 用于嵌入外部拥有的渲染器。终端只是其中的一种使用者，而非 widget 库的依赖项。

## 安装与导览

请参阅 [crate README](../../../crates/harbor-widget/README.md) 了解路径依赖与 feature 开关。独立构建默认启用 wgpu 的默认后端；原生窗口宿主需要启用 `winit`。在 Windows 上，Harbor 默认启用 `backend-dx12`（仅链接 DX12）；使用 `--no-default-features --features backend-vulkan` 可仅链接 Vulkan，在默认特性下附加 `--features backend-vulkan` 则同时链接两者。

相关文档：[文档首页](../README.md)、[应用指南](../app/README.md) 与 [终端核心](../terminal/README.md)。
