use std::marker::PhantomData;
use std::time::Duration;

use serde::{Serialize, de::DeserializeOwned};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions};
use tokio::time::sleep;

use crate::protocol::{AppToPlayer, IpcEnvelope, PlayerToApp};

/// 单帧最大允许 4MB，防止异常长度前缀造成 OOM
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// 构造标准 Beaver Named Pipe 路径
pub fn pipe_name_for_session(session_id: &str) -> String {
    format!(r"\\.\pipe\beaver_ipc_{session_id}")
}

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON 序列化/反序列化错误: {0}")]
    Json(#[from] serde_json::Error),
    #[error("消息帧超过上限 ({0} bytes > {MAX_FRAME_BYTES} bytes)")]
    FrameTooLarge(usize),
    #[error("连接已正常关闭 (EOF)")]
    Disconnected,
    #[error("握手失败: {0}")]
    AuthFailed(String),
    #[error("连接管道超时: {0}")]
    ConnectTimeout(String),
}

#[derive(Debug)]
pub struct IpcReader<R, T> {
    reader: R,
    _marker: PhantomData<T>,
}

impl<R, T> IpcReader<R, T>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            _marker: PhantomData,
        }
    }

    pub async fn recv(&mut self) -> Result<IpcEnvelope<T>, IpcError> {
        let mut len_buf = [0u8; 4];
        match self.reader.read_exact(&mut len_buf).await {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Err(IpcError::Disconnected);
            }
            Err(e) if e.raw_os_error() == Some(109) => {
                // ERROR_BROKEN_PIPE
                return Err(IpcError::Disconnected);
            }
            Err(e) => return Err(IpcError::Io(e)),
        }

        let len = u32::from_le_bytes(len_buf) as usize;
        if len > MAX_FRAME_BYTES {
            return Err(IpcError::FrameTooLarge(len));
        }

        let mut payload = vec![0u8; len];
        match self.reader.read_exact(&mut payload).await {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Err(IpcError::Disconnected);
            }
            Err(e) if e.raw_os_error() == Some(109) => {
                return Err(IpcError::Disconnected);
            }
            Err(e) => return Err(IpcError::Io(e)),
        }

        let env = serde_json::from_slice::<IpcEnvelope<T>>(&payload)?;
        Ok(env)
    }
}

#[derive(Debug)]
pub struct IpcWriter<W, T> {
    writer: W,
    _marker: PhantomData<T>,
}

impl<W, T> IpcWriter<W, T>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    pub fn new(writer: W) -> Self {
        Self {
            writer,
            _marker: PhantomData,
        }
    }

    pub async fn send(&mut self, msg: &IpcEnvelope<T>) -> Result<(), IpcError> {
        let bytes = serde_json::to_vec(msg)?;
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(IpcError::FrameTooLarge(bytes.len()));
        }
        let len_bytes = (bytes.len() as u32).to_le_bytes();
        self.writer.write_all(&len_bytes).await?;
        self.writer.write_all(&bytes).await?;
        self.writer.flush().await?;
        Ok(())
    }
}

/// 主程序端 Named Pipe 服务端
pub struct IpcPipeServer {
    pipe_name: String,
    expected_token: String,
    server: NamedPipeServer,
}

impl IpcPipeServer {
    pub fn bind(pipe_name: impl Into<String>, expected_token: impl Into<String>) -> Result<Self, IpcError> {
        let pipe_name = pipe_name.into();
        let expected_token = expected_token.into();
        let server = ServerOptions::new()
            .first_pipe_instance(true)
            .in_buffer_size(64 * 1024)
            .out_buffer_size(64 * 1024)
            .create(&pipe_name)?;

        Ok(Self {
            pipe_name,
            expected_token,
            server,
        })
    }

    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    /// 等待播放器连接并完成 `auth_token` 握手校验，成功返回全双工读写半边
    pub async fn accept_and_handshake(
        self,
    ) -> Result<
        (
            IpcReader<ReadHalf<NamedPipeServer>, PlayerToApp>,
            IpcWriter<WriteHalf<NamedPipeServer>, AppToPlayer>,
            u32,
            u32,
        ),
        IpcError,
    > {
        self.server.connect().await?;
        let (read_half, write_half) = tokio::io::split(self.server);
        let mut reader = IpcReader::<_, PlayerToApp>::new(read_half);
        let mut writer = IpcWriter::<_, AppToPlayer>::new(write_half);

        let first = reader.recv().await?;
        match first.payload {
            PlayerToApp::Handshake {
                auth_token,
                pid,
                api_version,
            } => {
                if auth_token != self.expected_token {
                    return Err(IpcError::AuthFailed("auth_token 不匹配，已拒绝连接".into()));
                }
                writer
                    .send(&IpcEnvelope::notification(AppToPlayer::HandshakeAck {
                        server_version: beaver_core::IPC_API_VERSION,
                    }))
                    .await?;
                Ok((reader, writer, pid, api_version))
            }
            other => Err(IpcError::AuthFailed(format!(
                "首帧必须为 Handshake，实际收到: {other:?}"
            ))),
        }
    }
}

/// 播放器端 Named Pipe 客户端
pub struct IpcPipeClient;

impl IpcPipeClient {
    /// 连接主程序创建的命名管道并发送 Handshake（带重试，应对管道瞬时未就绪或繁忙）
    pub async fn connect_and_handshake(
        pipe_name: &str,
        auth_token: &str,
        timeout: Duration,
    ) -> Result<
        (
            IpcReader<ReadHalf<NamedPipeClient>, AppToPlayer>,
            IpcWriter<WriteHalf<NamedPipeClient>, PlayerToApp>,
        ),
        IpcError,
    > {
        let start = tokio::time::Instant::now();
        let client = loop {
            match ClientOptions::new().open(pipe_name) {
                Ok(c) => break c,
                Err(e) => {
                    // ERROR_PIPE_BUSY (231) / ERROR_FILE_NOT_FOUND (2)
                    let code = e.raw_os_error();
                    if (code == Some(2) || code == Some(231)) && start.elapsed() < timeout {
                        sleep(Duration::from_millis(40)).await;
                        continue;
                    }
                    if start.elapsed() >= timeout {
                        return Err(IpcError::ConnectTimeout(format!("{pipe_name}: {e}")));
                    }
                    return Err(IpcError::Io(e));
                }
            }
        };

        let (read_half, write_half) = tokio::io::split(client);
        let mut reader = IpcReader::<_, AppToPlayer>::new(read_half);
        let mut writer = IpcWriter::<_, PlayerToApp>::new(write_half);

        writer
            .send(&IpcEnvelope::notification(PlayerToApp::Handshake {
                auth_token: auth_token.to_string(),
                pid: std::process::id(),
                api_version: beaver_core::IPC_API_VERSION,
            }))
            .await?;

        let ack = reader.recv().await?;
        match ack.payload {
            AppToPlayer::HandshakeAck { .. } => Ok((reader, writer)),
            other => Err(IpcError::AuthFailed(format!(
                "期望 HandshakeAck，实际收到: {other:?}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::PlayerControlCommand;
    use beaver_core::{PlaySessionPayload, PlaybackStateSnapshot};
    use uuid::Uuid;

    #[tokio::test]
    async fn handshake_and_bidirectional_roundtrip() {
        let session = Uuid::new_v4().to_string();
        let pipe = pipe_name_for_session(&session);
        let token = "secret-token-123".to_string();

        let server = IpcPipeServer::bind(&pipe, &token).expect("bind server");
        let server_task = tokio::spawn(async move {
            let (mut s_rx, mut s_tx, pid, api_ver) =
                server.accept_and_handshake().await.expect("accept ok");
            assert_eq!(pid, std::process::id());
            assert_eq!(api_ver, beaver_core::IPC_API_VERSION);

            let load = PlaySessionPayload::new("M0 样片", "demo.mkv");
            s_tx.send(&IpcEnvelope::request(1, AppToPlayer::PlayLoad(load.clone())))
                .await
                .unwrap();

            let msg = s_rx.recv().await.unwrap();
            assert_eq!(msg.payload, PlayerToApp::Ready { mpv_version: 131072 });

            s_tx.send(&IpcEnvelope::notification(AppToPlayer::Control(
                PlayerControlCommand::SetSpeed(1.25),
            )))
            .await
            .unwrap();

            let tick = s_rx.recv().await.unwrap();
            assert!(matches!(tick.payload, PlayerToApp::ProgressTick(_)));
        });

        let (mut c_rx, mut c_tx) =
            IpcPipeClient::connect_and_handshake(&pipe, &token, Duration::from_secs(3))
                .await
                .expect("client connect");

        let play_msg = c_rx.recv().await.unwrap();
        assert!(matches!(play_msg.payload, AppToPlayer::PlayLoad(_)));

        c_tx.send(&IpcEnvelope::notification(PlayerToApp::Ready {
            mpv_version: 131072,
        }))
        .await
        .unwrap();

        let ctrl = c_rx.recv().await.unwrap();
        assert!(matches!(
            ctrl.payload,
            AppToPlayer::Control(PlayerControlCommand::SetSpeed(s)) if (s - 1.25).abs() < 1e-6
        ));

        c_tx.send(&IpcEnvelope::notification(PlayerToApp::ProgressTick(
            PlaybackStateSnapshot {
                position_sec: 12.5,
                fps: 120.0,
                ..Default::default()
            },
        )))
        .await
        .unwrap();

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn wrong_auth_token_is_rejected() {
        let session = Uuid::new_v4().to_string();
        let pipe = pipe_name_for_session(&session);
        let server = IpcPipeServer::bind(&pipe, "correct-token").expect("bind server");

        let server_task = tokio::spawn(async move { server.accept_and_handshake().await });

        let client_res =
            IpcPipeClient::connect_and_handshake(&pipe, "wrong-token", Duration::from_secs(3))
                .await;
        assert!(client_res.is_err(), "client should fail on bad token");

        let server_res = server_task.await.unwrap();
        assert!(
            matches!(server_res, Err(IpcError::AuthFailed(_))),
            "server should return AuthFailed, got: {server_res:?}"
        );
    }

    #[tokio::test]
    async fn client_drop_triggers_disconnected_eof() {
        let session = Uuid::new_v4().to_string();
        let pipe = pipe_name_for_session(&session);
        let token = "drop-test-token".to_string();
        let server = IpcPipeServer::bind(&pipe, &token).expect("bind server");

        let server_task = tokio::spawn(async move {
            let (mut s_rx, _s_tx, _, _) = server.accept_and_handshake().await.expect("accept ok");
            s_rx.recv().await
        });

        {
            let (_c_rx, _c_tx) =
                IpcPipeClient::connect_and_handshake(&pipe, &token, Duration::from_secs(3))
                    .await
                    .expect("client connect");
            // 立即 drop 模拟进程崩溃/强杀断连
        }

        let res = server_task.await.unwrap();
        assert!(
            matches!(res, Err(IpcError::Disconnected)),
            "expected Disconnected, got: {res:?}"
        );
    }
}
