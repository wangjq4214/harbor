//! Versioned local IPC protocol, framing codec, and Windows Named Pipe transport.

pub mod codec;
pub mod endpoint;
#[cfg(windows)]
pub mod process;
pub mod protocol;
#[cfg(windows)]
pub mod transport;

/// Wire protocol version checked during every client/server handshake.
pub const PROTOCOL_VERSION: u32 = 25;

/// Maximum serialized IPC frame size (64 MiB).
pub const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

/// Errors returned by IPC endpoint resolution, framing, handshake, or Named Pipe I/O.
#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("IPC I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("IPC frame size {len} exceeds maximum {max} bytes")]
    FrameTooLarge { len: usize, max: usize },

    #[error("unexpected end of IPC stream")]
    UnexpectedEof,

    #[error("IPC codec error: {0}")]
    Codec(String),

    #[error("IPC protocol version mismatch: client {client}, server {server}")]
    ProtocolMismatch { client: u32, server: u32 },

    #[error("a harbor-server instance is already listening on {0}")]
    ServerAlreadyRunning(String),

    #[error("no harbor-server instance is listening on {0}")]
    ServerUnavailable(String),

    #[error("IPC pipe closed")]
    PipeClosed,
}
