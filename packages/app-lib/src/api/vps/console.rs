// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! Remote VPS server console log reader, ANSI non-color control-sequence
//! sanitizer, `\r` carriage-return collapser, bounded byte-offset delta polling,
//! upward history pagination, unified single-handle live SFTP tail streaming,
//! FIFO command injection, and redacted export.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use regex::Regex;
use russh_sftp::protocol::FileType;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::api::vps::shell::{
    redact_sensitive_text, shell_quote, validate_instance_id,
};
use crate::api::vps::ssh::get_or_connect_session;
use crate::api::vps::types::{
    VpsConsoleChunk, VpsConsoleLogEvent, VpsInstance, VpsNodeRecord,
};
use crate::state::store::Handle;
use crate::{ErrorKind, Result};

const CONSOLE_CMD_TIMEOUT: Duration = Duration::from_secs(10);
const CONSOLE_STREAM_MAX_DURATION: Duration = Duration::from_secs(24 * 60 * 60);
const CONSOLE_FOLLOW_POLL_INTERVAL: Duration = Duration::from_millis(100);
const CONSOLE_ROTATION_CHECK_INTERVAL: Duration = Duration::from_secs(1);
const CONSOLE_MISSING_POLL_INTERVAL: Duration = Duration::from_millis(250);

static NEXT_CONSOLE_STREAM_ID: AtomicU64 = AtomicU64::new(1);

static ACTIVE_CONSOLE_STREAMS: LazyLock<Mutex<HashMap<String, ConsoleStream>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn emit_console_log(event: &VpsConsoleLogEvent) {
    #[cfg(feature = "tauri")]
    {
        use tauri::Emitter;
        if let Ok(state) = crate::EventState::get() {
            let _ = state.app.emit("vps:console_log", event);
        }
    }
    #[cfg(not(feature = "tauri"))]
    let _ = event;
}

/// Cap single delta read to 256 KiB so log bursts never stall the WebView.
const MAX_DELTA_READ_BYTES: u64 = 256 * 1024;
const MAX_INITIAL_TAIL_BYTES: u64 = 192 * 1024;
const MAX_EXPORT_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LINE_CHARS: usize = 16 * 1024;
const HISTORY_PAGE_READ_BYTES: u64 = 64 * 1024;

// Strips non-SGR CSI sequences (cursor moves, clear screen, etc.) while
// preserving SGR color sequences (`\x1b[...m`).
static RE_NON_COLOR_CSI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b\[[0-9;?]*[A-LN-Za-ln-z]").expect("valid csi regex")
});
// Strips OSC sequences (`\x1b]...(\x07|\x1b\\)`), e.g. terminal window title.
static RE_OSC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)").expect("valid osc regex")
});

#[derive(Debug, Clone, PartialEq, Eq)]
struct PositionedLine {
    text: String,
    byte_start: u64,
    byte_end: u64,
}

fn sanitize_single_segment(segment: &str) -> Option<String> {
    // Collapse carriage-return overwrites: keep last non-empty overwrite segment.
    let collapsed = if segment.contains('\r') {
        segment
            .split('\r')
            .rev()
            .find(|part| !part.is_empty())
            .unwrap_or("")
    } else {
        segment
    };
    let without_osc = RE_OSC.replace_all(collapsed, "");
    let without_ctrl = RE_NON_COLOR_CSI.replace_all(&without_osc, "");
    let cleaned: String = without_ctrl
        .chars()
        .filter(|&c| c == '\x1b' || c == '\t' || !c.is_control())
        .take(MAX_LINE_CHARS)
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Cleans non-color ANSI control sequences and collapses `\r` progress
/// overwrites while preserving ANSI SGR color codes (`\x1b[...m`).
pub(crate) fn sanitize_console_lines(raw: &str) -> Vec<String> {
    raw.split('\n')
        .filter_map(sanitize_single_segment)
        .collect()
}

/// Splits `buf` (whose byte 0 corresponds to `base_offset` in the remote file)
/// into sanitized lines paired with their exact `[byte_start, byte_end)` byte
/// range. When `skip_leading_partial` is true, drops the potentially partial
/// leading fragment up to the first `\n`. When `keep_trailing_partial` is true,
/// any trailing bytes not terminated by `\n` are returned separately instead of
/// being emitted prematurely.
fn extract_sanitized_lines_with_offsets(
    buf: &[u8],
    base_offset: u64,
    skip_leading_partial: bool,
    keep_trailing_partial: bool,
) -> (Vec<PositionedLine>, Vec<u8>, u64) {
    let mut cursor = 0usize;
    if skip_leading_partial {
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            cursor = pos + 1;
        } else {
            return (Vec::new(), Vec::new(), base_offset + buf.len() as u64);
        }
    }

    let mut lines = Vec::new();
    while cursor < buf.len() {
        let rel_nl = buf[cursor..].iter().position(|&b| b == b'\n');
        match rel_nl {
            Some(delta) => {
                let line_end = cursor + delta;
                let next_cursor = line_end + 1;
                let segment = String::from_utf8_lossy(&buf[cursor..line_end]);
                if let Some(text) = sanitize_single_segment(&segment) {
                    lines.push(PositionedLine {
                        text,
                        byte_start: base_offset + cursor as u64,
                        byte_end: base_offset + next_cursor as u64,
                    });
                }
                cursor = next_cursor;
            }
            None => {
                if keep_trailing_partial {
                    let partial = buf[cursor..].to_vec();
                    let partial_start = base_offset + cursor as u64;
                    return (lines, partial, partial_start);
                }
                let segment = String::from_utf8_lossy(&buf[cursor..]);
                if let Some(text) = sanitize_single_segment(&segment) {
                    lines.push(PositionedLine {
                        text,
                        byte_start: base_offset + cursor as u64,
                        byte_end: base_offset + buf.len() as u64,
                    });
                }
                cursor = buf.len();
            }
        }
    }

    (lines, Vec::new(), base_offset + buf.len() as u64)
}

fn cap_lines_keeping_tail(
    mut entries: Vec<PositionedLine>,
    max_lines: usize,
    fallback_start: u64,
) -> (Vec<PositionedLine>, u64) {
    if entries.len() > max_lines {
        entries.drain(..entries.len() - max_lines);
    }
    let start_offset = entries
        .first()
        .map(|entry| entry.byte_start)
        .unwrap_or(fallback_start);
    (entries, start_offset)
}

async fn read_tail_from_open_file(
    file: &mut russh_sftp::client::fs::File,
    max_lines: usize,
    keep_trailing_partial: bool,
) -> Result<(Vec<PositionedLine>, u64, u64, Vec<u8>, u64)> {
    let meta = file
        .metadata()
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    let file_len = meta.size.unwrap_or(0);
    if file_len == 0 {
        file.seek(std::io::SeekFrom::Start(0))
            .await
            .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
        return Ok((Vec::new(), 0, 0, Vec::new(), 0));
    }

    let read_start = file_len.saturating_sub(MAX_INITIAL_TAIL_BYTES);
    file.seek(std::io::SeekFrom::Start(read_start))
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;

    let to_read = (file_len - read_start) as usize;
    let mut buf = vec![0_u8; to_read];
    let n = read_exact_or_eof(file, &mut buf).await?;
    buf.truncate(n);

    let end_offset = read_start + n as u64;
    let (entries, partial, partial_start) =
        extract_sanitized_lines_with_offsets(
            &buf,
            read_start,
            read_start > 0,
            keep_trailing_partial,
        );
    let fallback_start = if partial.is_empty() {
        end_offset
    } else {
        partial_start
    };
    let (entries, start_offset) =
        cap_lines_keeping_tail(entries, max_lines, fallback_start);
    Ok((entries, start_offset, end_offset, partial, partial_start))
}

async fn open_regular_non_symlink(
    sftp: &russh_sftp::client::SftpSession,
    path: &str,
) -> Result<russh_sftp::client::fs::File> {
    let meta = sftp.symlink_metadata(path).await.map_err(|e| {
        ErrorKind::OtherError(format!("Failed inspecting console log: {e}"))
            .as_error()
    })?;
    if meta.is_symlink()
        || meta.file_type() == FileType::Symlink
        || !(meta.is_regular() || meta.file_type() == FileType::File)
    {
        return Err(ErrorKind::InputError(
            "Refusing to read symlinked or non-regular console log".to_string(),
        )
        .as_error());
    }
    sftp.open(path)
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())
}

async fn open_console_log_with_fallback(
    sftp: &russh_sftp::client::SftpSession,
    work_dir: &str,
) -> Result<(russh_sftp::client::fs::File, String)> {
    let registered = work_dir.trim_end_matches('/');
    if registered.is_empty() || !registered.starts_with('/') {
        return Err(ErrorKind::InputError(
            "Invalid remote instance work directory".to_string(),
        )
        .as_error());
    }
    let dir_meta = sftp.symlink_metadata(registered).await.map_err(|e| {
        ErrorKind::OtherError(format!(
            "Failed inspecting instance directory: {e}"
        ))
        .as_error()
    })?;
    if dir_meta.is_symlink()
        || dir_meta.file_type() == FileType::Symlink
        || !dir_meta.is_dir()
    {
        return Err(ErrorKind::InputError(
            "Refusing to read logs from symlinked or invalid instance directory"
                .to_string(),
        )
        .as_error());
    }
    let canonical = sftp
        .canonicalize(registered)
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    if canonical.trim_end_matches('/') != registered {
        return Err(ErrorKind::InputError(
            "Instance directory canonical path changed; refusing log read"
                .to_string(),
        )
        .as_error());
    }

    let primary = format!("{registered}/console.log");
    match open_regular_non_symlink(sftp, &primary).await {
        Ok(file) => Ok((file, primary)),
        Err(primary_err) => {
            let logs_dir = format!("{registered}/logs");
            let logs_ok =
                sftp.symlink_metadata(&logs_dir).await.is_ok_and(|m| {
                    !m.is_symlink()
                        && m.file_type() != FileType::Symlink
                        && m.is_dir()
                });
            if !logs_ok {
                return Err(primary_err);
            }
            let fallback = format!("{logs_dir}/latest.log");
            match open_regular_non_symlink(sftp, &fallback).await {
                Ok(file) => Ok((file, fallback)),
                Err(_) => Err(primary_err),
            }
        }
    }
}

/// Reads the initial tail of `console.log` (falling back to `logs/latest.log`
/// for imported external instances) up to `tail_lines` / 192 KiB.
pub(crate) async fn read_console_tail(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    tail_lines: usize,
) -> Result<VpsConsoleChunk> {
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;

    let Ok((mut file, _)) =
        open_console_log_with_fallback(&sftp, &instance.work_dir).await
    else {
        return Ok(VpsConsoleChunk {
            lines: Vec::new(),
            start_offset: 0,
            end_offset: 0,
            has_more_history: false,
            reset: true,
        });
    };

    let max_lines = tail_lines.clamp(50, 2000);
    let (entries, start_offset, end_offset, _, _) =
        read_tail_from_open_file(&mut file, max_lines, false).await?;

    Ok(VpsConsoleChunk {
        lines: entries.into_iter().map(|e| e.text).collect(),
        start_offset,
        end_offset,
        has_more_history: start_offset > 0,
        reset: true,
    })
}

/// Polls only newly appended bytes after `from_offset` (bounded to 256 KiB).
pub(crate) async fn poll_console_delta(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    from_offset: u64,
) -> Result<VpsConsoleChunk> {
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;

    let Ok((mut file, _)) =
        open_console_log_with_fallback(&sftp, &instance.work_dir).await
    else {
        return Ok(VpsConsoleChunk {
            lines: Vec::new(),
            start_offset: 0,
            end_offset: 0,
            has_more_history: false,
            reset: false,
        });
    };
    let meta = file
        .metadata()
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    let file_len = meta.size.unwrap_or(0);
    if file_len == from_offset {
        return Ok(VpsConsoleChunk {
            lines: Vec::new(),
            start_offset: from_offset,
            end_offset: from_offset,
            has_more_history: false,
            reset: false,
        });
    }

    // Detect log rotation / truncation.
    if file_len < from_offset {
        let (entries, start_offset, end_offset, _, _) =
            read_tail_from_open_file(&mut file, LIVE_CONSOLE_LINES, false)
                .await?;
        return Ok(VpsConsoleChunk {
            lines: entries.into_iter().map(|e| e.text).collect(),
            start_offset,
            end_offset,
            has_more_history: start_offset > 0,
            reset: true,
        });
    }

    let read_start = if file_len - from_offset > MAX_DELTA_READ_BYTES {
        file_len - MAX_DELTA_READ_BYTES
    } else {
        from_offset
    };
    file.seek(std::io::SeekFrom::Start(read_start))
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;

    let to_read = (file_len - read_start).min(MAX_DELTA_READ_BYTES) as usize;
    let mut buf = vec![0_u8; to_read];
    let n = read_exact_or_eof(&mut file, &mut buf).await?;
    buf.truncate(n);

    let (entries, _, _) = extract_sanitized_lines_with_offsets(
        &buf,
        read_start,
        read_start > from_offset,
        false,
    );
    let start_offset = entries
        .first()
        .map(|entry| entry.byte_start)
        .unwrap_or(read_start);

    Ok(VpsConsoleChunk {
        lines: entries.into_iter().map(|e| e.text).collect(),
        start_offset,
        end_offset: read_start + n as u64,
        has_more_history: start_offset > 0,
        reset: false,
    })
}

/// Paginates upward by reading a bounded history page (at most
/// `LIVE_CONSOLE_LINES` = 600 lines) immediately preceding `before_offset`.
pub(crate) async fn read_console_older(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    before_offset: u64,
) -> Result<VpsConsoleChunk> {
    if before_offset == 0 {
        return Ok(VpsConsoleChunk {
            lines: Vec::new(),
            start_offset: 0,
            end_offset: 0,
            has_more_history: false,
            reset: false,
        });
    }

    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;

    let (mut file, _) =
        open_console_log_with_fallback(&sftp, &instance.work_dir).await?;
    let file_len = file
        .metadata()
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?
        .size
        .unwrap_or(0);
    let effective_end = before_offset.min(file_len);
    if effective_end == 0 {
        return Ok(VpsConsoleChunk {
            lines: Vec::new(),
            start_offset: 0,
            end_offset: 0,
            has_more_history: false,
            reset: false,
        });
    }

    let read_start = effective_end.saturating_sub(HISTORY_PAGE_READ_BYTES);
    let to_read = (effective_end - read_start) as usize;

    file.seek(std::io::SeekFrom::Start(read_start))
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;

    let mut buf = vec![0_u8; to_read];
    let n = read_exact_or_eof(&mut file, &mut buf).await?;
    buf.truncate(n);

    let (mut entries, _, _) = extract_sanitized_lines_with_offsets(
        &buf,
        read_start,
        read_start > 0,
        false,
    );
    if entries.is_empty() && read_start > 0 && !buf.is_empty() {
        let (fallback, _, _) = extract_sanitized_lines_with_offsets(
            &buf, read_start, false, false,
        );
        entries = fallback;
    }
    let (entries, actual_start) =
        cap_lines_keeping_tail(entries, LIVE_CONSOLE_LINES, read_start);

    Ok(VpsConsoleChunk {
        lines: entries.into_iter().map(|e| e.text).collect(),
        start_offset: actual_start,
        end_offset: read_start + n as u64,
        has_more_history: actual_start > 0,
        reset: false,
    })
}

/// Safely injects a single-line Minecraft server command into the instance's
/// named FIFO `stdin.pipe` (rejects control characters and newlines).
pub(crate) async fn send_console_command(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    command: &str,
) -> Result<()> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if trimmed.len() > 4096 || trimmed.chars().any(|c| c.is_control()) {
        return Err(ErrorKind::InputError(
            "Console command must be a single line without control characters"
                .to_string(),
        )
        .as_error());
    }

    let session = get_or_connect_session(data, node).await?;
    let quoted_dir = shell_quote(&instance.work_dir)?;
    let quoted_cmd = shell_quote(trimmed)?;
    let read_instance_process =
        crate::api::vps::instances::read_instance_process_script();
    let helpers = crate::api::vps::instances::EXTERNAL_JAVA_HELPERS_SH;
    let script = format!(
        r#"
WORKDIR={quoted_dir}
PIDFILE="$WORKDIR/instance.pid"
PID=""
if [ -f "$PIDFILE" ]; then
    {read_instance_process}
fi
if [ -n "$PID" ] && [ -p "$WORKDIR/stdin.pipe" ]; then
    # Bounded FIFO write: never block indefinitely on a stale pipe with no reader.
    if command -v timeout >/dev/null 2>&1; then
        if timeout 3 sh -c 'printf "%s\n" "$1" > "$2"' _ {quoted_cmd} "$WORKDIR/stdin.pipe" 2>/dev/null; then
            exit 0
        fi
    else
        (printf '%s\n' {quoted_cmd} > "$WORKDIR/stdin.pipe") &
        WP=$!
        i=0
        while [ "$i" -lt 30 ] && kill -0 "$WP" 2>/dev/null; do
            sleep 0.1 2>/dev/null || sleep 1
            i=$((i + 1))
        done
        if ! kill -0 "$WP" 2>/dev/null; then
            wait "$WP" && exit 0
        else
            kill -9 "$WP" 2>/dev/null || true
            wait "$WP" 2>/dev/null || true
        fi
    fi
    echo 'PIPE_WRITE_TIMEOUT' >&2
    exit 23
fi
# Clean up orphaned FIFO if no live managed process holds it.
if [ -z "$PID" ] && [ -p "$WORKDIR/stdin.pipe" ]; then
    rm -f -- "$WORKDIR/stdin.pipe"
fi
{helpers}
find_external_java_for_dir "$WORKDIR"
if [ -n "$EXT_PID" ]; then
    echo 'EXTERNAL_NO_STDIN' >&2
    exit 22
fi
echo 'NOT_RUNNING' >&2
exit 21
"#
    );
    let out = session.exec_bounded(&script, CONSOLE_CMD_TIMEOUT).await?;
    if out.exit_code == 22 {
        return Err(ErrorKind::InputError(
            "VPS_ERR_EXTERNAL_CONSOLE_READONLY".to_string(),
        )
        .as_error());
    }
    if out.exit_code != 0 {
        return Err(ErrorKind::OtherError(
            "Server is not running or console pipe is unavailable".to_string(),
        )
        .as_error());
    }
    Ok(())
}

/// Exports `console.log` (up to 4 MiB tail) with public IPs, node host,
/// username paths, and private key blocks automatically redacted.
pub(crate) async fn export_sanitized_console_log(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
) -> Result<String> {
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;

    let (mut file, _) =
        open_console_log_with_fallback(&sftp, &instance.work_dir).await?;
    let meta = file
        .metadata()
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    let file_len = meta.size.unwrap_or(0);
    let read_start = file_len.saturating_sub(MAX_EXPORT_BYTES);
    if read_start > 0 {
        file.seek(std::io::SeekFrom::Start(read_start))
            .await
            .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    }

    let to_read = (file_len - read_start) as usize;
    let mut buf = vec![0_u8; to_read];
    let n = read_exact_or_eof(&mut file, &mut buf).await?;
    buf.truncate(n);

    let raw = String::from_utf8_lossy(&buf);
    let cleaned = sanitize_console_lines(&raw).join("\n");
    Ok(redact_sensitive_text(
        &cleaned,
        &[node.host.as_str()],
        &[node.username.as_str()],
    ))
}

async fn read_exact_or_eof<R: AsyncReadExt + Unpin>(
    reader: &mut R,
    buf: &mut [u8],
) -> Result<usize> {
    let mut total = 0;
    while total < buf.len() {
        let n = reader
            .read(&mut buf[total..])
            .await
            .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
        if n == 0 {
            break;
        }
        total += n;
    }
    Ok(total)
}

const LIVE_CONSOLE_LINES: usize = 600;
const MAX_ARCHIVE_BYTES: u64 = 16 * 1024 * 1024;
// Keep brief tab switches cheap without occupying SSH slots for idle views.
const CONSOLE_DISCONNECT_GRACE: Duration = Duration::from_secs(2);

struct ConsoleStream {
    id: u64,
    leases: HashSet<uuid::Uuid>,
    stop_at: tokio::sync::watch::Sender<Option<tokio::time::Instant>>,
    replay: tokio::sync::watch::Sender<u64>,
}

enum ConsoleStreamPacket {
    Reset {
        entries: Vec<PositionedLine>,
        start_offset: u64,
        end_offset: u64,
    },
    Append {
        entries: Vec<PositionedLine>,
        end_offset: u64,
    },
}

struct LiveLine {
    display: String,
    archive: String,
    byte_start: u64,
}

struct ConsoleArchive {
    path: PathBuf,
    file: Option<tokio::io::BufWriter<tokio::fs::File>>,
    bytes: u64,
}

impl ConsoleArchive {
    async fn append(&mut self, line: &str) -> std::io::Result<()> {
        let length = line.len() as u64 + 1;
        if self.file.is_none() {
            if let Some(directory) = self.path.parent() {
                tokio::fs::create_dir_all(directory).await?;
            }
            self.open().await?;
        }
        if self.bytes + length > MAX_ARCHIVE_BYTES {
            if let Some(mut file) = self.file.take() {
                file.flush().await?;
            }
            tokio::fs::rename(
                &self.path,
                self.path.with_extension("previous.log"),
            )
            .await?;
            self.open().await?;
        }
        let file = self.file.as_mut().expect("console archive is open");
        file.write_all(line.as_bytes()).await?;
        file.write_all(b"\n").await?;
        self.bytes += length;
        Ok(())
    }

    async fn open(&mut self) -> std::io::Result<()> {
        let mut options = tokio::fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        options.mode(0o600);
        let file = options.open(&self.path).await?;
        self.bytes = file.metadata().await?.len();
        self.file = Some(tokio::io::BufWriter::new(file));
        Ok(())
    }
}

fn redact_for_archive(
    line: &str,
    node: &VpsNodeRecord,
    private_key_block: &mut bool,
) -> String {
    if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----") {
        *private_key_block = true;
    }
    let saved = if *private_key_block {
        "[REDACTED_PRIVATE_KEY]".to_string()
    } else {
        redact_sensitive_text(line, &[&node.host], &[&node.username])
    };
    if line.contains("-----END ") && line.contains("PRIVATE KEY-----") {
        *private_key_block = false;
    }
    saved
}

async fn consume_console_lines(
    mut packets: tokio::sync::mpsc::Receiver<ConsoleStreamPacket>,
    mut replay: tokio::sync::watch::Receiver<u64>,
    instance_id: &str,
    node: &VpsNodeRecord,
    mut archive: Option<ConsoleArchive>,
) {
    let mut recent: VecDeque<LiveLine> =
        VecDeque::with_capacity(LIVE_CONSOLE_LINES);
    let mut private_key_block = false;
    let mut window_start_offset = 0u64;
    let mut end_offset = 0u64;
    let mut initialized = false;

    loop {
        tokio::select! {
            biased;
            packet = packets.recv() => {
                let Some(packet) = packet else {
                    break;
                };
                match packet {
                    ConsoleStreamPacket::Reset {
                        entries,
                        start_offset,
                        end_offset: next_end,
                    } => {
                        recent.clear();
                        private_key_block = false;
                        let mut display_lines = Vec::with_capacity(entries.len());
                        for entry in entries {
                            let archive_line = redact_for_archive(
                                &entry.text,
                                node,
                                &mut private_key_block,
                            );
                            if recent.len() == LIVE_CONSOLE_LINES
                                && let Some(oldest) = recent.pop_front()
                                && let Some(file) = &mut archive
                                && file.append(&oldest.archive).await.is_err()
                            {
                                tracing::warn!(
                                    %instance_id,
                                    "Unable to write VPS console overflow log"
                                );
                                archive = None;
                            }
                            display_lines.push(entry.text.clone());
                            recent.push_back(LiveLine {
                                display: entry.text,
                                archive: archive_line,
                                byte_start: entry.byte_start,
                            });
                        }
                        window_start_offset = recent
                            .front()
                            .map(|item| item.byte_start)
                            .unwrap_or(start_offset);
                        end_offset = next_end;
                        initialized = true;
                        emit_console_log(&VpsConsoleLogEvent {
                            instance_id: instance_id.to_string(),
                            lines: display_lines,
                            reset: true,
                            ended: false,
                            start_offset: Some(window_start_offset),
                            end_offset: Some(end_offset),
                            has_more_history: Some(window_start_offset > 0),
                        });
                    }
                    ConsoleStreamPacket::Append {
                        entries,
                        end_offset: next_end,
                    } => {
                        let mut display_lines = Vec::with_capacity(entries.len());
                        for entry in entries {
                            let archive_line = redact_for_archive(
                                &entry.text,
                                node,
                                &mut private_key_block,
                            );
                            if recent.len() == LIVE_CONSOLE_LINES
                                && let Some(oldest) = recent.pop_front()
                                && let Some(file) = &mut archive
                                && file.append(&oldest.archive).await.is_err()
                            {
                                tracing::warn!(
                                    %instance_id,
                                    "Unable to write VPS console overflow log"
                                );
                                archive = None;
                            }
                            display_lines.push(entry.text.clone());
                            recent.push_back(LiveLine {
                                display: entry.text,
                                archive: archive_line,
                                byte_start: entry.byte_start,
                            });
                        }
                        if let Some(first) = recent.front() {
                            window_start_offset = first.byte_start;
                        }
                        end_offset = next_end;
                        initialized = true;
                        emit_console_log(&VpsConsoleLogEvent {
                            instance_id: instance_id.to_string(),
                            lines: display_lines,
                            reset: false,
                            ended: false,
                            start_offset: Some(window_start_offset),
                            end_offset: Some(end_offset),
                            has_more_history: Some(window_start_offset > 0),
                        });
                    }
                }
                // Flush once per packet after notifying the UI, not per line.
                if let Some(file) = archive.as_mut().and_then(|a| a.file.as_mut())
                    && let Err(error) = file.flush().await
                {
                    tracing::warn!(%error, %instance_id, "Unable to flush VPS console archive");
                    archive = None;
                }
            }
            changed = replay.changed() => {
                if changed.is_err() {
                    break;
                }
                if initialized {
                    let display_lines = recent
                        .iter()
                        .map(|item| item.display.clone())
                        .collect();
                    emit_console_log(&VpsConsoleLogEvent {
                        instance_id: instance_id.to_string(),
                        lines: display_lines,
                        reset: true,
                        ended: false,
                        start_offset: Some(window_start_offset),
                        end_offset: Some(end_offset),
                        has_more_history: Some(window_start_offset > 0),
                    });
                }
            }
        }
    }
}

async fn wait_for_console_stop(
    mut stop_at: tokio::sync::watch::Receiver<Option<tokio::time::Instant>>,
) {
    loop {
        let deadline = *stop_at.borrow_and_update();
        if let Some(deadline) = deadline {
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => {
                    if *stop_at.borrow() == Some(deadline) {
                        return;
                    }
                },
                changed = stop_at.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
        } else if stop_at.changed().await.is_err() {
            return;
        }
    }
}

/// Follows `console.log` over a single SFTP session: opens the file, reads the
/// trailing 600 lines from that exact open handle, and continues reading new
/// bytes from the ending byte offset on the same handle so no lines are missed
/// between initial snapshot and live tailing. Detects truncation and log
/// rotation, emitting a reset snapshot and repositioning automatically.
async fn stream_console_file(
    sftp: crate::api::vps::ssh::VpsSftpSession,
    log_path: &str,
    send: tokio::sync::mpsc::Sender<ConsoleStreamPacket>,
    stop: impl std::future::Future<Output = ()>,
) -> Result<()> {
    tokio::pin!(stop);
    let max_deadline =
        tokio::time::Instant::now() + CONSOLE_STREAM_MAX_DURATION;

    let work_dir = log_path.strip_suffix("/console.log").unwrap_or(log_path);
    let mut active_log_path = log_path.to_string();
    let mut open_file: Option<russh_sftp::client::fs::File> = None;
    let mut offset = 0u64;
    let mut partial_line: Vec<u8> = Vec::new();
    let mut partial_start = 0u64;
    let mut sent_empty_initial = false;
    let mut next_rotation_check = tokio::time::Instant::now();

    loop {
        if tokio::time::Instant::now() >= max_deadline {
            break;
        }

        if open_file.is_none() {
            let open_res = tokio::select! {
                () = &mut stop => break,
                res = open_console_log_with_fallback(&sftp, work_dir) => res,
            };
            match open_res {
                Ok((mut file, resolved_path)) => {
                    active_log_path = resolved_path;
                    let tail_res = tokio::select! {
                        () = &mut stop => break,
                        res = read_tail_from_open_file(
                            &mut file,
                            LIVE_CONSOLE_LINES,
                            true,
                        ) => res,
                    };
                    let (entries, start_offset, end_offset, partial, p_start) =
                        tail_res?;
                    offset = end_offset;
                    partial_line = partial;
                    partial_start = p_start;
                    sent_empty_initial = true;
                    if send
                        .send(ConsoleStreamPacket::Reset {
                            entries,
                            start_offset,
                            end_offset,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                    open_file = Some(file);
                    continue;
                }
                Err(_) => {
                    if !sent_empty_initial {
                        sent_empty_initial = true;
                        if send
                            .send(ConsoleStreamPacket::Reset {
                                entries: Vec::new(),
                                start_offset: 0,
                                end_offset: 0,
                            })
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    tokio::select! {
                        () = &mut stop => break,
                        () = tokio::time::sleep(CONSOLE_MISSING_POLL_INTERVAL) => continue,
                    }
                }
            }
        }

        let file = open_file.as_mut().expect("open_file checked above");
        let poll_started = tokio::time::Instant::now();
        let fd_meta = tokio::select! {
            () = &mut stop => break,
            res = file.metadata() => res,
        };
        let (fd_size, fd_mtime) = match fd_meta {
            Ok(meta) => (meta.size.unwrap_or(0), meta.mtime),
            Err(err) => {
                return Err(ErrorKind::OtherError(format!(
                    "Failed reading open console.log metadata: {err}"
                ))
                .as_error());
            }
        };

        // Case 1: In-place truncation on the open file descriptor.
        if fd_size < offset {
            let tail_res = tokio::select! {
                () = &mut stop => break,
                res = read_tail_from_open_file(
                    file,
                    LIVE_CONSOLE_LINES,
                    true,
                ) => res,
            };
            let (entries, start_offset, end_offset, partial, p_start) =
                tail_res?;
            offset = end_offset;
            partial_line = partial;
            partial_start = p_start;
            if send
                .send(ConsoleStreamPacket::Reset {
                    entries,
                    start_offset,
                    end_offset,
                })
                .await
                .is_err()
            {
                break;
            }
            continue;
        }

        // Case 2: Newly appended bytes on the exact same open file handle.
        if fd_size > offset {
            let seek_res = tokio::select! {
                () = &mut stop => break,
                res = file.seek(std::io::SeekFrom::Start(offset)) => res,
            };
            seek_res
                .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;

            let to_read = (fd_size - offset).min(MAX_DELTA_READ_BYTES) as usize;
            let mut buf = vec![0_u8; to_read];
            let read_res = tokio::select! {
                () = &mut stop => break,
                res = read_exact_or_eof(file, &mut buf) => res,
            };
            let n = read_res?;
            if n > 0 {
                buf.truncate(n);
                let chunk_start = offset;
                offset += n as u64;

                let (combined, base_offset) = if partial_line.is_empty() {
                    (buf, chunk_start)
                } else {
                    let mut merged =
                        Vec::with_capacity(partial_line.len() + buf.len());
                    merged.extend_from_slice(&partial_line);
                    merged.extend_from_slice(&buf);
                    partial_line.clear();
                    (merged, partial_start)
                };

                let (mut entries, mut next_partial, next_partial_start) =
                    extract_sanitized_lines_with_offsets(
                        &combined,
                        base_offset,
                        false,
                        true,
                    );
                // Prevent an unterminated giant line from growing partial_line forever.
                if next_partial.len() > MAX_LINE_CHARS * 4 {
                    let segment = String::from_utf8_lossy(&next_partial);
                    if let Some(text) = sanitize_single_segment(&segment) {
                        entries.push(PositionedLine {
                            text,
                            byte_start: next_partial_start,
                            byte_end: offset,
                        });
                    }
                    next_partial.clear();
                }
                partial_line = next_partial;
                partial_start = next_partial_start;

                if !entries.is_empty()
                    && send
                        .send(ConsoleStreamPacket::Append {
                            entries,
                            end_offset: offset,
                        })
                        .await
                        .is_err()
                {
                    break;
                }
                continue;
            }
        }

        // Case 3: At EOF on the open handle — if we were reading fallback
        // logs/latest.log and console.log now exists, switch over to console.log;
        // otherwise check whether active_log_path was rotated or unlinked.
        // A normal append only needs fstat. Avoid extra serial SFTP round trips
        // on every idle poll, especially when following logs/latest.log.
        if poll_started < next_rotation_check {
            tokio::select! {
                () = &mut stop => break,
                () = tokio::time::sleep_until(poll_started + CONSOLE_FOLLOW_POLL_INTERVAL) => continue,
            }
        }
        next_rotation_check = poll_started + CONSOLE_ROTATION_CHECK_INTERVAL;
        if active_log_path != log_path {
            let primary_exists = tokio::select! {
                () = &mut stop => break,
                res = sftp.metadata(log_path) => res.is_ok(),
            };
            if primary_exists {
                open_file = None;
                offset = 0;
                partial_line.clear();
                partial_start = 0;
                continue;
            }
        }
        let path_meta = tokio::select! {
            () = &mut stop => break,
            res = sftp.metadata(&active_log_path) => res,
        };
        match path_meta {
            Err(_) => {
                // File unlinked/moved during rotation: close handle and wait for replacement.
                open_file = None;
                offset = 0;
                partial_line.clear();
                partial_start = 0;
                tokio::select! {
                    () = &mut stop => break,
                    () = tokio::time::sleep(CONSOLE_MISSING_POLL_INTERVAL) => continue,
                }
            }
            Ok(pm)
                if pm.size.unwrap_or(0) != fd_size
                    || (pm.mtime.is_some()
                        && fd_mtime.is_some()
                        && pm.mtime != fd_mtime) =>
            {
                // Re-stat the open file handle FIRST to distinguish normal log
                // appending (same inode grew between fstat and stat) from true
                // log rotation/replacement (#28).
                let recheck = tokio::select! {
                    () = &mut stop => break,
                    res = file.metadata() => res,
                };
                if let Ok(fd_meta2) = recheck {
                    let fd_size2 = fd_meta2.size.unwrap_or(0);
                    let pm_size = pm.size.unwrap_or(0);
                    if fd_size2 < offset {
                        // In-place truncation on the same fd — let Case 1 handle it.
                        continue;
                    }
                    if fd_size2 > offset && fd_size2 >= pm_size {
                        // Normal append on the same open file — read delta without resetting.
                        continue;
                    }
                    if fd_size2 == pm_size && fd_meta2.mtime == pm.mtime {
                        // Metadata caught up on the exact same file.
                        continue;
                    }
                }
                // Path now points to a rotated/replaced file.
                open_file = None;
                offset = 0;
                partial_line.clear();
                partial_start = 0;
                continue;
            }
            Ok(_) => {
                tokio::select! {
                    () = &mut stop => break,
                    () = tokio::time::sleep_until(poll_started + CONSOLE_FOLLOW_POLL_INTERVAL) => {}
                }
            }
        }
    }

    if let Some(file) = open_file {
        let _ = file.close().await;
    }
    Ok(())
}

/// Begins or resumes a unified live console subscription (initial 600-line tail
/// + gapless continuation on the same SFTP handle). Registers before the SSH
/// connection can suspend.
pub(crate) fn start_console_stream(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    lease: uuid::Uuid,
    log_dir: Option<PathBuf>,
) -> Result<()> {
    let instance_id = validate_instance_id(&instance.id)?;
    let log_path = format!("{}/console.log", instance.work_dir);
    let archive = log_dir.map(|directory| ConsoleArchive {
        path: directory
            .join("vps-console")
            .join(format!("{instance_id}.log")),
        file: None,
        bytes: 0,
    });

    let Ok(mut streams) = ACTIVE_CONSOLE_STREAMS.lock() else {
        return Err(ErrorKind::OtherError(
            "VPS console stream registry is unavailable".into(),
        )
        .as_error());
    };
    if let Some(stream) = streams.get_mut(&instance_id) {
        let stop_at = *stream.stop_at.borrow();
        if stop_at.is_none_or(|deadline| deadline > tokio::time::Instant::now())
        {
            stream.leases.insert(lease);
            stream.stop_at.send_replace(None);
            stream.replay.send_modify(|seq| *seq = seq.wrapping_add(1));
            return Ok(());
        }
    }
    let id = NEXT_CONSOLE_STREAM_ID.fetch_add(1, Ordering::Relaxed);
    let (stop_at, stop_receiver) = tokio::sync::watch::channel(None);
    let (replay_tx, replay_rx) = tokio::sync::watch::channel(0u64);
    streams.insert(
        instance_id.clone(),
        ConsoleStream {
            id,
            leases: HashSet::from([lease]),
            stop_at,
            replay: replay_tx,
        },
    );
    drop(streams);

    let data = data.clone();
    let node = node.clone();
    tokio::spawn(async move {
        let (send, receive) = tokio::sync::mpsc::channel(32);
        let stream = async {
            let stop = wait_for_console_stop(stop_receiver);
            tokio::pin!(stop);
            let session = tokio::select! {
                session = get_or_connect_session(&data, &node) => session?,
                () = &mut stop => return Ok(()),
            };
            let sftp = tokio::select! {
                sftp = session.open_sftp() => sftp?,
                () = &mut stop => return Ok(()),
            };
            stream_console_file(sftp, &log_path, send, stop).await
        };
        let read = async {
            let (result, ()) = tokio::join!(
                stream,
                consume_console_lines(
                    receive,
                    replay_rx,
                    &instance_id,
                    &node,
                    archive,
                ),
            );
            if let Err(error) = result {
                tracing::debug!(%error, %instance_id, "Live VPS console stream ended");
            }
        };
        read.await;
        let removed = if let Ok(mut streams) = ACTIVE_CONSOLE_STREAMS.lock()
            && streams
                .get(&instance_id)
                .is_some_and(|stream| stream.id == id)
        {
            streams.remove(&instance_id).is_some()
        } else {
            false
        };
        if removed {
            emit_console_log(&VpsConsoleLogEvent {
                instance_id,
                lines: Vec::new(),
                reset: false,
                ended: true,
                start_offset: None,
                end_offset: None,
                has_more_history: None,
            });
        }
    });
    Ok(())
}

pub(crate) fn stop_console_stream(instance_id: &str, lease: uuid::Uuid) {
    if let Ok(mut streams) = ACTIVE_CONSOLE_STREAMS.lock()
        && let Some(stream) = streams.get_mut(instance_id)
        && stream.leases.remove(&lease)
        && stream.leases.is_empty()
    {
        stream.stop_at.send_replace(Some(
            tokio::time::Instant::now() + CONSOLE_DISCONNECT_GRACE,
        ));
    }
}

/// Immediately stops any active console stream for `instance_id` regardless of
/// remaining frontend leases (used when deleting an instance or its host node).
pub(crate) fn force_stop_console_stream(instance_id: &str) {
    if let Ok(mut streams) = ACTIVE_CONSOLE_STREAMS.lock()
        && let Some(stream) = streams.get_mut(instance_id)
    {
        stream.leases.clear();
        stream
            .stop_at
            .send_replace(Some(tokio::time::Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn archives_only_lines_that_leave_the_live_window() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("vps-console").join("instance.log");
        let archive = ConsoleArchive {
            path: path.clone(),
            file: None,
            bytes: 0,
        };
        let node = VpsNodeRecord {
            id: "test-node".into(),
            name: "test node".into(),
            host: "example.invalid".into(),
            port: 22,
            username: "minecraft".into(),
            auth_kind: crate::api::vps::VpsAuthKind::SshAgent,
            credential_ref: None,
            has_passphrase: false,
            public_key_openssh: None,
            arch: None,
            libc: None,
            os_pretty_name: None,
            keepalive_backend: crate::api::vps::VpsKeepaliveBackend::None,
            created_at: 0,
            updated_at: 0,
        };
        let (sender, receiver) = tokio::sync::mpsc::channel(4);
        let (_replay_tx, replay_rx) = tokio::sync::watch::channel(0u64);
        let mut entries = vec![PositionedLine {
            text: "example.invalid".to_string(),
            byte_start: 0,
            byte_end: 16,
        }];
        let mut pos = 16u64;
        for index in 0..LIVE_CONSOLE_LINES {
            let text = format!("line {index}");
            let len = text.len() as u64 + 1;
            entries.push(PositionedLine {
                text,
                byte_start: pos,
                byte_end: pos + len,
            });
            pos += len;
        }
        sender
            .send(ConsoleStreamPacket::Append {
                entries,
                end_offset: pos,
            })
            .await
            .unwrap();
        drop(sender);
        consume_console_lines(
            receiver,
            replay_rx,
            "instance",
            &node,
            Some(archive),
        )
        .await;
        assert_eq!(
            tokio::fs::read_to_string(path).await.unwrap(),
            "[REDACTED_HOST]\n",
        );
    }

    #[test]
    fn extract_and_cap_lines_preserves_exact_byte_cursor() {
        let mut raw = Vec::new();
        let mut offsets = Vec::new();
        for i in 0..750 {
            offsets.push(raw.len() as u64);
            raw.extend_from_slice(format!("entry-{i:04}\n").as_bytes());
        }
        let (entries, partial, _) =
            extract_sanitized_lines_with_offsets(&raw, 0, false, true);
        assert!(partial.is_empty());
        assert_eq!(entries.len(), 750);

        let (capped, start_offset) =
            cap_lines_keeping_tail(entries, LIVE_CONSOLE_LINES, 0);
        assert_eq!(capped.len(), LIVE_CONSOLE_LINES);
        assert_eq!(capped[0].text, "entry-0150");
        assert_eq!(start_offset, offsets[150]);
    }

    #[tokio::test]
    async fn idle_console_only_stops_after_last_lease() {
        let id = uuid::Uuid::new_v4().to_string();
        let first = uuid::Uuid::new_v4();
        let second = uuid::Uuid::new_v4();
        let (stop_at, receiver) = tokio::sync::watch::channel(None);
        let (replay, _) = tokio::sync::watch::channel(0);
        ACTIVE_CONSOLE_STREAMS.lock().unwrap().insert(
            id.clone(),
            ConsoleStream {
                id: 0,
                leases: HashSet::from([first, second]),
                stop_at,
                replay,
            },
        );
        stop_console_stream(&id, first);
        assert!(receiver.borrow().is_none());
        stop_console_stream(&id, second);
        let deadline = receiver.borrow().unwrap();
        assert!(
            deadline <= tokio::time::Instant::now() + Duration::from_secs(2)
        );
        ACTIVE_CONSOLE_STREAMS.lock().unwrap().remove(&id);
    }

    #[tokio::test]
    async fn console_timer_reopening_cancels_the_old_deadline() {
        let (sender, receiver) =
            tokio::sync::watch::channel(Some(tokio::time::Instant::now()));
        sender.send_replace(None);
        let wait = wait_for_console_stop(receiver);
        tokio::pin!(wait);
        assert!(
            std::future::poll_fn(|cx| {
                std::task::Poll::Ready(wait.as_mut().poll(cx).is_pending())
            })
            .await
        );
        sender.send_replace(Some(tokio::time::Instant::now()));
        wait.await;
    }
}
