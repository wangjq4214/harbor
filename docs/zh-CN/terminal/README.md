# 终端核心

[English](../../terminal/README.md) | 简体中文

Harbor 的终端核心将字节流转换为保留的终端状态，并将结构化用户输入编码为终端协议字节。它可以不依赖窗口、PTY 进程或 GPU 独立使用；另有一个由宿主独立持有的可选 `wgpu` 渲染器，用于将该状态投影到宿主的渲染通道中。

Harbor 当前为预 1.0 版本的 Rust 工作区库。在外部项目中嵌入时请锁定仓库修订版本；它不提供稳定的 C ABI。

## 从这里开始

| 需求 | 阅读文档 |
| --- | --- |
| 理解文本单元、单元格、物理行/逻辑行、缓冲区、位置坐标与局部重绘区域（damage） | [核心概念](concepts.md) |
| 构建无头（headless）消费者，或接入自有原生宿主/渲染器 | [嵌入指南](embedding.md) |
| 查找常见转义序列、应答格式、示例以及刻意排除的特性 | [VT 参考](vt.md) |
| 排查 `TERM`、ConPTY、WSL、SSH 或 tmux 差异 | [兼容性](compatibility.md) |
| 决定终端输出对宿主可执行的操作边界，了解真实资源限制 | [安全边界](security.md) |

相关指南：[文档总索引](../README.md) · [应用指南](../app/README.md) · [Widget 工具包](../widget/README.md)。

## 最小无头模式示例

对于外部 Cargo 项目，请使用指向本地签出仓库的路径依赖（请按实际路径调整）：

```toml
[dependencies]
harbor-terminal = { path = "../harbor/crates/harbor-terminal", default-features = false }
```

将下面完整程序保存为该项目的 `src/main.rs` 并运行 `cargo run`。它仅解析受控字节，不会启动 Shell、GPU、窗口或产生剪贴板副作用。

```rust
use harbor_terminal::events::{ClipboardDelivery, TerminalOutputEvent};
use harbor_terminal::{Terminal, TerminalOptions};
use std::time::Instant;

fn main() {
    let options = TerminalOptions::new().clipboard_delivery(ClipboardDelivery::Discard);
    let mut terminal = Terminal::with_options(3, 20, options);
    terminal.put_bytes(b"hello\r\n\x1b[31mred\x1b[0m");

    let snapshot = terminal.snapshot();
    assert_eq!((snapshot.rows, snapshot.cols), (3, 20));
    assert_eq!(snapshot.cell_char(1, 0), 'r');
    assert_eq!(terminal.screen().cell(1, 2).raw_text(), "d");

    terminal.put_bytes(b"\x1b]0;controlled log\x07");
    assert_eq!(
        terminal.drain_output_events(),
        vec![TerminalOutputEvent::TitleChanged("controlled log".into())]
    );

    // 读取更新不会确认（acknowledge）该更新。此处未挂载任何渲染器。
    let update = terminal.read_update(Instant::now());
    assert_eq!(update.snapshot.cell_char(0, 0), 'h');
    println!("{} rows, {} columns", snapshot.rows, snapshot.cols);
}
```

仅调用 `new_headless` 并不会从默认特性构建中移除渲染器依赖。Cargo 特性具有叠加性：如果工作区中的其他依赖启用了 `harbor-terminal/renderer`，统一构建也会一并启用该特性。在将某次构建视为纯核心构建前，请先阅读[依赖选择](embedding.md#依赖选择)。

## 核心职责边界

```text
PTY/输出字节 -> 流式解析器 -> 屏幕网格与保留缓冲区
                               |             |
                         渲染器更新     有界内容读取
                               |             |
                          单基线投影     搜索 / 工具

宿主输入 -> TerminalEvent -> 按当前模式编码 -> PTY 输入
解析元数据 / 交互结果 -> 宿主策略 -> 可选宿主副作用
```

- `harbor-parser`：增量 UTF-8/VT 状态机与有界序列累积。
- `harbor-terminal`：解析器集成、单元格/历史存储、模式状态、选区/指针语义、读取契约、输入编码、调度时机与会话适配器。建议优先使用 `Terminal`，而非手动协调解析器的缓冲区切换请求。
- `harbor-pty`：会话端点与原生生命周期管理。当前已实现的实时产品路径为 Windows ConPTY；Unix PTY 为占位实现，而非原生 Unix 支持。
- `harbor-terminal/renderer`：具体的 `wgpu` 投影实现、字体/栅格资源与绘制编码。宿主拥有渲染器、设备/表面（surface）以及最终呈现。
- 应用程序负责路由、标签页生命周期、剪贴板权限、超链接激活以及其他操作系统级副作用。终端核心不依赖 `harbor-widget` 或 `winit`。
