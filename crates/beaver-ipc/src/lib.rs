//! Beaver 双进程 Windows Named Pipe JSON-RPC 2.0 通信层。

pub mod protocol;
pub mod transport;

pub use protocol::{AppToPlayer, IpcEnvelope, PlayerControlCommand, PlayerToApp};
pub use transport::{
    IpcError, IpcPipeClient, IpcPipeServer, IpcReader, IpcWriter, MAX_FRAME_BYTES,
    pipe_name_for_session,
};
