//! Release A/B benchmark for ADR 0149 (async bounded PTY writer & 64 KiB ConPTY pipes).
//!
//! Run without GPU dependencies:
//!   cargo run --release -p harbor-terminal --no-default-features --example pty_io_bench

use std::hint::black_box;
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use harbor_terminal::__bench::attach_custom_io;
use harbor_terminal::input::{
    TerminalEvent, TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase,
};
use harbor_terminal::{Terminal, TerminalSize};

// ── Shared mock I/O endpoints & stats ─────────────────────────────────────────

/// Reader that parks cleanly until `TerminalPty::drop` unparks it on teardown.
struct ParkReader;

impl Read for ParkReader {
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        std::thread::park();
        Ok(0)
    }
}

#[derive(Clone, Default)]
struct WriteCounters {
    write_calls: Arc<AtomicUsize>,
    bytes_written: Arc<AtomicUsize>,
}

impl WriteCounters {
    fn calls(&self) -> usize {
        self.write_calls.load(Ordering::Acquire)
    }

    fn bytes(&self) -> usize {
        self.bytes_written.load(Ordering::Acquire)
    }
}

/// Simulates a stalled downstream PTY/SSH pipe by sleeping `delay` per `write`.
struct SlowWriter {
    delay: Duration,
    counters: WriteCounters,
}

impl SlowWriter {
    fn new(delay: Duration) -> (Self, WriteCounters) {
        let counters = WriteCounters::default();
        (
            Self {
                delay,
                counters: counters.clone(),
            },
            counters,
        )
    }
}

impl Write for SlowWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        self.counters.write_calls.fetch_add(1, Ordering::Relaxed);
        self.counters
            .bytes_written
            .fetch_add(buf.len(), Ordering::Release);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Zero-sleep sink for measuring unblocked steady-state fast-path overhead.
struct SinkWriter {
    counters: WriteCounters,
}

impl SinkWriter {
    fn new() -> (Self, WriteCounters) {
        let counters = WriteCounters::default();
        (
            Self {
                counters: counters.clone(),
            },
            counters,
        )
    }
}

impl Write for SinkWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        black_box(buf.len());
        self.counters.write_calls.fetch_add(1, Ordering::Relaxed);
        self.counters
            .bytes_written
            .fetch_add(buf.len(), Ordering::Release);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct LatencyStats {
    median: Duration,
    p95: Duration,
    max: Duration,
    total: Duration,
}

fn summarize(mut samples: Vec<Duration>, total: Duration) -> LatencyStats {
    assert!(!samples.is_empty(), "samples must not be empty");
    samples.sort_unstable();
    let len = samples.len();
    let median = samples[len / 2];
    let p95_idx = ((len as f64 * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(len - 1);
    LatencyStats {
        median,
        p95: samples[p95_idx],
        max: samples[len - 1],
        total,
    }
}

fn fmt_dur(d: Duration) -> String {
    let ns = d.as_nanos();
    if ns < 1_000 {
        format!("{ns} ns")
    } else if ns < 1_000_000 {
        format!("{:.2} us", ns as f64 / 1_000.0)
    } else {
        format!("{:.2} ms", ns as f64 / 1_000_000.0)
    }
}

fn speedup(sync: Duration, async_dur: Duration) -> String {
    let a = async_dur.as_secs_f64();
    if a <= 0.0 {
        "inf".into()
    } else {
        format!("{:.1}x", sync.as_secs_f64() / a)
    }
}

fn build_terminal<W: Write + Send + 'static>(writer: W) -> anyhow::Result<Terminal> {
    let terminal = Terminal::builder(TerminalSize { rows: 24, cols: 80 }).build();
    attach_custom_io(terminal, ParkReader, writer)
}

// ── Scenario 1: Slow Consumer / Backpressure Stall Latency ────────────────────

fn bench_slow_consumer() -> anyhow::Result<()> {
    println!("=== Scenario 1: Slow Consumer / Backpressure Stall Latency (Sync vs Async) ===");
    println!(
        "{:<22} {:<8} {:>12} {:>12} {:>12} {:>12} {:>10}",
        "Case", "Path", "Median", "p95", "Max", "CallerTotal", "Speedup"
    );
    println!("{}", "-".repeat(94));

    let payload = b"echo hello world"; // 16 B
    for &(stall_ms, count) in &[(10_u64, 20_usize), (50_u64, 8_usize)] {
        let stall = Duration::from_millis(stall_ms);
        let label = format!("{stall_ms}ms stall x {count}");

        // Sync baseline: direct blocking Write::write_all on the caller thread.
        let (mut sync_writer, sync_counters) = SlowWriter::new(stall);
        let mut sync_samples = Vec::with_capacity(count);
        let sync_t0 = Instant::now();
        for _ in 0..count {
            let t0 = Instant::now();
            sync_writer.write_all(black_box(payload))?;
            sync_samples.push(t0.elapsed());
        }
        let sync_total = sync_t0.elapsed();
        let sync_stats = summarize(sync_samples, sync_total);
        assert_eq!(sync_counters.bytes(), count * payload.len());

        // Async current: non-blocking Terminal::write_pty queued onto writer thread.
        let (async_writer, async_counters) = SlowWriter::new(stall);
        let mut terminal = build_terminal(async_writer)?;
        let mut async_samples = Vec::with_capacity(count);
        let async_t0 = Instant::now();
        for _ in 0..count {
            let t0 = Instant::now();
            terminal.write_pty(black_box(payload))?;
            async_samples.push(t0.elapsed());
        }
        let async_total = async_t0.elapsed();
        let async_stats = summarize(async_samples, async_total);

        assert!(
            terminal.wait_for_pty_writer_idle(Duration::from_secs(10)),
            "writer did not drain within 10s"
        );
        assert_eq!(async_counters.bytes(), count * payload.len());
        drop(terminal);

        println!(
            "{:<22} {:<8} {:>12} {:>12} {:>12} {:>12} {:>10}",
            label,
            "Sync",
            fmt_dur(sync_stats.median),
            fmt_dur(sync_stats.p95),
            fmt_dur(sync_stats.max),
            fmt_dur(sync_stats.total),
            "1.0x"
        );
        println!(
            "{:<22} {:<8} {:>12} {:>12} {:>12} {:>12} {:>10}",
            "",
            "Async",
            fmt_dur(async_stats.median),
            fmt_dur(async_stats.p95),
            fmt_dur(async_stats.max),
            fmt_dur(async_stats.total),
            speedup(sync_stats.total, async_stats.total),
        );
    }
    println!();
    Ok(())
}

// ── Scenario 2: High-Rate MouseMove Burst Coalescing ──────────────────────────

fn bench_mouse_move_coalescing() -> anyhow::Result<()> {
    println!("=== Scenario 2: High-Rate MouseMove Burst Coalescing (200 moves @ 2ms stall) ===");
    const EVENTS: usize = 200;
    let stall = Duration::from_millis(2);

    // Sync baseline: format SGR mouse move and write synchronously each event.
    let (mut sync_writer, sync_counters) = SlowWriter::new(stall);
    let mut sync_samples = Vec::with_capacity(EVENTS);
    let sync_t0 = Instant::now();
    for i in 0..EVENTS {
        let col = (i % 78) + 1;
        let row = ((i / 78) % 22) + 1;
        let t0 = Instant::now();
        let seq = format!("\x1b[<35;{col};{row}M");
        sync_writer.write_all(black_box(seq.as_bytes()))?;
        sync_samples.push(t0.elapsed());
    }
    let sync_total = sync_t0.elapsed();
    let sync_stats = summarize(sync_samples, sync_total);

    // Async current: enable SGR any-event mouse tracking (1003 + 1006) on Terminal.
    let (async_writer, async_counters) = SlowWriter::new(stall);
    let mut terminal = build_terminal(async_writer)?;
    terminal.process_output(b"\x1b[?1003h\x1b[?1006h");

    let mut async_samples = Vec::with_capacity(EVENTS);
    let async_t0 = Instant::now();
    for i in 0..EVENTS {
        let col = (i % 78) as f32;
        let row = ((i / 78) % 22) as f32;
        let t0 = Instant::now();
        terminal.handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
            (col, row),
            TerminalPointerPhase::Move,
            TerminalPointerButton::None,
            1,
        )))?;
        async_samples.push(t0.elapsed());
    }
    let async_total = async_t0.elapsed();
    let async_stats = summarize(async_samples, async_total);

    assert!(
        terminal.wait_for_pty_writer_idle(Duration::from_secs(10)),
        "mouse writer did not drain within 10s"
    );
    let sync_calls = sync_counters.calls();
    let async_calls = async_counters.calls();
    assert!(
        async_calls >= 1 && async_calls < sync_calls,
        "expected mouse move coalescing (sync_calls={sync_calls}, async_calls={async_calls})"
    );
    drop(terminal);

    let reduction_pct = (1.0 - async_calls as f64 / sync_calls as f64) * 100.0;
    println!(
        "{:<8} {:>12} {:>12} {:>12} {:>12} {:>14} {:>12} {:>10}",
        "Path", "Median", "p95", "Max", "CallerTotal", "WriteSyscalls", "Coalesced", "Speedup"
    );
    println!("{}", "-".repeat(98));
    println!(
        "{:<8} {:>12} {:>12} {:>12} {:>12} {:>14} {:>12} {:>10}",
        "Sync",
        fmt_dur(sync_stats.median),
        fmt_dur(sync_stats.p95),
        fmt_dur(sync_stats.max),
        fmt_dur(sync_stats.total),
        sync_calls,
        "0.0%",
        "1.0x"
    );
    println!(
        "{:<8} {:>12} {:>12} {:>12} {:>12} {:>14} {:>12} {:>10}",
        "Async",
        fmt_dur(async_stats.median),
        fmt_dur(async_stats.p95),
        fmt_dur(async_stats.max),
        fmt_dur(async_stats.total),
        async_calls,
        format!("{reduction_pct:.1}%"),
        speedup(sync_stats.total, async_stats.total)
    );
    println!();
    Ok(())
}

// ── Scenario 3: Windows Anonymous Pipe Burst Absorption (4 KiB vs 64 KiB) ────

#[cfg(windows)]
mod win_pipe_bench {
    use super::*;
    use std::ffi::c_void;
    use std::mem::ManuallyDrop;
    use std::ptr;

    type RawHandle = *mut c_void;
    const INVALID_HANDLE_VALUE: RawHandle = -1isize as RawHandle;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreatePipe(
            h_read_pipe: *mut RawHandle,
            h_write_pipe: *mut RawHandle,
            lp_pipe_attributes: *const c_void,
            n_size: u32,
        ) -> i32;
        fn ReadFile(
            h_file: RawHandle,
            lp_buffer: *mut c_void,
            n_number_of_bytes_to_read: u32,
            lp_number_of_bytes_read: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
        fn WriteFile(
            h_file: RawHandle,
            lp_buffer: *const c_void,
            n_number_of_bytes_to_write: u32,
            lp_number_of_bytes_written: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
        fn CloseHandle(h_object: RawHandle) -> i32;
    }

    struct OwnedPipeHandle(RawHandle);

    // SAFETY: Win32 anonymous pipe HANDLEs can be closed or transferred across threads
    // when uniquely owned.
    unsafe impl Send for OwnedPipeHandle {}

    impl OwnedPipeHandle {
        fn raw(&self) -> RawHandle {
            self.0
        }

        fn into_raw(self) -> RawHandle {
            let h = self.0;
            let _ = ManuallyDrop::new(self);
            h
        }
    }

    impl Drop for OwnedPipeHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn create_pipe(size: u32) -> anyhow::Result<(OwnedPipeHandle, OwnedPipeHandle)> {
        let mut read: RawHandle = ptr::null_mut();
        let mut write: RawHandle = ptr::null_mut();
        let ok = unsafe { CreatePipe(&mut read, &mut write, ptr::null(), size) };
        if ok == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok((OwnedPipeHandle(read), OwnedPipeHandle(write)))
    }

    fn write_all_pipe(handle: RawHandle, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            let chunk_len = data.len().min(u32::MAX as usize) as u32;
            let mut written: u32 = 0;
            let ok = unsafe {
                WriteFile(
                    handle,
                    data.as_ptr().cast::<c_void>(),
                    chunk_len,
                    &mut written,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "WriteFile wrote 0",
                ));
            }
            data = &data[written as usize..];
        }
        Ok(())
    }

    fn measure_nonblocking_capacity(pipe_size: u32) -> anyhow::Result<usize> {
        let (read, write) = create_pipe(pipe_size)?;
        let written_bytes = Arc::new(AtomicUsize::new(0));
        let progress = Arc::clone(&written_bytes);
        let write_raw = write.into_raw() as usize;

        let writer = std::thread::spawn(move || {
            let write_handle = OwnedPipeHandle(write_raw as RawHandle);
            let chunk = [b'x'; 1024];
            for _ in 0..256 {
                if write_all_pipe(write_handle.raw(), &chunk).is_err() {
                    break;
                }
                progress.fetch_add(chunk.len(), Ordering::Release);
            }
        });

        // Wait until the writer stalls on a full kernel pipe buffer (no progress for 100 ms).
        let mut last = written_bytes.load(Ordering::Acquire);
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let now = written_bytes.load(Ordering::Acquire);
            if now == last {
                break;
            }
            last = now;
        }

        // Closing the read handle unblocks WriteFile immediately with ERROR_BROKEN_PIPE.
        drop(read);
        let _ = writer.join();
        Ok(written_bytes.load(Ordering::Acquire))
    }

    fn measure_delayed_burst(
        pipe_size: u32,
        burst_bytes: usize,
        reader_delay: Duration,
    ) -> anyhow::Result<Duration> {
        let (read, write) = create_pipe(pipe_size)?;
        let read_raw = read.into_raw() as usize;
        let reader = std::thread::spawn(move || {
            let read_handle = OwnedPipeHandle(read_raw as RawHandle);
            std::thread::sleep(reader_delay);
            let mut buf = [0_u8; 8192];
            let mut total = 0_usize;
            loop {
                let mut n: u32 = 0;
                let ok = unsafe {
                    ReadFile(
                        read_handle.raw(),
                        buf.as_mut_ptr().cast::<c_void>(),
                        buf.len() as u32,
                        &mut n,
                        ptr::null_mut(),
                    )
                };
                if ok == 0 || n == 0 {
                    break;
                }
                total += n as usize;
            }
            total
        });

        let payload = vec![b'a'; burst_bytes];
        let t0 = Instant::now();
        write_all_pipe(write.raw(), &payload)?;
        let elapsed = t0.elapsed();
        drop(write);
        let drained = reader.join().expect("reader thread panicked");
        assert_eq!(drained, burst_bytes);
        Ok(elapsed)
    }

    pub fn run() -> anyhow::Result<()> {
        println!(
            "=== Scenario 3: Windows Anonymous Pipe Burst Absorption (0/~4 KiB vs 64 KiB) ==="
        );
        const OLD_DEFAULT_SIZE: u32 = 0;
        const NEW_CONPTY_SIZE: u32 = 64 * 1024;
        const BURST_BYTES: usize = 32 * 1024;
        const READER_DELAY: Duration = Duration::from_millis(20);

        let old_cap = measure_nonblocking_capacity(OLD_DEFAULT_SIZE)?;
        let new_cap = measure_nonblocking_capacity(NEW_CONPTY_SIZE)?;

        let old_burst = measure_delayed_burst(OLD_DEFAULT_SIZE, BURST_BYTES, READER_DELAY)?;
        let new_burst = measure_delayed_burst(NEW_CONPTY_SIZE, BURST_BYTES, READER_DELAY)?;

        println!(
            "{:<28} {:>16} {:>16} {:>12}",
            "Metric", "Old (nSize=0)", "New (64 KiB)", "Gain"
        );
        println!("{}", "-".repeat(76));
        println!(
            "{:<28} {:>13} KiB {:>13} KiB {:>11.1}x",
            "Max non-blocking pipe burst",
            old_cap / 1024,
            new_cap / 1024,
            new_cap as f64 / old_cap.max(1) as f64,
        );
        println!(
            "{:<28} {:>16} {:>16} {:>12}",
            "32 KiB burst (20ms reader)",
            fmt_dur(old_burst),
            fmt_dur(new_burst),
            speedup(old_burst, new_burst),
        );
        println!();
        Ok(())
    }
}

#[cfg(not(windows))]
mod win_pipe_bench {
    pub fn run() -> anyhow::Result<()> {
        println!(
            "=== Scenario 3: Windows Anonymous Pipe Burst Absorption (skipped on non-Windows) ===\n"
        );
        Ok(())
    }
}

// ── Scenario 4: Unblocked Steady-State Fast-Path Overhead (Regression Guard) ──

fn bench_fast_path_overhead() -> anyhow::Result<()> {
    println!("=== Scenario 4: Unblocked Steady-State Fast-Path Overhead (Regression Guard) ===");
    const WARMUP: usize = 3;
    const SAMPLES: usize = 11;

    // 4a: single keystrokes (4 B), 128 per batch (< 256 queue item cap).
    let key_payload = b"\x1b[A\r"; // 4 B
    let key_batch = 128_usize;

    let (mut sync_sink, sync_key_counters) = SinkWriter::new();
    let mut sync_key_batches = Vec::with_capacity(SAMPLES);
    for round in 0..(WARMUP + SAMPLES) {
        let t0 = Instant::now();
        for _ in 0..key_batch {
            sync_sink.write_all(black_box(key_payload))?;
        }
        let per_call = t0.elapsed() / key_batch as u32;
        if round >= WARMUP {
            sync_key_batches.push(per_call);
        }
    }
    let sync_key_stats = summarize(sync_key_batches, Duration::ZERO);

    let (async_sink, async_key_counters) = SinkWriter::new();
    let mut terminal_key = build_terminal(async_sink)?;
    let mut async_key_batches = Vec::with_capacity(SAMPLES);
    for round in 0..(WARMUP + SAMPLES) {
        let t0 = Instant::now();
        for _ in 0..key_batch {
            terminal_key.write_pty(black_box(key_payload))?;
        }
        let per_call = t0.elapsed() / key_batch as u32;
        assert!(terminal_key.wait_for_pty_writer_idle(Duration::from_secs(5)));
        if round >= WARMUP {
            async_key_batches.push(per_call);
        }
    }
    let async_key_stats = summarize(async_key_batches, Duration::ZERO);
    assert_eq!(
        sync_key_counters.bytes(),
        (WARMUP + SAMPLES) * key_batch * key_payload.len()
    );
    assert_eq!(
        async_key_counters.bytes(),
        (WARMUP + SAMPLES) * key_batch * key_payload.len()
    );
    drop(terminal_key);

    // 4b: medium paste chunks (4 KiB), 64 per batch (256 KiB < 1 MiB byte cap).
    let paste_payload = vec![b'p'; 4096];
    let paste_batch = 64_usize;

    let (mut sync_paste_sink, sync_paste_counters) = SinkWriter::new();
    let mut sync_paste_batches = Vec::with_capacity(SAMPLES);
    for round in 0..(WARMUP + SAMPLES) {
        let t0 = Instant::now();
        for _ in 0..paste_batch {
            sync_paste_sink.write_all(black_box(&paste_payload))?;
        }
        let per_call = t0.elapsed() / paste_batch as u32;
        if round >= WARMUP {
            sync_paste_batches.push(per_call);
        }
    }
    let sync_paste_stats = summarize(sync_paste_batches, Duration::ZERO);

    let (async_paste_sink, async_paste_counters) = SinkWriter::new();
    let mut terminal_paste = build_terminal(async_paste_sink)?;
    let mut async_paste_enqueue = Vec::with_capacity(SAMPLES);
    let mut async_paste_drained = Vec::with_capacity(SAMPLES);
    for round in 0..(WARMUP + SAMPLES) {
        let t0 = Instant::now();
        for _ in 0..paste_batch {
            terminal_paste.write_pty(black_box(&paste_payload))?;
        }
        let enqueue_per_call = t0.elapsed() / paste_batch as u32;
        assert!(terminal_paste.wait_for_pty_writer_idle(Duration::from_secs(5)));
        let drained_per_call = t0.elapsed() / paste_batch as u32;
        if round >= WARMUP {
            async_paste_enqueue.push(enqueue_per_call);
            async_paste_drained.push(drained_per_call);
        }
    }
    let async_paste_enqueue_stats = summarize(async_paste_enqueue, Duration::ZERO);
    let async_paste_drained_stats = summarize(async_paste_drained, Duration::ZERO);
    assert_eq!(
        sync_paste_counters.bytes(),
        (WARMUP + SAMPLES) * paste_batch * paste_payload.len()
    );
    assert_eq!(
        async_paste_counters.bytes(),
        (WARMUP + SAMPLES) * paste_batch * paste_payload.len()
    );
    drop(terminal_paste);

    println!(
        "{:<30} {:<16} {:>12} {:>12} {:>14}",
        "Workload", "Path", "Median/call", "p95/call", "Throughput"
    );
    println!("{}", "-".repeat(88));
    println!(
        "{:<30} {:<16} {:>12} {:>12} {:>14}",
        "4 B keystroke (x128/batch)",
        "Sync",
        fmt_dur(sync_key_stats.median),
        fmt_dur(sync_key_stats.p95),
        "-"
    );
    println!(
        "{:<30} {:<16} {:>12} {:>12} {:>14}",
        "",
        "Async (enqueue)",
        fmt_dur(async_key_stats.median),
        fmt_dur(async_key_stats.p95),
        "-"
    );

    let sync_mib_s =
        (paste_payload.len() as f64 / (1024.0 * 1024.0)) / sync_paste_stats.median.as_secs_f64();
    let async_enqueue_mib_s = (paste_payload.len() as f64 / (1024.0 * 1024.0))
        / async_paste_enqueue_stats.median.as_secs_f64();
    let async_drained_mib_s = (paste_payload.len() as f64 / (1024.0 * 1024.0))
        / async_paste_drained_stats.median.as_secs_f64();

    println!(
        "{:<30} {:<16} {:>12} {:>12} {:>11.1} MiB/s",
        "4 KiB paste (x64/batch)",
        "Sync",
        fmt_dur(sync_paste_stats.median),
        fmt_dur(sync_paste_stats.p95),
        sync_mib_s
    );
    println!(
        "{:<30} {:<16} {:>12} {:>12} {:>11.1} MiB/s",
        "",
        "Async (enqueue)",
        fmt_dur(async_paste_enqueue_stats.median),
        fmt_dur(async_paste_enqueue_stats.p95),
        async_enqueue_mib_s
    );
    println!(
        "{:<30} {:<16} {:>12} {:>12} {:>11.1} MiB/s",
        "",
        "Async (drained)",
        fmt_dur(async_paste_drained_stats.median),
        fmt_dur(async_paste_drained_stats.p95),
        async_drained_mib_s
    );
    println!();
    Ok(())
}

fn main() -> anyhow::Result<()> {
    println!("Harbor PTY I/O Benchmark — ADR 0149 (Async Bounded Writer & 64 KiB ConPTY Pipes)");
    println!();
    bench_slow_consumer()?;
    bench_mouse_move_coalescing()?;
    win_pipe_bench::run()?;
    bench_fast_path_overhead()?;
    Ok(())
}
