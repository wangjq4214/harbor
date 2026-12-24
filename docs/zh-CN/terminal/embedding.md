# 嵌入终端核心

[English](../../terminal/embedding.md) | 简体中文

[终端核心](README.md) · [核心概念](concepts.md) · **嵌入指南** · [VT 参考](vt.md) · [兼容性](compatibility.md) · [安全边界](security.md)

Harbor 提供的是一个 Rust 引擎与具体渲染器实现，而非通用渲染器 trait、C ABI 或完整的原生应用宿主。自定义嵌入方需自行承担下文列出的宿主职责。终端引擎本身不要求引入 Widget 运行时。

## 依赖选择

默认的 `renderer` 特性会引入可选依赖 `wgpu` 与 `pollster`。`render` 模块始终可用于 GPU 无关的几何、闪烁计时与文本度量类型（`RenderTarget`、`RenderViewport`、`CursorBlinkState`、`TextMetrics`、`FontBook`、`load_system_fonts`）；而 GPU 渲染管线（`TerminalRenderPipeline`、`SharedTerminalRenderResources`、`TerminalGpuAccess`、`alpha_mode_supports_transparency` 以及 `render::layers`）受 `render-pipeline` 特性门控。引擎同时依赖 `harbor-parser`、`harbor-pty`、`harbor-config` 与 `harbor-text`。

```toml
# 无头解析/状态/内容消费者：
harbor-terminal = { path = "../harbor/crates/harbor-terminal", default-features = false }

# 或者用于需要具体渲染器的宿主（二选一）：
# harbor-terminal = { path = "../harbor/crates/harbor-terminal" }
# 或显式声明：default-features = false, features = ["renderer"]
```

使用渲染器的宿主必须自行准备兼容的 `wgpu` 设备/队列/目标表面格式以及字体/度量配置。在本工作区中，这些能力由 `wgpu`、`harbor-text` 与原生宿主共同提供。若要派生内置的实时后端会话，宿主还会用到 `harbor_pty::PtyEndpoints` 与 `ShellCommand`；宿主项目需自行添加其直接依赖。

渲染管线层为私有实现；独立的层类型位于 `render::layers`。请使用 `presentation_stats()` 获取诊断统计，并通过管线级的视口/调色板/栅格/字体操作进行资源更新。`ScreenReader` 已被移除：请直接使用不可变的 `Screen::terminal_snapshot` 与 `Screen::selected_text`（可通过 `harbor_terminal::ext::Screen` 或 `terminal.screen()` 访问）。`clear_rgba` 与更新中的 `appearance` 暴露当前会话配色（不再保留陈旧的构造期 tint 读取器）。公开视口滚动统一为返回 `TerminalEventOutcome` 的 `command_scroll_up`、`command_scroll_down`、`command_page_up`、`command_page_down`、`command_scroll_to_top` 与 `command_scroll_to_bottom`。非 `notify;` 的 `OSC 777` 载荷（上限 4096 字节）以宿主中立的 `TerminalOutputEvent::Osc777Extension(Vec<u8>)` 暴露给宿主。

Cargo 特性具有叠加性。如果工作区中其他依赖启用了渲染器，请检查完整依赖树：

```sh
cargo tree -p harbor-terminal --no-default-features -e normal --prefix none
```

当整个依赖图中都禁用渲染器特性时，终端引擎不依赖 `wgpu`、`winit`、`arboard` 或 `harbor-widget`。

## 选择所有权模型

| 模型 | 入口点 | 宿主必须提供的内容 |
| --- | --- | --- |
| 仅解析/状态 | `Terminal::new_headless(rows, cols)` | 有序输出字节流；事件处理或丢弃策略；自身计算与保留副本的上限控制。不提供 PTY 写入能力。 |
| 内置实时后端 | 先创建无头引擎，再调用 `start_session_from_endpoints(endpoints, wake)` | `PtyEndpoints::spawn_shell` 配置、事件循环唤醒路由、宿主生命周期与安全策略；随应用分发的 Windows ConPTY 运行时。 |
| 测试/自定义流适配器 | `new_headless_with_io(rows, cols, reader, writer, wake)` | `Read + Send + 'static`、`Write + Send + 'static`、有序的 EOF/解除阻塞以及外部传输生命周期。这不是通用的原生 PTY 控制 API。 |
| 自定义投影 | `snapshot` / `read_update` | 单一且一致的增量渲染器基线，或独立管理的全量拷贝投影；几何与输入映射及呈现逻辑。 |

自定义流构造函数会启动一个读取线程，若线程创建失败则会 panic。它**不附带** `PtyControl`：无法代你调整外部传输尺寸或取消阻塞读取。其 `Drop` 路径也不具备 ConPTY 收割器（reaper）的取消/等待保证；请自行安排读取端的完成退出。对于内置实时会话，请优先使用可返回错误的 `start_session_from_endpoints`。切勿将底层的 reader/writer/control 部件拆散并抛弃其关闭所有者。

请将解析、屏幕变更、输入与更新确认全部序列化到逻辑所有者线程上执行。原生读取线程仅负责把字节放入队列并调用 `wake`；它绝不能回调引擎、执行渲染或触碰 UI 对象。`wake` 返回通知是否投递成功：仅当宿主确定会响应处理时才返回 `true`；返回 `false` 将停止泵送。通知会被合并，因此一次 `wake` 不对应一个字节块，且回调中绝不能阻塞等待逻辑线程。

## 实用宿主流程

以下为伪代码时序。反引号标出的终端方法名为公开 API；窗口、表面与事件循环操作均归宿主所有。

```text
CONSTRUCT
  通过 Terminal::builder(size)（或 TerminalOptions + Terminal::with_options）配置有界的网格尺寸、外观、历史上限、剪贴板、背景与尺寸策略。
  调用 .build()（默认配置也可使用 Terminal::new_headless(rows, cols)）。
  若使用内置实时后端，创建完整未拆分的 PtyEndpoints 束。
  若需要渲染：
    初始化宿主设备/队列、目标格式、字体集合与 TextMetrics。
    构造 TerminalRenderPipeline::new(gpu, surface_size, fonts, metrics,
                                      &terminal.read_update(now))。
    不要仅仅因为构造函数成功就确认（acknowledge）该初始更新。
  使用 terminal.start_session_from_endpoints(endpoints, wake) 挂载该完整捆绑。
  仅在所有可失败构造均成功后，才将会话与渲染器发布到宿主状态中。

WAKE / ABOUT TO SLEEP
  将唤醒路由到来源会话本身，而非当前恰好处于激活状态的标签页。
  调用 terminal.frame_demand(now)（此调用会排空队列中的输出）。
  排空 terminal.drain_output_events()；按宿主策略应用或丢弃每条请求。
  调度 demand.redraw_now 与最早的 demand.deadline。
  记录 demand.ordinary_present_eligible 以配合同步输出使用。

INPUT
  在送达终端之前，先解析宿主快捷键与粘贴授权。
  将输入映射为 TerminalEvent；调用 handle_event_with_outcome。
  应用返回的 redraw、capture_pointer、release_pointer 与超链接激活策略。
  同时排空任何由新摄取输出产生的元数据/副作用事件。

LIVE FRAME
  获取可用的宿主渲染目标；安全地延后零尺寸或被遮挡的表面。
  在使用新度量前，先同步渲染器栅格缩放比例与字体资源。
  调用 terminal.prepare_render_frame(target, renderer.metrics(), now)。
  读取 terminal.read_update(now)；保留这一精确值用于后续确认。
  确保 renderer.sync_viewport(viewport, grid_changed) 成功。
  确保 renderer.prepare(gpu, &update, terminal.blink_visible_at(now)) 成功。
  将 renderer.draw(&mut pass) 编码进宿主渲染通道。
  仅当该次投影已被安全消费后，才确认这个精确的 update 对象。
  宿主提交/呈现帧，处理表面或设备错误并调度重试。

CLOSE
  撤销该会话所有已排队的宿主副作用、输入路由、内容读取任务与唤醒路由。
  释放已挂载的回调/桥接克隆、渲染器与终端/会话所有权。
  让内置会话将读取线程/控制权移交至平台关闭收割器。
  宿主按自身资源生命周期释放表面与 GPU 设备资源。
```

务必在发布会话之前完成所有可能失败的构造步骤。保持未启动的 `PtyEndpoints` 捆绑完整，以便在初始化失败时安全关闭；绝不要发布半初始化的会话。

### 宿主不可遗漏的职责

- **独立于可见性的输出处理。** 隐藏的会话依然处于活跃状态。宿主可以推迟绘制，但必须明确选择何时排空输出与事件；有界队列满时最终会背压阻塞生产者。切勿仅仅因为标签页不可见就清除 damage。避免宿主侧产生无界的唤醒或事件队列。
- **调度时机。** 休眠前先查询帧需求，严格遵守光标闪烁或拖拽自动滚动的截止时间，并在收到输出、输入及几何变化时唤醒。`read_update` 是只读操作，不会排空 PTY 输出；而 `frame_demand` 会排空。请保持这一区分清晰。
- **同步输出恢复。** `?2026` 抑制的是普通画面呈现，而非字节解析。核心维护嵌套计数，但不内置挂钟看门狗超时。宿主需提供有界的恢复或强制实时呈现策略，且不可通过清零模式位来向 DECRQM 撒谎。
- **坐标映射。** 一致地提供 `RenderTarget` 的分配原点/尺寸、表面尺寸与缩放因子；将宿主指针坐标经由终端当前视口映射。不要依据过期模式预先编码鼠标坐标：队列中待解析的输出可能切换单元格/像素编码。注意区分物理像素坐标与滚轮增量单位。
- **输入优先级。** 协调路由键盘、指针、真实焦点得失、粘贴、预编辑（preedit）以及 IME 提交文本。在适用场景下，终端自身的鼠标上报模式优先级高于本地指针选区。遵守输入结果中的捕获/释放指针指示，并在失去焦点或组件卸载时取消交互。
- **输入法（IME）。** 预编辑只是瞬态叠加层状态，既不是屏幕文本，也不是 PTY 输入。将已提交的文本作为键盘 IME 输入路由一次即可；不要再重复注入合成按键事件，也不要在子进程回显之前提前移动光标。使用 `ime_candidate_position_with_metrics` 定位候选框，并在取消或失去焦点时清理组合输入状态。
- **副作用控制。** 标题、OSC 7 与 OSC 133 均为元数据。剪贴板请求与超链接激活必须经过宿主授权。核心发出的任何请求本身都不赋予系统访问权限；参见[安全边界](security.md)。
- **错误诊断。** 将输入、尺寸调整与启动错误显式呈现出来，而不要静默当作成功。当前读取线程与应答写入错误会写入日志，而不会作为逐条结构化宿主事件投递；请监听会话关闭状态并在不泄露敏感载荷的前提下展示恰当的宿主状态。

## 读取与确认契约

`TerminalUpdate` 是由引擎签发的不可变确认令牌，提供对其完整可见 `TerminalProjection` 与增量 damage 的只读访问。配置准备阶段仅返回 `TerminalProjection`，渲染器可以消费它，但引擎无法用它执行确认。其中的 `Ranges` 相对于该引擎最近一次已确认状态计算，引擎并不维护多订阅者各自独立的游标。请为每个基线配对单一渲染器。多个只读内容消费者可以并存；不支持多个增量渲染器共享同一次确认。

### 投影所有权与拷贝成本

`TerminalUpdate::snapshot` 是 `Arc<TerminalSnapshot>`。快照中的 `cells` 是一个 `SnapshotCells` 集合，支持平面 `usize` 索引、`get`、`len`、`is_empty`、`iter` 以及显式的合成修改操作。它不是连续的 `Vec<Cell>`：仅在消费者确实需要扁平持有副本时再调用 `cells.iter().cloned().collect::<Vec<_>>()`。按逻辑行读取时，优先使用 `snapshot.cell(row, col)` 或遍历所需的平面索引区间；该类型不提供任意切片索引或 `Vec` 式的增删扩容。

普通引擎读取会协调可见行的版本号并共享未变化的行，即便更早期的更新对象仍然存活。发生变化的行会复制其单元格与后缀；不存在“单格级共享”的承诺。引擎仅缓存最新可见行的行目录，而非全部历史回滚。每次读取仍需处理行元数据/damage 并分配少量的快照/更新元数据，因此这并非整帧 `O(1)` 保证；初始化、尺寸变更或全量重建时工作量可能是全量的。

请完整保留引擎签发的那个 `update` 对象用于确认。它的投影是不可变的（未实现 `DerefMut`）。如果需要渲染合成数据，请显式克隆 `update.projection()` 并修改那份脱离关联的 `TerminalProjection`，它不具备确认能力。克隆 `TerminalSnapshot` 会共享其中的行存储；合成单元格修改对触及的行（以及行目录）执行写时复制。从平面 `Vec` 构建 `SnapshotCells` 只会创建单一存储块，因此修改该存储块可能引发整块复制。

令牌有效性基于受检的变更修订号（mutation revision），它不同于语义内容读取修订号，也不同于投影确认/失效纪元。它会覆盖缓冲区/光标/配色/同步输出、选区/自动滚动、闪烁以及预编辑/背景遮罩状态。相关的 A → B → A 往返变更同样会拒绝旧确认。可变所有者访问在内部可能保守地使令牌失效；一次空的 PTY 调度轮询本身不会修改选区状态。确认过程不会执行逐格内容相等扫描来“复活”旧令牌。

下面是一个完整且可编译的**自定义投影**辅助示例，实际投影工作由调用方闭包提供。它不创建渲染器，也不呈现窗口帧：

```rust,no_run
use harbor_terminal::{Terminal, TerminalUpdate};
use std::time::Instant;

fn project_once(
    terminal: &mut Terminal,
    prepare_and_commit: impl FnOnce(&TerminalUpdate) -> bool,
) -> bool {
    let update = terminal.read_update(Instant::now());
    if !prepare_and_commit(&update) {
        // 在投影可能部分失败或状态不确定时保守地执行重建。
        terminal.invalidate_update();
        return false;
    }
    terminal.acknowledge_update(&update)
}
```

回调返回 `true` 必须意味着调用方已经完整保留了重放该状态所需的一切数据，而不仅仅是收到快照。返回 `false` 意味着状态或纪元已不再匹配：此时应保留待处理工作并获取新的更新，切勿在过期对象上重试循环。没有公开的手动清除 damage 的旁路方法。

参考桥接层在准备与绘制编码成功后即调用确认；这**并不证明操作系统已经把该帧显示到屏幕上**。宿主负责处理提交/呈现失败。若已保留的 GPU 数据依然可信，可以重放它；若 GPU 资源或投影状态变得不确定，请调用 `invalidate_update` 并执行重建，切勿确认失败的准备过程。在未强制建立完整基线的情况下依据局部范围更新去重建管线，不是安全的恢复策略。

当几何尺寸与输入映射依然有效时，保留绘制可以直接重放已提交的缓冲区。分配原点/尺寸/表面/缩放变化、字体度量变化、资源替换或待处理的完整重建，都需要执行相应的实时准备。参考桥接层通过 `retained_geometry_changed`、渲染器视口校验以及 `sync_raster_scale` 进行判断；DPI 资源变更也会使引擎投影失效。单元格脏区范围为 `Empty` 并不意味着光标、选区、预编辑或外观变更可以被忽略。

## 尺寸变更事务与失败行为

使用 `request_resize(TerminalSize { rows, cols })` 发布尺寸变更意图而不立即提交几何尺寸。它返回 `host::ResizeOutcome::{Unchanged, ConfigurationOwned, Pending(ResizeStatus)}`。通过轮询 `resize_status()` 来区分 `WaitingForReader`、`ReadyToCommit` 与 `Failed`；获取屏障失败并非就绪状态，但 `needs_advance()` 会涵盖失败后的清理流程。即使对隐藏会话，也应按 `resize_deadline` 调度并排空输出。请在宿主的每轮有界准入槽位中调用 `advance_resize()`；只有返回 `Committed(size)` 才表示新几何尺寸已正式发布，而失败会在释放读取端后返回 `Err`。对于多标签宿主，请启用 `use_host_resize_scheduling`（或 `TerminalOptions::host_driven_resize(true)`），以防止自动排空或绘制绕过准入控制。多会话原子配置事务位于 `harbor_terminal::host`；单会话同尺寸调色板/历史热更新请使用 `Terminal::apply_configuration(palette, history)`。尺寸最小会规范化为 1 行 2 列；ConPTY 的有符号 16 位上限依然生效。分配内存前应先行校验合理的最大尺寸。

内置实时会话会请求一个带纪元限定的读取屏障，中断阻塞中的读取，并按旧几何尺寸解析所有已完成的屏障前字节块。随后它在脱离实时模型的状态下准备新的屏幕与指针状态，调整 PTY 尺寸，最后通过所有权转移完成提交。无论是成功还是失败，屏障守卫都会恢复读取。超时（当前为 2 秒）、读取中断/控制错误、状态准备失败或 PTY 尺寸调整失败，均绝不会提交候选几何尺寸。

调整失败仍可能使新近摄取的**旧几何尺寸输出**变得可见；“resize 失败”并不意味着“没有任何输出被处理”。该屏障排序的是读取线程已观测到的数据块，而非仍滞留在操作系统管道中的所有字节。请跨尺寸变更完整保留解析器中的半截序列；切勿剥离应用的清屏/重绘序列，也不要重置解析器来人为制造边界。主屏幕重排与备用屏幕裁剪各自遵循既定损耗规则；尺寸变更不是无损归档操作。

兼容性包装方法 `try_resize_if_changed` 仅在提交成功时返回 `true`；`resize_if_changed` 会记录错误日志，而 `resize` 会丢弃该布尔值。`prepare_render_frame` 为独立引擎保留了这一便捷路径。需要感知错误或多标签协调的宿主，应当使用显式的请求/推进 API，并跟踪已提交的几何尺寸，而不仅仅是发起请求的分配尺寸。

## 销毁、EOF 与宿主故障

销毁（Drop）内置实时终端会将其读取线程 JoinHandle 与 `PtyControl` 移交给平台关闭协议。在 Windows 上，收割器会在关闭 ConPTY 之前先取消并观测读取线程退出，不会在 UI 线程上阻塞 join。销毁渲染器不会关闭 PTY。反之，当其他终端或桥接引用仍持有所有权时，关闭或隐藏原生表面也不会关闭会话。

读取端 EOF/断开连接不同于宿主主动关闭：宿主应排空剩余队列字节、观察 `is_session_closed`、取消待处理的剪贴板授权，并决定是否保留已退出的屏幕内容。断开连接会解除同步输出抑制，但不会丢弃保留的可搜索内容。不带读取线程的无头引擎在逻辑上始终保持打开状态。不要仅凭该布尔值推断子进程退出码或退出原因。

真正关闭时请释放所有回调克隆与待处理的宿主任务。若在脱离读取线程的情况下单独丢弃 `PtyControl` 将无法安全收割会话；防御性实现宁可泄漏资源，也不会在仍有活跃读取时强行关闭 ConPTY。请始终保持端点所有权完整，不要依赖这一兜底退路。
