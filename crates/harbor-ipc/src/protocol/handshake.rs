//! IPC handshake and server status frames.

use harbor_ipc_macros::{Decode, Encode};

/// Connection intent presented in `ClientHello`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum ConnectMode {
    Attach,
    FocusOnly,
    ProbeStatus,
    RequestQuit,
    Control,
}

/// Initial client handshake frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ClientHello {
    pub protocol_version: u32,
    pub client_pid: u32,
    pub mode: ConnectMode,
}

/// Live server status returned for `ConnectMode::ProbeStatus`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ServerStatusDto {
    pub server_pid: u32,
    pub tab_count: usize,
    pub attached: bool,
    pub portable: bool,
}

/// Result of the server's handshake validation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum HandshakeOutcome {
    Accepted,
    VersionMismatch { server_version: u32 },
    FocusedExisting,
    AlreadyAttached,
    Status(ServerStatusDto),
    Quitting,
}

/// Initial server handshake reply frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub struct ServerHello {
    pub protocol_version: u32,
    pub server_pid: u32,
    pub outcome: HandshakeOutcome,
}
