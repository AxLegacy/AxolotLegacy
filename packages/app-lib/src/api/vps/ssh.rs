// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! Pure-Rust async SSH client, Host Key TOFU verification, single-TCP
//! multiplexing data, key generation/inspection, and native ssh-agent auth.

use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use dashmap::DashMap;
use russh::ChannelMsg;
use russh::client::{self, Handle as SshHandle};
use russh::keys::PublicKeyOrCertificate;
use russh::keys::agent::AgentIdentity;
use russh::keys::ssh_key::{self, HashAlg, LineEnding, PrivateKey};
use russh::keys::{PrivateKeyWithHashAlg, decode_secret_key};
use tokio::sync::{Mutex as AsyncMutex, Semaphore};
use zeroize::Zeroizing;

use crate::api::vps::secrets::{
    VpsSecretMaterial, get_draft_keypair, read_vps_secret, store_draft_keypair,
};
use crate::api::vps::shell::{build_deploy_pubkey_command, validate_host};
use crate::api::vps::types::{
    VpsAuthInput, VpsAuthKind, VpsConnectionState, VpsHostKeyProbeResult,
    VpsHostKeyStatus, VpsKeyInspection, VpsKeypairDraft, VpsNodeRecord,
};
use crate::state::store::{Handle, vps as store};
use crate::{ErrorKind, Result};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const AUTH_TOTAL_TIMEOUT: Duration = Duration::from_secs(20);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const KEEPALIVE_MAX: usize = 3;
/// Caps concurrent multiplexed SSH channels per node well below OpenSSH's
/// default `MaxSessions 10`.
const MAX_MULTIPLEXED_CHANNELS: usize = 6;
const MAX_EXEC_OUTPUT_BYTES: usize = 512 * 1024;
const MAX_PRIVATE_KEY_FILE_BYTES: u64 = 128 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct CommandOutput {
    pub exit_code: u32,
    pub stdout: String,
    pub stderr: String,
}

enum HostKeyVerifyMode {
    /// Probe-only mode: captures the remote host key and always aborts before auth.
    ProbeOnly(Arc<Mutex<Option<(String, String)>>>),
    /// Strict TOFU mode: verifies against `vps_host_keys` in SQLite.
    StrictTofu {
        data: Handle,
        host: String,
        port: u16,
        rejection: Arc<Mutex<Option<String>>>,
    },
}

struct VpsClientHandler {
    mode: HostKeyVerifyMode,
}

impl client::Handler for VpsClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        let public_key = server_public_key.public_key();
        let algo = public_key.algorithm().to_string();
        let fp = public_key.fingerprint(HashAlg::Sha256).to_string();

        match &self.mode {
            HostKeyVerifyMode::ProbeOnly(captured) => {
                if let Ok(mut slot) = captured.lock() {
                    *slot = Some((algo, fp));
                }
                // Abort immediately after capturing host key; no auth needed.
                Ok(false)
            }
            HostKeyVerifyMode::StrictTofu {
                data,
                host,
                port,
                rejection,
            } => {
                match store::get_trusted_host_key_for_probe(
                    data, host, *port, &algo,
                )
                .await
                {
                    Ok(Some((expected_algo, expected)))
                        if expected_algo == algo && expected == fp =>
                    {
                        let _ = store::touch_host_key_verified(
                            data, host, *port, &algo,
                        )
                        .await;
                        Ok(true)
                    }
                    Ok(Some((expected_algo, expected))) => {
                        tracing::warn!(
                            target: "theseus::vps::ssh",
                            port = *port,
                            algorithm = %algo,
                            expected_algorithm = %expected_algo,
                            "Blocked SSH connection due to Host Key fingerprint/algorithm mismatch"
                        );
                        if let Ok(mut slot) = rejection.lock() {
                            *slot = Some(format!(
                                "HOST_KEY_MISMATCH: Remote host key for {host}:{port} changed! Expected {expected_algo} {expected}, got {algo} {fp}. Connection blocked to prevent MITM attack."
                            ));
                        }
                        Ok(false)
                    }
                    Ok(None) => {
                        if let Ok(mut slot) = rejection.lock() {
                            *slot = Some(format!(
                                "HOST_KEY_UNTRUSTED: Host key for {host}:{port} ({algo} {fp}) has not been trusted yet."
                            ));
                        }
                        Ok(false)
                    }
                    Err(err) => {
                        if let Ok(mut slot) = rejection.lock() {
                            *slot = Some(format!(
                                "Failed to verify trusted host key: {err}"
                            ));
                        }
                        Ok(false)
                    }
                }
            }
        }
    }
}

/// Active multiplexed SSH session for one VPS node.
pub(crate) struct VpsSession {
    handle: SshHandle<VpsClientHandler>,
    channel_limiter: Arc<Semaphore>,
}

/// Live SFTP session bound to its multiplexed SSH channel semaphore permit (#18).
/// Holding this wrapper keeps the channel slot accounted for until dropped.
pub(crate) struct VpsSftpSession {
    session: russh_sftp::client::SftpSession,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl Deref for VpsSftpSession {
    type Target = russh_sftp::client::SftpSession;

    fn deref(&self) -> &Self::Target {
        &self.session
    }
}

impl DerefMut for VpsSftpSession {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.session
    }
}

async fn acquire_channel(
    limiter: &Arc<Semaphore>,
    wait: Duration,
) -> Result<tokio::sync::OwnedSemaphorePermit> {
    tokio::time::timeout(wait, limiter.clone().acquire_owned())
        .await
        .map_err(|_| {
            ErrorKind::OtherError(
                "Timed out waiting for an SSH channel".to_string(),
            )
            .as_error()
        })?
        .map_err(|_| {
            ErrorKind::OtherError("SSH channel semaphore closed".to_string())
                .as_error()
        })
}

#[cfg(test)]
#[tokio::test]
async fn channel_wait_is_bounded_and_recovers_after_release() {
    let limiter = Arc::new(Semaphore::new(1));
    let held = acquire_channel(&limiter, CONNECT_TIMEOUT).await.unwrap();
    assert!(
        acquire_channel(&limiter, Duration::from_millis(5))
            .await
            .is_err()
    );
    drop(held);
    assert!(acquire_channel(&limiter, CONNECT_TIMEOUT).await.is_ok());
}

impl VpsSession {
    /// Release the upload channel before waiting for the commit channel.
    pub(crate) async fn commit_upload(
        &self,
        sftp: VpsSftpSession,
        command: &str,
        timeout: Duration,
        tmp_path: &str,
    ) -> Result<CommandOutput> {
        drop(sftp);
        let result = self.exec_bounded(command, timeout).await;
        if !matches!(&result, Ok(out) if out.exit_code == 0)
            && let Ok(cleanup) = self.open_sftp().await
        {
            let _ = cleanup.remove_file(tmp_path).await;
        }
        result
    }

    pub(crate) async fn exec_bounded(
        &self,
        command: &str,
        timeout: Duration,
    ) -> Result<CommandOutput> {
        let _permit =
            acquire_channel(&self.channel_limiter, CONNECT_TIMEOUT).await?;

        let mut channel = tokio::time::timeout(
            CONNECT_TIMEOUT,
            self.handle.channel_open_session(),
        )
        .await
        .map_err(|_| {
            ErrorKind::OtherError("Timed out opening SSH channel".to_string())
                .as_error()
        })?
        .map_err(|e| {
            ErrorKind::OtherError(format!("Failed to open SSH channel: {e}"))
                .as_error()
        })?;

        tokio::time::timeout(CONNECT_TIMEOUT, channel.exec(true, command))
            .await
            .map_err(|_| {
                ErrorKind::OtherError(
                    "Timed out starting remote command".to_string(),
                )
                .as_error()
            })?
            .map_err(|e| {
                ErrorKind::OtherError(format!(
                    "Failed to execute remote command: {e}"
                ))
                .as_error()
            })?;

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut exit_code: Option<u32> = None;

        let read_loop = async {
            while let Some(msg) = channel.wait().await {
                match msg {
                    ChannelMsg::Data { data } => {
                        let remaining =
                            MAX_EXEC_OUTPUT_BYTES.saturating_sub(stdout.len());
                        if remaining > 0 {
                            let take = remaining.min(data.len());
                            stdout.extend_from_slice(&data[..take]);
                        }
                    }
                    ChannelMsg::ExtendedData { data, ext } if ext == 1 => {
                        let remaining =
                            MAX_EXEC_OUTPUT_BYTES.saturating_sub(stderr.len());
                        if remaining > 0 {
                            let take = remaining.min(data.len());
                            stderr.extend_from_slice(&data[..take]);
                        }
                    }
                    ChannelMsg::ExitStatus { exit_status } => {
                        exit_code = Some(exit_status);
                    }
                    ChannelMsg::ExitSignal { .. } => {
                        if exit_code.is_none() {
                            exit_code = Some(1);
                        }
                    }
                    ChannelMsg::Failure => {
                        if exit_code.is_none() {
                            exit_code = Some(1);
                        }
                        break;
                    }
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
        };

        tokio::time::timeout(timeout, read_loop)
            .await
            .map_err(|_| {
                ErrorKind::OtherError(
                    "Timed out waiting for remote command output".to_string(),
                )
                .as_error()
            })?;

        Ok(CommandOutput {
            exit_code: exit_code.unwrap_or(1),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }

    /// Executes a remote command, feeds `stdin_bytes` over the SSH channel's
    /// stdin stream followed by EOF, and collects bounded stdout/stderr/exit code.
    /// Used to transmit sensitive payloads (e.g. `chpasswd`) without exposing
    /// them in remote shell command lines or Linux audit logs.
    pub(crate) async fn exec_with_stdin(
        &self,
        command: &str,
        stdin_bytes: &[u8],
        timeout: Duration,
    ) -> Result<CommandOutput> {
        let _permit =
            acquire_channel(&self.channel_limiter, CONNECT_TIMEOUT).await?;

        let mut channel = tokio::time::timeout(
            CONNECT_TIMEOUT,
            self.handle.channel_open_session(),
        )
        .await
        .map_err(|_| {
            ErrorKind::OtherError("Timed out opening SSH channel".to_string())
                .as_error()
        })?
        .map_err(|e| {
            ErrorKind::OtherError(format!("Failed to open SSH channel: {e}"))
                .as_error()
        })?;

        tokio::time::timeout(CONNECT_TIMEOUT, channel.exec(true, command))
            .await
            .map_err(|_| {
                ErrorKind::OtherError(
                    "Timed out starting remote command".to_string(),
                )
                .as_error()
            })?
            .map_err(|e| {
                ErrorKind::OtherError(format!(
                    "Failed to execute remote command: {e}"
                ))
                .as_error()
            })?;

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut exit_code: Option<u32> = None;

        let io_loop = async {
            if !stdin_bytes.is_empty() {
                channel.data(stdin_bytes).await.map_err(|e| {
                    ErrorKind::OtherError(format!(
                        "Failed to write stdin to remote command: {e}"
                    ))
                    .as_error()
                })?;
            }
            channel.eof().await.map_err(|e| {
                ErrorKind::OtherError(format!(
                    "Failed to send stdin EOF to remote command: {e}"
                ))
                .as_error()
            })?;

            while let Some(msg) = channel.wait().await {
                match msg {
                    ChannelMsg::Data { data } => {
                        let remaining =
                            MAX_EXEC_OUTPUT_BYTES.saturating_sub(stdout.len());
                        if remaining > 0 {
                            let take = remaining.min(data.len());
                            stdout.extend_from_slice(&data[..take]);
                        }
                    }
                    ChannelMsg::ExtendedData { data, ext } if ext == 1 => {
                        let remaining =
                            MAX_EXEC_OUTPUT_BYTES.saturating_sub(stderr.len());
                        if remaining > 0 {
                            let take = remaining.min(data.len());
                            stderr.extend_from_slice(&data[..take]);
                        }
                    }
                    ChannelMsg::ExitStatus { exit_status } => {
                        exit_code = Some(exit_status);
                    }
                    ChannelMsg::ExitSignal { .. } | ChannelMsg::Failure => {
                        if exit_code.is_none() {
                            exit_code = Some(1);
                        }
                        break;
                    }
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }

            Result::Ok(())
        };

        tokio::time::timeout(timeout, io_loop).await.map_err(|_| {
            ErrorKind::OtherError(
                "Timed out waiting for remote command output".to_string(),
            )
            .as_error()
        })??;

        Ok(CommandOutput {
            exit_code: exit_code.unwrap_or(1),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }

    /// Executes a remote command and invokes `on_line` for every complete stdout
    /// line as it arrives (used for real-time download progress reporting).
    pub(crate) async fn exec_streaming<F, Fut, Cancel>(
        &self,
        command: &str,
        timeout: Duration,
        mut on_line: F,
        cancelled: Cancel,
    ) -> Result<CommandOutput>
    where
        F: FnMut(String) -> Fut + Send,
        Fut: Future<Output = ()> + Send,
        Cancel: Future<Output = ()> + Send,
    {
        tokio::pin!(cancelled);
        let open = async {
            let permit =
                acquire_channel(&self.channel_limiter, CONNECT_TIMEOUT).await?;

            let channel = tokio::time::timeout(
                CONNECT_TIMEOUT,
                self.handle.channel_open_session(),
            )
            .await
            .map_err(|_| {
                ErrorKind::OtherError(
                    "Timed out opening SSH channel".to_string(),
                )
                .as_error()
            })?
            .map_err(|e| {
                ErrorKind::OtherError(format!(
                    "Failed to open SSH channel: {e}"
                ))
                .as_error()
            })?;

            tokio::time::timeout(CONNECT_TIMEOUT, channel.exec(true, command))
                .await
                .map_err(|_| {
                    ErrorKind::OtherError(
                        "Timed out starting remote command".to_string(),
                    )
                    .as_error()
                })?
                .map_err(|e| {
                    ErrorKind::OtherError(format!(
                        "Failed to execute remote command: {e}"
                    ))
                    .as_error()
                })?;

            Ok::<_, crate::Error>((permit, channel))
        };
        let (_permit, mut channel) = tokio::select! {
            channel = open => channel?,
            () = &mut cancelled => return Ok(CommandOutput {
                exit_code: 1, stdout: String::new(), stderr: String::new(),
            }),
        };
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        const MAX_STREAM_LINE_BYTES: usize = 64 * 1024;
        let mut line_buf = Vec::new();
        let mut line_truncated = false;
        let mut exit_code: Option<u32> = None;

        let read_loop = async {
            while let Some(msg) = channel.wait().await {
                match msg {
                    ChannelMsg::Data { data } => {
                        let remaining =
                            MAX_EXEC_OUTPUT_BYTES.saturating_sub(stdout.len());
                        if remaining > 0 {
                            let take = remaining.min(data.len());
                            stdout.extend_from_slice(&data[..take]);
                        }
                        for fragment in
                            data.split_inclusive(|&byte| byte == b'\n')
                        {
                            let (line, complete) =
                                match fragment.strip_suffix(b"\n") {
                                    Some(line) => (line, true),
                                    None => (fragment, false),
                                };
                            let take = line.len().min(
                                MAX_STREAM_LINE_BYTES
                                    .saturating_sub(line_buf.len()),
                            );
                            line_buf.extend_from_slice(&line[..take]);
                            line_truncated |= take < line.len();
                            if complete {
                                let mut text =
                                    String::from_utf8_lossy(&line_buf)
                                        .trim_end_matches('\r')
                                        .to_string();
                                if line_truncated {
                                    text.push_str(" [log line truncated]");
                                }
                                on_line(text).await;
                                line_buf.clear();
                                line_truncated = false;
                            }
                        }
                    }
                    ChannelMsg::ExtendedData { data, ext } if ext == 1 => {
                        let remaining =
                            MAX_EXEC_OUTPUT_BYTES.saturating_sub(stderr.len());
                        if remaining > 0 {
                            let take = remaining.min(data.len());
                            stderr.extend_from_slice(&data[..take]);
                        }
                    }
                    ChannelMsg::ExitStatus { exit_status } => {
                        exit_code = Some(exit_status);
                    }
                    ChannelMsg::ExitSignal { .. } => {
                        if exit_code.is_none() {
                            exit_code = Some(1);
                        }
                    }
                    ChannelMsg::Failure => {
                        if exit_code.is_none() {
                            exit_code = Some(1);
                        }
                        break;
                    }
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            if !line_buf.is_empty() {
                let mut text = String::from_utf8_lossy(&line_buf).into_owned();
                if line_truncated {
                    text.push_str(" [log line truncated]");
                }
                on_line(text).await;
            }
        };

        let output = tokio::select! {
            result = tokio::time::timeout(timeout, read_loop) => result.map_err(|_| {
                ErrorKind::OtherError("Timed out waiting for remote command output".to_string()).as_error()
            }),
            () = &mut cancelled => Ok(()),
        };
        let _ = tokio::time::timeout(CONNECT_TIMEOUT, channel.close()).await;
        output?;

        Ok(CommandOutput {
            exit_code: exit_code.unwrap_or(1),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }

    pub(crate) async fn open_sftp(&self) -> Result<VpsSftpSession> {
        let permit =
            acquire_channel(&self.channel_limiter, CONNECT_TIMEOUT).await?;

        let channel = tokio::time::timeout(
            CONNECT_TIMEOUT,
            self.handle.channel_open_session(),
        )
        .await
        .map_err(|_| {
            ErrorKind::OtherError("Timed out opening SFTP channel".to_string())
                .as_error()
        })?
        .map_err(|e| {
            ErrorKind::OtherError(format!("Failed to open SFTP channel: {e}"))
                .as_error()
        })?;

        tokio::time::timeout(
            CONNECT_TIMEOUT,
            channel.request_subsystem(true, "sftp"),
        )
        .await
        .map_err(|_| {
            ErrorKind::OtherError(
                "Timed out starting remote SFTP subsystem".to_string(),
            )
            .as_error()
        })?
        .map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed to start remote SFTP subsystem: {e}"
            ))
            .as_error()
        })?;

        let session = tokio::time::timeout(
            CONNECT_TIMEOUT,
            russh_sftp::client::SftpSession::new(channel.into_stream()),
        )
        .await
        .map_err(|_| {
            ErrorKind::OtherError(
                "Timed out initializing SFTP session".to_string(),
            )
            .as_error()
        })?
        .map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed to initialize SFTP session: {e}"
            ))
            .as_error()
        })?;

        Ok(VpsSftpSession {
            session,
            _permit: permit,
        })
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    pub(crate) async fn disconnect(&self) {
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            self.handle
                .disconnect(russh::Disconnect::ByApplication, "", "en"),
        )
        .await;
    }
}

struct NodePoolEntry {
    session: AsyncMutex<Option<Arc<VpsSession>>>,
    state: Mutex<VpsConnectionState>,
}

static CONNECTION_POOL: LazyLock<DashMap<String, Arc<NodePoolEntry>>> =
    LazyLock::new(DashMap::new);

fn pool_entry(node_id: &str) -> Arc<NodePoolEntry> {
    CONNECTION_POOL
        .entry(node_id.to_string())
        .or_insert_with(|| {
            Arc::new(NodePoolEntry {
                session: AsyncMutex::new(None),
                state: Mutex::new(VpsConnectionState::Disconnected),
            })
        })
        .clone()
}

pub(crate) fn get_connection_state(node_id: &str) -> VpsConnectionState {
    let Some(entry) =
        CONNECTION_POOL.get(node_id).map(|entry| Arc::clone(&entry))
    else {
        return VpsConnectionState::Disconnected;
    };
    // Check the transport without blocking on an in-progress connection.
    if let Ok(mut session) = entry.session.try_lock()
        && session.as_ref().is_none_or(|s| s.is_closed())
    {
        *session = None;
        set_connection_state(&entry, VpsConnectionState::Disconnected);
        return VpsConnectionState::Disconnected;
    }
    let state = entry
        .state
        .lock()
        .map(|s| *s)
        .unwrap_or(VpsConnectionState::Disconnected);
    state
}

fn set_connection_state(entry: &NodePoolEntry, state: VpsConnectionState) {
    if let Ok(mut guard) = entry.state.lock() {
        *guard = state;
    }
}

#[cfg(test)]
#[tokio::test]
async fn stale_connected_state_is_cleared_without_interrupting_connection() {
    let id = uuid::Uuid::new_v4().to_string();
    let entry = pool_entry(&id);
    let guard = entry.session.lock().await;
    set_connection_state(&entry, VpsConnectionState::Connecting);
    assert_eq!(get_connection_state(&id), VpsConnectionState::Connecting);
    set_connection_state(&entry, VpsConnectionState::Connected);
    drop(guard);
    assert_eq!(get_connection_state(&id), VpsConnectionState::Disconnected);
    CONNECTION_POOL.remove(&id);
}

/// Disconnects and removes any active multiplexed session for `node_id`.
pub(crate) async fn disconnect_node(node_id: &str) {
    if let Some(entry) = CONNECTION_POOL.get(node_id).map(|e| e.clone()) {
        let mut guard = entry.session.lock().await;
        set_connection_state(&entry, VpsConnectionState::Disconnected);
        if let Some(session) = guard.take() {
            session.disconnect().await;
        }
    }
}

/// Disconnects any active session for `node_id` and removes its pool entry
/// (used when permanently deleting a VPS node).
pub(crate) async fn purge_node_session(node_id: &str) {
    if let Some((_, entry)) = CONNECTION_POOL.remove(node_id) {
        let mut guard = entry.session.lock().await;
        set_connection_state(&entry, VpsConnectionState::Disconnected);
        if let Some(session) = guard.take() {
            session.disconnect().await;
        }
    }
}

struct ConnectingResetGuard<'a> {
    entry: &'a NodePoolEntry,
    armed: bool,
}

impl Drop for ConnectingResetGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            set_connection_state(self.entry, VpsConnectionState::Disconnected);
        }
    }
}

/// Returns an existing multiplexed SSH session for `node`, or establishes one
/// with single-flight locking and strict TOFU verification.
pub(crate) async fn get_or_connect_session(
    data: &Handle,
    node: &VpsNodeRecord,
) -> Result<Arc<VpsSession>> {
    let entry = pool_entry(&node.id);
    let mut guard = entry.session.lock().await;

    if let Some(existing) = guard.as_ref()
        && !existing.is_closed()
    {
        return Ok(existing.clone());
    }
    *guard = None;
    set_connection_state(&entry, VpsConnectionState::Disconnected);

    // Load credentials BEFORE transitioning to Connecting so keyring failures
    // never strand the node in Connecting state (#07).
    let secret = match node.auth_kind {
        VpsAuthKind::SshAgent => None,
        _ => {
            let cred_ref = node.credential_ref.as_deref().ok_or_else(|| {
                ErrorKind::InputError(
                    "Node is missing OS keyring credential reference"
                        .to_string(),
                )
                .as_error()
            })?;
            let loaded = read_vps_secret(cred_ref)?.ok_or_else(|| {
                ErrorKind::InputError(
                    "Stored SSH credential not found in system keyring"
                        .to_string(),
                )
                .as_error()
            })?;
            Some(loaded)
        }
    };

    set_connection_state(&entry, VpsConnectionState::Connecting);
    // RAII guard ensures state resets to Disconnected even if the future is
    // cancelled/dropped mid-connect or during auth timeout (#07, #19).
    let mut reset_guard = ConnectingResetGuard {
        entry: &entry,
        armed: true,
    };

    match connect_with_secret(
        data,
        &node.host,
        node.port,
        &node.username,
        node.auth_kind,
        secret.as_ref(),
    )
    .await
    {
        Ok(session) => {
            let arc = Arc::new(session);
            *guard = Some(arc.clone());
            reset_guard.armed = false;
            set_connection_state(&entry, VpsConnectionState::Connected);
            tracing::info!(
                target: "theseus::vps::ssh",
                node_id = %node.id,
                port = node.port,
                auth_kind = node.auth_kind.as_str(),
                "Established multiplexed SSH session"
            );
            Ok(arc)
        }
        Err(err) => {
            *guard = None;
            drop(reset_guard);
            tracing::warn!(
                target: "theseus::vps::ssh",
                node_id = %node.id,
                port = node.port,
                auth_kind = node.auth_kind.as_str(),
                error = %err,
                "Failed to establish multiplexed SSH session"
            );
            Err(err)
        }
    }
}

/// Establishes an ephemeral, non-pooled SSH session (used for node test-before-save
/// and temporary Root demotion). Caller MUST disconnect when done.
pub(crate) async fn connect_ephemeral(
    data: &Handle,
    host: &str,
    port: u16,
    username: &str,
    auth_kind: VpsAuthKind,
    secret: Option<&VpsSecretMaterial>,
) -> Result<VpsSession> {
    connect_with_secret(data, host, port, username, auth_kind, secret).await
}

/// Probes the remote server's SSH Host Key without authenticating and compares
/// it against the local TOFU database.
pub(crate) async fn probe_host_key(
    data: &Handle,
    host: &str,
    port: u16,
) -> Result<VpsHostKeyProbeResult> {
    let host = validate_host(host)?;
    let captured = Arc::new(Mutex::new(None::<(String, String)>));
    let handler = VpsClientHandler {
        mode: HostKeyVerifyMode::ProbeOnly(captured.clone()),
    };

    let config = Arc::new(client::Config {
        inactivity_timeout: Some(CONNECT_TIMEOUT),
        ..Default::default()
    });

    // Connection intentionally returns Err(UnknownKey) after check_server_key returns Ok(false).
    let connect_res = tokio::time::timeout(
        CONNECT_TIMEOUT,
        client::connect(config, (host.as_str(), port), handler),
    )
    .await
    .map_err(|_| {
        ErrorKind::OtherError(format!("Timed out connecting to {host}:{port}"))
            .as_error()
    })?;

    let captured_key = captured.lock().ok().and_then(|g| g.clone());
    let Some((key_algorithm, fingerprint_sha256)) = captured_key else {
        let detail = match connect_res {
            Err(e) => e.to_string(),
            Ok(_) => "Server closed handshake without presenting a host key"
                .to_string(),
        };
        return Err(ErrorKind::OtherError(format!(
            "Failed to probe SSH host key for {host}:{port}: {detail}"
        ))
        .as_error());
    };

    let expected = store::get_trusted_host_key_for_probe(
        data,
        &host,
        port,
        &key_algorithm,
    )
    .await?;
    let (status, expected_fingerprint_sha256) = match expected {
        Some((previous_algorithm, previous_fingerprint))
            if previous_algorithm == key_algorithm
                && previous_fingerprint == fingerprint_sha256 =>
        {
            (VpsHostKeyStatus::Trusted, Some(previous_fingerprint))
        }
        Some((_, previous_fingerprint)) => {
            (VpsHostKeyStatus::Mismatch, Some(previous_fingerprint))
        }
        None => (VpsHostKeyStatus::NewHost, None),
    };

    Ok(VpsHostKeyProbeResult {
        host,
        port,
        key_algorithm,
        fingerprint_sha256,
        status,
        expected_fingerprint_sha256,
    })
}

/// Generates a cryptographically secure Ed25519 `PrivateKey` using `ring::rand::SystemRandom`.
pub(crate) fn generate_raw_ed25519_key() -> Result<PrivateKey> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut seed = Zeroizing::new([0_u8; 32]);
    SystemRandom::new().fill(&mut *seed).map_err(|_| {
        ErrorKind::OtherError(
            "Failed to obtain OS randomness for Ed25519 key generation"
                .to_string(),
        )
        .as_error()
    })?;
    let keypair = ssh_key::private::Ed25519Keypair::from_seed(&seed);
    Ok(PrivateKey::from(keypair))
}

/// Generates a local Ed25519 keypair, keeps the private key in backend-only
/// volatile memory, and returns the public key + one-line deploy command.
pub(crate) fn generate_ed25519_keypair() -> Result<VpsKeypairDraft> {
    let private_key = generate_raw_ed25519_key()?;

    let public_key_openssh =
        private_key.public_key().to_openssh().map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed to format OpenSSH public key: {e}"
            ))
            .as_error()
        })?;
    let fingerprint_sha256 = private_key
        .public_key()
        .fingerprint(HashAlg::Sha256)
        .to_string();
    let pem = Zeroizing::new(
        private_key
            .to_openssh(LineEnding::LF)
            .map_err(|e| {
                ErrorKind::OtherError(format!(
                    "Failed to serialize generated private key: {e}"
                ))
                .as_error()
            })?
            .to_string(),
    );

    let deploy_command = build_deploy_pubkey_command(&public_key_openssh)?;
    let draft_key_id = store_draft_keypair(pem, public_key_openssh.clone());

    Ok(VpsKeypairDraft {
        draft_key_id,
        public_key_openssh,
        fingerprint_sha256,
        deploy_command,
    })
}

/// Inspects an external private key file (`.pem`, OpenSSH, Ed25519, RSA)
/// without returning the private key material to the frontend.
pub(crate) async fn inspect_private_key_file(
    path: &str,
) -> Result<VpsKeyInspection> {
    let raw = read_private_key_file_bounded(path).await?;

    // Try parsing with ssh_key first to distinguish encrypted vs unencrypted keys.
    match PrivateKey::from_openssh(&*raw) {
        Ok(key) => {
            if key.is_encrypted() {
                return Ok(VpsKeyInspection {
                    key_algorithm: key.algorithm().to_string(),
                    encrypted: true,
                    public_key_openssh: key.public_key().to_openssh().ok(),
                    fingerprint_sha256: Some(
                        key.public_key()
                            .fingerprint(HashAlg::Sha256)
                            .to_string(),
                    ),
                });
            }
            return Ok(VpsKeyInspection {
                key_algorithm: key.algorithm().to_string(),
                encrypted: false,
                public_key_openssh: key.public_key().to_openssh().ok(),
                fingerprint_sha256: Some(
                    key.public_key().fingerprint(HashAlg::Sha256).to_string(),
                ),
            });
        }
        Err(_) => {}
    }

    // Fallback: legacy PEM (PKCS#1 / PKCS#8 / SEC1) via russh::keys::decode_secret_key.
    match decode_secret_key(&raw, None) {
        Ok(key) => Ok(VpsKeyInspection {
            key_algorithm: key.algorithm().to_string(),
            encrypted: false,
            public_key_openssh: key.public_key().to_openssh().ok(),
            fingerprint_sha256: Some(
                key.public_key().fingerprint(HashAlg::Sha256).to_string(),
            ),
        }),
        Err(err) => {
            let msg = err.to_string().to_ascii_lowercase();
            let looks_encrypted = raw.contains("ENCRYPTED")
                || msg.contains("encrypted")
                || msg.contains("password")
                || msg.contains("passphrase");
            if looks_encrypted {
                Ok(VpsKeyInspection {
                    key_algorithm: "encrypted-pem".to_string(),
                    encrypted: true,
                    public_key_openssh: None,
                    fingerprint_sha256: None,
                })
            } else {
                Err(ErrorKind::InputError(format!(
                    "Unsupported or invalid private key file: {err}"
                ))
                .as_error())
            }
        }
    }
}

/// Resolves an incoming `VpsAuthInput` into `(VpsAuthKind, Option<VpsSecretMaterial>, Option<public_key>, has_passphrase)`.
pub(crate) async fn materialize_auth_input(
    input: &VpsAuthInput,
) -> Result<(VpsAuthKind, Option<VpsSecretMaterial>, Option<String>, bool)> {
    match input {
        VpsAuthInput::Password { password } => {
            if password.is_empty() {
                return Err(ErrorKind::InputError(
                    "SSH password cannot be empty".to_string(),
                )
                .as_error());
            }
            Ok((
                VpsAuthKind::Password,
                Some(VpsSecretMaterial {
                    password: Some(Zeroizing::new(password.clone())),
                    private_key_pem: None,
                    passphrase: None,
                }),
                None,
                false,
            ))
        }
        VpsAuthInput::ImportedKey {
            private_key_path,
            passphrase,
        } => {
            let pem = read_private_key_file_bounded(private_key_path).await?;
            let pass_ref = passphrase.as_deref().filter(|p| !p.is_empty());
            let decoded = decode_secret_key(&pem, pass_ref).map_err(|e| {
                ErrorKind::InputError(format!(
                    "Failed to decrypt or parse private key (check passphrase): {e}"
                ))
                .as_error()
            })?;
            let pubkey = decoded.public_key().to_openssh().ok();
            let has_pass = pass_ref.is_some();
            Ok((
                VpsAuthKind::ImportedKey,
                Some(VpsSecretMaterial {
                    password: None,
                    private_key_pem: Some(pem),
                    passphrase: pass_ref.map(|p| Zeroizing::new(p.to_string())),
                }),
                pubkey,
                has_pass,
            ))
        }
        VpsAuthInput::GeneratedKey { draft_key_id } => {
            let (pem, pubkey) = get_draft_keypair(draft_key_id)?;
            Ok((
                VpsAuthKind::GeneratedKey,
                Some(VpsSecretMaterial {
                    password: None,
                    private_key_pem: Some(pem),
                    passphrase: None,
                }),
                Some(pubkey),
                false,
            ))
        }
        VpsAuthInput::SshAgent => {
            Ok((VpsAuthKind::SshAgent, None, None, false))
        }
    }
}

async fn read_private_key_file_bounded(
    path: &str,
) -> Result<Zeroizing<String>> {
    let key_path = Path::new(path);
    let meta = tokio::fs::metadata(key_path).await.map_err(|e| {
        ErrorKind::InputError(format!("Cannot access private key file: {e}"))
            .as_error()
    })?;
    if !meta.is_file() {
        return Err(ErrorKind::InputError(
            "Selected private key path is not a regular file".to_string(),
        )
        .as_error());
    }
    if meta.len() > MAX_PRIVATE_KEY_FILE_BYTES {
        return Err(ErrorKind::InputError(
            "Private key file is unexpectedly large (>128 KiB)".to_string(),
        )
        .as_error());
    }
    let content = tokio::fs::read_to_string(key_path).await.map_err(|e| {
        ErrorKind::InputError(format!("Failed to read private key file: {e}"))
            .as_error()
    })?;
    Ok(Zeroizing::new(content))
}

async fn connect_with_secret(
    data: &Handle,
    host: &str,
    port: u16,
    username: &str,
    auth_kind: VpsAuthKind,
    secret: Option<&VpsSecretMaterial>,
) -> Result<VpsSession> {
    let rejection = Arc::new(Mutex::new(None::<String>));
    let handler = VpsClientHandler {
        mode: HostKeyVerifyMode::StrictTofu {
            data: data.clone(),
            host: host.to_string(),
            port,
            rejection: rejection.clone(),
        },
    };

    let config = Arc::new(client::Config {
        inactivity_timeout: Some(Duration::from_secs(60)),
        keepalive_interval: Some(KEEPALIVE_INTERVAL),
        keepalive_max: KEEPALIVE_MAX,
        ..Default::default()
    });

    let mut handle = tokio::time::timeout(
        CONNECT_TIMEOUT,
        client::connect(config, (host, port), handler),
    )
    .await
    .map_err(|_| {
        ErrorKind::OtherError(format!("Timed out connecting to {host}:{port}"))
            .as_error()
    })?
    .map_err(|e| {
        if let Ok(Some(reason)) = rejection.lock().map(|g| g.clone()) {
            return ErrorKind::OtherError(reason).as_error();
        }
        ErrorKind::OtherError(format!("SSH connection failed: {e}")).as_error()
    })?;

    let auth_res = tokio::time::timeout(
        AUTH_TOTAL_TIMEOUT,
        authenticate_handle(&mut handle, username, auth_kind, secret),
    )
    .await;
    match auth_res {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                handle.disconnect(russh::Disconnect::ByApplication, "", "en"),
            )
            .await;
            return Err(err);
        }
        Err(_) => {
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                handle.disconnect(russh::Disconnect::ByApplication, "", "en"),
            )
            .await;
            return Err(ErrorKind::OtherError(format!(
                "Timed out authenticating to {host}:{port} (check SSH credentials or local ssh-agent)"
            ))
            .as_error());
        }
    }

    Ok(VpsSession {
        handle,
        channel_limiter: Arc::new(Semaphore::new(MAX_MULTIPLEXED_CHANNELS)),
    })
}

async fn authenticate_handle(
    handle: &mut SshHandle<VpsClientHandler>,
    username: &str,
    auth_kind: VpsAuthKind,
    secret: Option<&VpsSecretMaterial>,
) -> Result<()> {
    match auth_kind {
        VpsAuthKind::Password => {
            let password = secret
                .and_then(|s| s.password.as_deref())
                .ok_or_else(|| {
                    ErrorKind::InputError("Missing SSH password".to_string())
                        .as_error()
                })?;
            let res = handle
                .authenticate_password(username, password.as_str())
                .await
                .map_err(|e| {
                    ErrorKind::OtherError(format!(
                        "SSH password authentication error: {e}"
                    ))
                    .as_error()
                })?;
            if !res.success() {
                return Err(ErrorKind::InputError(
                    "SSH password authentication rejected by server"
                        .to_string(),
                )
                .as_error());
            }
        }
        VpsAuthKind::ImportedKey | VpsAuthKind::GeneratedKey => {
            let pem = secret
                .and_then(|s| s.private_key_pem.as_deref())
                .ok_or_else(|| {
                    ErrorKind::InputError("Missing SSH private key".to_string())
                        .as_error()
                })?;
            let passphrase = secret
                .and_then(|s| s.passphrase.as_deref())
                .map(|s| s.as_str());
            let key = decode_secret_key(pem, passphrase).map_err(|e| {
                ErrorKind::InputError(format!(
                    "Failed to decode private key: {e}"
                ))
                .as_error()
            })?;

            // Negotiate rsa-sha2-512 / rsa-sha2-256 automatically for RSA keys.
            let rsa_hash =
                if matches!(key.algorithm(), ssh_key::Algorithm::Rsa { .. }) {
                    handle
                        .best_supported_rsa_hash()
                        .await
                        .ok()
                        .flatten()
                        .flatten()
                        .or(Some(HashAlg::Sha512))
                } else {
                    None
                };

            let key_with_alg =
                PrivateKeyWithHashAlg::new(Arc::new(key), rsa_hash);
            let res = handle
                .authenticate_publickey(username, key_with_alg)
                .await
                .map_err(|e| {
                    ErrorKind::OtherError(format!(
                        "SSH public key authentication error: {e}"
                    ))
                    .as_error()
                })?;
            if !res.success() {
                return Err(ErrorKind::InputError(
                    "SSH public key authentication rejected by server"
                        .to_string(),
                )
                .as_error());
            }
        }
        VpsAuthKind::SshAgent => {
            authenticate_via_ssh_agent(handle, username).await?;
        }
    }

    Ok(())
}

#[cfg(unix)]
async fn authenticate_via_ssh_agent(
    handle: &mut SshHandle<VpsClientHandler>,
    username: &str,
) -> Result<()> {
    let mut agent = russh::keys::agent::client::AgentClient::connect_env()
        .await
        .map_err(|e| {
            ErrorKind::InputError(format!(
                "Cannot connect to local ssh-agent (is SSH_AUTH_SOCK running?): {e}"
            ))
            .as_error()
        })?;
    authenticate_with_agent_client(handle, username, &mut agent).await
}

#[cfg(windows)]
async fn authenticate_via_ssh_agent(
    handle: &mut SshHandle<VpsClientHandler>,
    username: &str,
) -> Result<()> {
    let mut agent = russh::keys::agent::client::AgentClient::connect_named_pipe(
        r"\\.\pipe\openssh-ssh-agent",
    )
    .await
    .map_err(|e| {
        ErrorKind::InputError(format!(
            "Cannot connect to Windows OpenSSH Authentication Agent (openssh-ssh-agent): {e}"
        ))
        .as_error()
    })?;
    authenticate_with_agent_client(handle, username, &mut agent).await
}

async fn authenticate_with_agent_client<S>(
    handle: &mut SshHandle<VpsClientHandler>,
    username: &str,
    agent: &mut russh::keys::agent::client::AgentClient<S>,
) -> Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let identities = agent.request_identities().await.map_err(|e| {
        ErrorKind::OtherError(format!(
            "Failed to list identities from ssh-agent: {e}"
        ))
        .as_error()
    })?;
    if identities.is_empty() {
        return Err(ErrorKind::InputError(
            "ssh-agent has no loaded keys (add a key with ssh-add)".to_string(),
        )
        .as_error());
    }

    let best_rsa = handle
        .best_supported_rsa_hash()
        .await
        .ok()
        .flatten()
        .flatten()
        .or(Some(HashAlg::Sha512));

    for identity in identities {
        let key = match identity {
            AgentIdentity::PublicKey { key, .. } => key,
            AgentIdentity::Certificate { .. } => continue,
        };
        let hash_alg = match key.algorithm() {
            ssh_key::Algorithm::Rsa { .. } => best_rsa,
            _ => None,
        };
        if let Ok(res) = handle
            .authenticate_publickey_with(username, key, hash_alg, agent)
            .await
            && res.success()
        {
            return Ok(());
        }
    }

    Err(ErrorKind::InputError(
        "None of the keys loaded in ssh-agent were accepted by the server"
            .to_string(),
    )
    .as_error())
}
