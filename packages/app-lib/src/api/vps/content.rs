// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! Community content installation (mods, datapacks, worlds) for remote VPS
//! Minecraft server instances.
//!
//! Architecture & security invariants:
//! - Downloads reuse Axolotl's unified `util::fetch::download_to_path` engine
//!   (multi-connection segmented downloads, mirror routing, proxy, DoH, and
//!   cryptographic SHA-1/SHA-256/SHA-512 verification).
//! - Only HTTPS URLs without embedded credentials are accepted.
//! - Mod and datapack uploads enforce canonical path confinement within
//!   `<work_dir>`, reject symlinks, stage into UUIDv4 exclusive temp files
//!   (`CREATE | EXCLUDE | WRITE`), and atomically commit via POSIX `mv -f --`.
//! - World archives are validated locally using `async_zip` (Zip Slip, symlink,
//!   Zip Bomb size/count limits, `__MACOSX` stripping, nested `level.dat`
//!   hoisting), repacked into a streaming `.tar.gz`, uploaded via SFTP, and
//!   extracted into a non-colliding remote folder so existing saves are never
//!   overwritten.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use async_zip::tokio::read::fs::ZipFileReader;
use flate2::Compression;
use flate2::write::GzEncoder;
use futures::io::AsyncReadExt as FuturesAsyncReadExt;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileType, OpenFlags, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;
use uuid::Uuid;

use crate::api::vps::instances::{
    check_managed_children, get_instance_metrics, read_instance_properties,
    write_instance_properties,
};
use crate::api::vps::shell::{shell_quote, validate_mod_filename};
use crate::api::vps::ssh::{
    VpsSession, VpsSftpSession, get_or_connect_session,
};
use crate::api::vps::types::{
    VpsContentInstallProgressEvent, VpsContentInstallRequest,
    VpsContentInstallResult, VpsContentKind, VpsFileEntry, VpsFileEntryType,
    VpsInstance, VpsInstanceStatus, VpsModEntry, VpsNodeRecord, VpsWorldEntry,
};
use crate::state::store::Handle;
use crate::util::fetch::{
    ContentValidation, DownloadRequest, Integrity, ResourceClass,
    download_to_path,
};
use crate::{ErrorKind, Result, State};

const MAX_MOD_OR_DATAPACK_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB
const MAX_WORLD_ZIP_BYTES: u64 = 1024 * 1024 * 1024; // 1 GiB compressed
const MAX_WORLD_UNCOMPRESSED_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB
const MAX_WORLD_ENTRIES: usize = 50_000;
const MAX_TEXT_FILE_BYTES: u64 = 2 * 1024 * 1024; // 2 MiB for Monaco text edit
const WORLD_EXTRACT_TIMEOUT: Duration = Duration::from_secs(180);

fn emit_content_progress(event: &VpsContentInstallProgressEvent) {
    #[cfg(feature = "tauri")]
    {
        use tauri::Emitter;
        if let Ok(state) = crate::EventState::get() {
            let _ = state.app.emit("vps:content_progress", event);
        }
    }
    #[cfg(not(feature = "tauri"))]
    let _ = event;
}

fn validate_https_url(raw: &str) -> Result<Url> {
    let url = Url::parse(raw.trim()).map_err(|_| {
        ErrorKind::InputError("Invalid content download URL".to_string())
            .as_error()
    })?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
    {
        return Err(ErrorKind::InputError(
            "Content download URL must use HTTPS without credentials"
                .to_string(),
        )
        .as_error());
    }
    Ok(url)
}

fn classify_resource(url: &Url) -> ResourceClass {
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    if host.ends_with("modrinth.com") {
        ResourceClass::Modrinth
    } else if host.ends_with("forgecdn.net") || host.ends_with("curseforge.com")
    {
        ResourceClass::CurseForge
    } else {
        ResourceClass::Other
    }
}

fn validate_hex_hash(
    value: Option<&str>,
    expected_len: usize,
    label: &str,
) -> Result<Option<String>> {
    let Some(raw) = value.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if raw.len() != expected_len || !raw.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(ErrorKind::InputError(format!(
            "Invalid {label} checksum format"
        ))
        .as_error());
    }
    Ok(Some(raw.to_ascii_lowercase()))
}

fn validate_zip_filename(name: &str, label: &str) -> Result<String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 255
        || trimmed.starts_with('.')
        || trimmed.starts_with('-')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err(ErrorKind::InputError(format!("Invalid {label} filename"))
            .as_error());
    }
    if !trimmed.to_ascii_lowercase().ends_with(".zip") {
        return Err(ErrorKind::InputError(format!(
            "Only .zip {label} files are supported"
        ))
        .as_error());
    }
    Ok(trimmed.to_string())
}

fn validate_content_filename(
    kind: VpsContentKind,
    name: &str,
) -> Result<String> {
    match kind {
        VpsContentKind::Mod => {
            let safe = validate_mod_filename(name.trim())?;
            if !safe.to_ascii_lowercase().ends_with(".jar") {
                return Err(ErrorKind::InputError(
                    "Community mod file must end with .jar".to_string(),
                )
                .as_error());
            }
            if safe.starts_with('.') || safe.starts_with('-') {
                return Err(ErrorKind::InputError(
                    "Invalid mod filename".to_string(),
                )
                .as_error());
            }
            Ok(safe)
        }
        VpsContentKind::Datapack => validate_zip_filename(name, "datapack"),
        VpsContentKind::World => validate_zip_filename(name, "world archive"),
    }
}

/// Validates a `level-name` read from `server.properties` or supplied by the
/// caller without silently trimming leading/trailing spaces (#03).
fn validate_level_name(raw: &str) -> Result<String> {
    if raw != raw.trim()
        || raw.is_empty()
        || raw.len() > 128
        || raw == "."
        || raw == ".."
        || raw.contains('/')
        || raw.contains('\\')
        || raw.contains("..")
        || raw.chars().any(|c| c.is_control())
    {
        return Err(ErrorKind::InputError(
            "Invalid level-name in server.properties".to_string(),
        )
        .as_error());
    }
    Ok(raw.to_string())
}

fn parse_level_name_from_properties(content: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with('!')
        {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=')
            && k.trim() == "level-name"
        {
            let value = v.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

/// Updates or appends `level-name=<new_world_name>` in `server.properties`
/// while preserving all comments, blank lines, and unrelated properties.
fn update_level_name_in_properties(
    content: &str,
    new_level_name: &str,
) -> String {
    let mut replaced = false;
    let mut lines: Vec<String> = content
        .lines()
        .map(|line| {
            let trimmed = line.trim();
            if !trimmed.starts_with('#')
                && !trimmed.starts_with('!')
                && let Some((k, _)) = trimmed.split_once('=')
                && k.trim() == "level-name"
            {
                replaced = true;
                return format!("level-name={new_level_name}");
            }
            line.to_string()
        })
        .collect();
    if !replaced {
        lines.push(format!("level-name={new_level_name}"));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn slugify_ascii(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len().min(48));
    let mut last_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace())
            && !slug.is_empty()
            && !last_dash
        {
            slug.push('-');
            last_dash = true;
        }
        if slug.len() >= 48 {
            break;
        }
    }
    slug.trim_matches('-').to_string()
}

/// Produces a safe POSIX directory slug for a newly installed world folder.
fn sanitize_world_dir_base(title: Option<&str>, file_name: &str) -> String {
    if let Some(title) = title.map(str::trim).filter(|s| !s.is_empty()) {
        let slug = slugify_ascii(title);
        if !slug.is_empty() {
            return slug;
        }
    }
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let slug = slugify_ascii(stem);
    if slug.is_empty() {
        "community-world".to_string()
    } else {
        slug
    }
}

fn is_symlink_meta(meta: &russh_sftp::client::fs::Metadata) -> bool {
    meta.is_symlink() || meta.file_type() == FileType::Symlink
}

fn is_regular_file_meta(meta: &russh_sftp::client::fs::Metadata) -> bool {
    meta.is_regular() || meta.file_type() == FileType::File
}

fn strip_disabled_suffix_ci(name: &str) -> &str {
    const SUFFIX: &str = ".disabled";
    if name.len() >= SUFFIX.len()
        && name[name.len() - SUFFIX.len()..].eq_ignore_ascii_case(SUFFIX)
    {
        &name[..name.len() - SUFFIX.len()]
    } else {
        name
    }
}

/// Verifies that the registered `<work_dir>` is a real non-symlink directory
/// whose canonical path still matches the registered path (#01).
pub(crate) async fn verify_registered_work_dir(
    sftp: &russh_sftp::client::SftpSession,
    instance: &VpsInstance,
) -> Result<String> {
    let registered = instance.work_dir.trim_end_matches('/');
    if registered.is_empty() || !registered.starts_with('/') {
        return Err(ErrorKind::InputError(
            "Instance has an invalid remote work directory path".to_string(),
        )
        .as_error());
    }
    let meta = sftp.symlink_metadata(registered).await.map_err(|e| {
        ErrorKind::OtherError(format!(
            "Failed inspecting registered remote instance directory '{registered}': {e}"
        ))
        .as_error()
    })?;
    if is_symlink_meta(&meta) {
        return Err(ErrorKind::InputError(format!(
            "Remote instance directory '{registered}' is now a symbolic link; please re-verify the instance directory before accessing files"
        ))
        .as_error());
    }
    if !meta.is_dir() {
        return Err(ErrorKind::InputError(format!(
            "Remote instance directory '{registered}' is no longer a directory"
        ))
        .as_error());
    }
    let canonical = sftp
        .canonicalize(registered)
        .await
        .map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed to resolve remote instance work directory: {e}"
            ))
            .as_error()
        })?
        .trim_end_matches('/')
        .to_string();
    if canonical != registered {
        return Err(ErrorKind::InputError(format!(
            "Remote instance directory '{registered}' resolved to unexpected path '{canonical}' (possible symlink or mount redirect). Re-verify this instance directory before continuing."
        ))
        .as_error());
    }
    Ok(canonical)
}

/// Ensures `relative_segments` (e.g. `["mods"]` or `["world", "datapacks"]`)
/// exists under `<work_dir>` without traversing any symbolic links, and returns
/// `(raw_target_dir, canonical_target_dir)`.
async fn ensure_and_canonicalize_subdir(
    sftp: &russh_sftp::client::SftpSession,
    instance: &VpsInstance,
    relative_segments: &[&str],
) -> Result<(String, String)> {
    let canonical_work_dir = verify_registered_work_dir(sftp, instance).await?;

    let mut current = canonical_work_dir.clone();
    let mut expected_canonical = canonical_work_dir.clone();

    for segment in relative_segments {
        current = format!("{current}/{segment}");
        expected_canonical = format!("{expected_canonical}/{segment}");

        match sftp.symlink_metadata(&current).await {
            Ok(meta) => {
                if is_symlink_meta(&meta) {
                    return Err(ErrorKind::InputError(format!(
                        "Refusing to access symbolic link directory '{segment}'"
                    ))
                    .as_error());
                }
                if !meta.is_dir() {
                    return Err(ErrorKind::InputError(format!(
                        "Remote path '{segment}' exists and is not a directory"
                    ))
                    .as_error());
                }
            }
            Err(SftpError::Status(status))
                if status.status_code == StatusCode::NoSuchFile =>
            {
                let create_result = sftp.create_dir(&current).await;
                let created_meta =
                    sftp.symlink_metadata(&current).await.map_err(|e| {
                        let e = create_result.err().unwrap_or(e);
                        ErrorKind::OtherError(format!(
                            "Failed inspecting created remote directory '{segment}': {e}"
                        ))
                        .as_error()
                    })?;
                if is_symlink_meta(&created_meta) || !created_meta.is_dir() {
                    return Err(ErrorKind::InputError(format!(
                        "Remote directory '{segment}' is invalid or a symbolic link"
                    ))
                    .as_error());
                }
            }
            Err(e) => {
                return Err(ErrorKind::OtherError(format!(
                    "Failed inspecting remote directory '{segment}': {e}"
                ))
                .as_error());
            }
        }
    }

    let canonical_target = sftp
        .canonicalize(&current)
        .await
        .map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed resolving canonical remote directory: {e}"
            ))
            .as_error()
        })?
        .trim_end_matches('/')
        .to_string();

    if canonical_target != expected_canonical {
        return Err(ErrorKind::InputError(
            "Remote target directory resolves outside instance work directory"
                .to_string(),
        )
        .as_error());
    }

    Ok((current, canonical_target))
}

/// Streams a local file to a UUIDv4 exclusive temp file inside
/// `canonical_dir` and atomically replaces `<canonical_dir>/<file_name>` via
/// POSIX `mv -f --` after checking symlink invariants.
async fn stream_upload_and_commit_file<F>(
    session: &VpsSession,
    sftp: VpsSftpSession,
    local_path: &Path,
    raw_dir: &str,
    canonical_dir: &str,
    file_name: &str,
    mut on_progress: F,
) -> Result<(String, u64)>
where
    F: FnMut(u64, u64),
{
    let meta = tokio::fs::metadata(local_path).await.map_err(|e| {
        ErrorKind::OtherError(format!("Failed reading staged file: {e}"))
            .as_error()
    })?;
    let total_bytes = meta.len();

    let target_path = format!("{canonical_dir}/{file_name}");
    match sftp.symlink_metadata(&target_path).await {
        Ok(target_meta) => {
            if is_symlink_meta(&target_meta) {
                return Err(ErrorKind::InputError(
                    "Refusing to overwrite symbolic link in remote directory"
                        .to_string(),
                )
                .as_error());
            }
            if target_meta.is_dir() {
                return Err(ErrorKind::InputError(
                    "Refusing to overwrite directory in remote target"
                        .to_string(),
                )
                .as_error());
            }
        }
        Err(SftpError::Status(status))
            if status.status_code == StatusCode::NoSuchFile => {}
        Err(e) => {
            return Err(ErrorKind::OtherError(format!(
                "Failed inspecting remote target via SFTP: {e}"
            ))
            .as_error());
        }
    }

    let tmp_path =
        format!("{canonical_dir}/.axolotl-content-{}.tmp", Uuid::new_v4());
    let mut remote_file = sftp
        .open_with_flags(
            &tmp_path,
            OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
        )
        .await
        .map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed opening remote staging file via SFTP: {e}"
            ))
            .as_error()
        })?;

    let mut local_file = tokio::fs::File::open(local_path)
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;

    let mut buf = vec![0_u8; 64 * 1024];
    let mut uploaded: u64 = 0;
    let mut last_emit = Instant::now();
    loop {
        let n = local_file
            .read(&mut buf)
            .await
            .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
        if n == 0 {
            break;
        }
        if let Err(e) = remote_file.write_all(&buf[..n]).await {
            let _ = remote_file.shutdown().await;
            drop(remote_file);
            let _ = sftp.remove_file(&tmp_path).await;
            return Err(ErrorKind::OtherError(format!(
                "Failed uploading content via SFTP: {e}"
            ))
            .as_error());
        }
        uploaded += n as u64;
        if last_emit.elapsed() >= Duration::from_millis(200)
            || uploaded >= total_bytes
        {
            on_progress(uploaded, total_bytes);
            last_emit = Instant::now();
        }
    }
    if let Err(e) = remote_file.shutdown().await {
        drop(remote_file);
        let _ = sftp.remove_file(&tmp_path).await;
        return Err(ErrorKind::OtherError(format!(
            "Failed finalizing SFTP upload: {e}"
        ))
        .as_error());
    }
    drop(remote_file);

    let quoted_raw_dir = shell_quote(raw_dir)?;
    let quoted_dir = shell_quote(canonical_dir)?;
    let quoted_tmp = shell_quote(&tmp_path)?;
    let quoted_target = shell_quote(&target_path)?;
    let commit_cmd = format!(
        "if [ -L {quoted_raw_dir} ] || [ -L {quoted_dir} ] || [ -L {quoted_target} ]; then rm -f -- {quoted_tmp}; echo 'SYMLINK_REJECTED' >&2; exit 41; fi; if [ -d {quoted_target} ]; then rm -f -- {quoted_tmp}; echo 'TARGET_IS_DIR' >&2; exit 42; fi; mv -f -- {quoted_tmp} {quoted_target}"
    );
    let commit_out = session
        .commit_upload(sftp, &commit_cmd, Duration::from_secs(20), &tmp_path)
        .await?;
    if commit_out.exit_code != 0 {
        if commit_out.exit_code == 41
            || commit_out.stderr.contains("SYMLINK_REJECTED")
        {
            return Err(ErrorKind::InputError(
                "Refusing to overwrite symbolic link in remote directory"
                    .to_string(),
            )
            .as_error());
        }
        if commit_out.exit_code == 42
            || commit_out.stderr.contains("TARGET_IS_DIR")
        {
            return Err(ErrorKind::InputError(
                "Refusing to overwrite directory in remote target".to_string(),
            )
            .as_error());
        }
        return Err(ErrorKind::OtherError(format!(
            "Failed committing uploaded file (exit {}): {}",
            commit_out.exit_code,
            commit_out.stderr.trim()
        ))
        .as_error());
    }

    Ok((target_path, total_bytes))
}

/// Normalizes a ZIP entry path into a safe relative path, rejecting absolute
/// paths, drive letters, `..`, and NUL bytes (Zip Slip defense).
fn sanitize_zip_entry_path(raw: &str) -> Option<PathBuf> {
    if raw.contains('\0') {
        return None;
    }
    let normalized = raw.replace('\\', "/");
    let path = Path::new(&normalized);
    if path.is_absolute() {
        return None;
    }
    let mut safe = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => safe.push(part),
            Component::CurDir => {}
            Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => {
                return None;
            }
        }
    }
    Some(safe)
}

/// Finds the shortest ancestor prefix containing `level.dat` (ignoring
/// `__MACOSX/`). Returns `Some(prefix)` where `prefix` is empty when
/// `level.dat` lives at the archive root.
fn find_world_root_prefix(
    entries: &[(usize, PathBuf, bool)],
) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = entries
        .iter()
        .filter(|(_, _, is_dir)| !*is_dir)
        .filter_map(|(_, path, _)| {
            if path.file_name().and_then(|n| n.to_str()) == Some("level.dat") {
                Some(path.parent().map(Path::to_path_buf).unwrap_or_default())
            } else {
                None
            }
        })
        .collect();
    candidates.sort_by(|a, b| {
        a.components()
            .count()
            .cmp(&b.components().count())
            .then_with(|| a.cmp(b))
    });
    candidates.into_iter().next()
}

/// Validates a downloaded Minecraft world ZIP archive and repacks its
/// normalized world root (`level.dat` at top level) into a clean `.tar.gz`
/// file using async I/O without `std::fs` or `spawn_blocking`.
async fn repack_world_zip_to_tar_gz(
    zip_path: &Path,
    tar_gz_path: &Path,
) -> Result<u64> {
    // Verify ZIP magic bytes first.
    {
        let mut f = tokio::fs::File::open(zip_path)
            .await
            .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
        let mut magic = [0_u8; 4];
        f.read_exact(&mut magic).await.map_err(|_| {
            ErrorKind::InputError(
                "Downloaded world archive is not a valid ZIP file".to_string(),
            )
            .as_error()
        })?;
        if magic != [0x50, 0x4B, 0x03, 0x04] {
            return Err(ErrorKind::InputError(
                "Downloaded world archive is not a valid ZIP file".to_string(),
            )
            .as_error());
        }
    }

    let archive = ZipFileReader::new(zip_path).await.map_err(|e| {
        ErrorKind::InputError(format!("Invalid world ZIP archive: {e}"))
            .as_error()
    })?;

    let raw_entries = archive.file().entries();
    if raw_entries.len() > MAX_WORLD_ENTRIES {
        return Err(ErrorKind::InputError(format!(
            "World archive contains too many entries (limit {MAX_WORLD_ENTRIES})"
        ))
        .as_error());
    }

    let mut parsed_entries: Vec<(usize, PathBuf, bool)> =
        Vec::with_capacity(raw_entries.len());
    let mut declared_total: u64 = 0;

    for (index, entry) in raw_entries.iter().enumerate() {
        let raw_name = entry.filename().as_str().map_err(|e| {
            ErrorKind::InputError(format!("Unreadable ZIP entry name: {e}"))
                .as_error()
        })?;
        if raw_name.starts_with("__MACOSX/") || raw_name == "__MACOSX" {
            continue;
        }
        if let Some(perms) = entry.unix_permissions()
            && (perms & 0o170000) == 0o120000
        {
            return Err(ErrorKind::InputError(format!(
                "World archive contains a forbidden symbolic link entry: {raw_name}"
            ))
            .as_error());
        }
        let is_dir = entry.dir().unwrap_or(false)
            || raw_name.replace('\\', "/").ends_with('/');
        let safe_path = sanitize_zip_entry_path(raw_name).ok_or_else(|| {
            ErrorKind::InputError(format!(
                "World archive contains an unsafe path: {raw_name}"
            ))
            .as_error()
        })?;
        if safe_path.as_os_str().is_empty() {
            continue;
        }
        if !is_dir {
            declared_total =
                declared_total.saturating_add(entry.uncompressed_size());
            if declared_total > MAX_WORLD_UNCOMPRESSED_BYTES {
                return Err(ErrorKind::InputError(
                    "World archive exceeds maximum uncompressed size (2 GiB)"
                        .to_string(),
                )
                .as_error());
            }
        }
        parsed_entries.push((index, safe_path, is_dir));
    }

    let Some(root_prefix) = find_world_root_prefix(&parsed_entries) else {
        return Err(ErrorKind::InputError(
            "World archive does not contain a level.dat file".to_string(),
        )
        .as_error());
    };

    let mut out_file = tokio::fs::File::create(tar_gz_path)
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;

    let mut tar_builder = tar::Builder::new(GzEncoder::new(
        Vec::<u8>::with_capacity(256 * 1024),
        Compression::fast(),
    ));

    let mut actual_total: u64 = 0;
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();

    for (index, safe_path, is_dir) in &parsed_entries {
        if *is_dir {
            continue;
        }
        let relative = if root_prefix.as_os_str().is_empty() {
            safe_path.clone()
        } else {
            let Ok(stripped) = safe_path.strip_prefix(&root_prefix) else {
                continue;
            };
            stripped.to_path_buf()
        };
        if relative.as_os_str().is_empty()
            || !seen_paths.insert(relative.clone())
        {
            continue;
        }

        let entry_meta = &raw_entries[*index];
        let remaining_budget =
            MAX_WORLD_UNCOMPRESSED_BYTES.saturating_sub(actual_total);
        let mut reader =
            archive.reader_with_entry(*index).await.map_err(|e| {
                ErrorKind::InputError(format!(
                    "Failed reading world ZIP entry: {e}"
                ))
                .as_error()
            })?;
        let mut bytes = Vec::with_capacity(
            (entry_meta.uncompressed_size() as usize).min(4 * 1024 * 1024),
        );
        FuturesAsyncReadExt::read_to_end(
            &mut FuturesAsyncReadExt::take(&mut reader, remaining_budget + 1),
            &mut bytes,
        )
        .await
        .map_err(|e| {
            ErrorKind::InputError(format!(
                "Failed decompressing world ZIP entry: {e}"
            ))
            .as_error()
        })?;

        actual_total = actual_total.saturating_add(bytes.len() as u64);
        if actual_total > MAX_WORLD_UNCOMPRESSED_BYTES {
            return Err(ErrorKind::InputError(
                "World archive exceeds maximum uncompressed size (2 GiB)"
                    .to_string(),
            )
            .as_error());
        }

        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar_builder
            .append_data(&mut header, &relative, bytes.as_slice())
            .map_err(|e| {
                ErrorKind::OtherError(format!(
                    "Failed packing world archive: {e}"
                ))
                .as_error()
            })?;

        let compressed_buf = tar_builder.get_mut().get_mut();
        if compressed_buf.len() >= 256 * 1024 {
            out_file
                .write_all(compressed_buf)
                .await
                .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
            compressed_buf.clear();
        }
    }

    let encoder = tar_builder.into_inner().map_err(|e| {
        ErrorKind::OtherError(format!("Failed finalizing world tar: {e}"))
            .as_error()
    })?;
    let tail = encoder.finish().map_err(|e| {
        ErrorKind::OtherError(format!("Failed finalizing world gzip: {e}"))
            .as_error()
    })?;
    if !tail.is_empty() {
        out_file
            .write_all(&tail)
            .await
            .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    }
    out_file
        .shutdown()
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;

    let packed_meta = tokio::fs::metadata(tar_gz_path)
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    Ok(packed_meta.len())
}

async fn resolve_remote_level_name(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
) -> Result<String> {
    let props = read_instance_properties(data, node, instance).await?;
    if props.exists
        && let Some(raw) = parse_level_name_from_properties(&props.content)
    {
        return validate_level_name(&raw);
    }
    Ok("world".to_string())
}

/// Downloads a community mod, datapack, or world via Axolotl's unified
/// multi-connection download engine and installs it safely onto the remote VPS.
pub(crate) async fn install_community_content(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    req: &VpsContentInstallRequest,
) -> Result<VpsContentInstallResult> {
    let parsed_url = validate_https_url(&req.download_url)?;
    let safe_file_name = validate_content_filename(req.kind, &req.file_name)?;
    let sha1 = validate_hex_hash(req.sha1.as_deref(), 40, "SHA-1")?;
    let sha256 = validate_hex_hash(req.sha256.as_deref(), 64, "SHA-256")?;
    let sha512 = validate_hex_hash(req.sha512.as_deref(), 128, "SHA-512")?;

    let emit =
        |stage: &str, downloaded_bytes: u64, total_bytes: Option<u64>| {
            emit_content_progress(&VpsContentInstallProgressEvent {
                instance_id: instance.id.clone(),
                kind: req.kind,
                file_name: safe_file_name.clone(),
                stage: stage.to_string(),
                downloaded_bytes,
                total_bytes,
            });
        };

    let state = State::get().await?;
    let staging_root = state.directories.caches_dir().join("vps-staging");
    crate::util::io::create_dir_all(&staging_root).await?;
    let local_download =
        staging_root.join(format!("{}-{safe_file_name}", Uuid::new_v4()));
    let local_world_tar =
        staging_root.join(format!("{}-world.tar.gz", Uuid::new_v4()));

    let result = async {
        emit("downloading", 0, req.size_bytes);

        let integrity = Integrity {
            size: req.size_bytes,
            sha1,
            sha256,
            sha512,
            md5: None,
            content: if req.kind == VpsContentKind::Mod {
                ContentValidation::Jar
            } else {
                ContentValidation::None
            },
        };
        let mut download_request = DownloadRequest::new(
            parsed_url.as_str(),
            classify_resource(&parsed_url),
        )
        .with_large_file_download_policy();
        if !integrity.is_empty() {
            download_request = download_request.with_integrity(integrity);
        }

        download_to_path(
            download_request,
            &local_download,
            &state.download_semaphore,
            None,
        )
        .await?;

        let dl_meta = tokio::fs::metadata(&local_download)
            .await
            .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
        let max_bytes = if req.kind == VpsContentKind::World {
            MAX_WORLD_ZIP_BYTES
        } else {
            MAX_MOD_OR_DATAPACK_BYTES
        };
        if !dl_meta.is_file() || dl_meta.len() > max_bytes {
            return Err(ErrorKind::InputError(
                "Downloaded content file exceeds allowed size limit"
                    .to_string(),
            )
            .as_error());
        }

        emit("downloading", dl_meta.len(), Some(dl_meta.len()));

        let session = get_or_connect_session(data, node).await?;
        match req.kind {
            VpsContentKind::Mod => {
                let sftp = session.open_sftp().await?;
                let (raw_dir, canonical_dir) =
                    ensure_and_canonicalize_subdir(&sftp, instance, &["mods"])
                        .await?;
                emit("uploading", 0, Some(dl_meta.len()));
                let (remote_path, size_bytes) = stream_upload_and_commit_file(
                    &session,
                    sftp,
                    &local_download,
                    &raw_dir,
                    &canonical_dir,
                    &safe_file_name,
                    |up, total| emit("uploading", up, Some(total)),
                )
                .await?;
                emit("done", size_bytes, Some(size_bytes));
                Ok(VpsContentInstallResult {
                    kind: VpsContentKind::Mod,
                    file_name: safe_file_name.clone(),
                    remote_path,
                    size_bytes,
                    world_name: None,
                    activated_world: false,
                })
            }
            VpsContentKind::Datapack => {
                let level_name =
                    resolve_remote_level_name(data, node, instance).await?;
                let sftp = session.open_sftp().await?;
                let (raw_dir, canonical_dir) = ensure_and_canonicalize_subdir(
                    &sftp,
                    instance,
                    &[level_name.as_str(), "datapacks"],
                )
                .await?;
                emit("uploading", 0, Some(dl_meta.len()));
                let (remote_path, size_bytes) = stream_upload_and_commit_file(
                    &session,
                    sftp,
                    &local_download,
                    &raw_dir,
                    &canonical_dir,
                    &safe_file_name,
                    |up, total| emit("uploading", up, Some(total)),
                )
                .await?;
                emit("done", size_bytes, Some(size_bytes));
                Ok(VpsContentInstallResult {
                    kind: VpsContentKind::Datapack,
                    file_name: safe_file_name.clone(),
                    remote_path,
                    size_bytes,
                    world_name: Some(level_name),
                    activated_world: false,
                })
            }
            VpsContentKind::World => {
                emit("preparing", 0, Some(dl_meta.len()));
                let packed_size = repack_world_zip_to_tar_gz(
                    &local_download,
                    &local_world_tar,
                )
                .await?;

                let sftp = session.open_sftp().await?;
                let canonical_work_dir =
                    verify_registered_work_dir(&sftp, instance).await?;

                let stage_name =
                    format!(".axolotl-world-stage-{}.tar.gz", Uuid::new_v4());
                let stage_remote_path =
                    format!("{canonical_work_dir}/{stage_name}");

                emit("uploading", 0, Some(packed_size));
                let mut remote_stage = sftp
                    .open_with_flags(
                        &stage_remote_path,
                        OpenFlags::CREATE
                            | OpenFlags::EXCLUDE
                            | OpenFlags::WRITE,
                    )
                    .await
                    .map_err(|e| {
                        ErrorKind::OtherError(format!(
                            "Failed opening remote world staging archive: {e}"
                        ))
                        .as_error()
                    })?;
                let mut local_tar =
                    tokio::fs::File::open(&local_world_tar).await.map_err(
                        |e| ErrorKind::OtherError(e.to_string()).as_error(),
                    )?;
                let mut buf = vec![0_u8; 64 * 1024];
                let mut uploaded: u64 = 0;
                let mut last_emit = Instant::now();
                loop {
                    let n = local_tar.read(&mut buf).await.map_err(|e| {
                        ErrorKind::OtherError(e.to_string()).as_error()
                    })?;
                    if n == 0 {
                        break;
                    }
                    if let Err(e) = remote_stage.write_all(&buf[..n]).await {
                        let _ = remote_stage.shutdown().await;
                        drop(remote_stage);
                        let _ = sftp.remove_file(&stage_remote_path).await;
                        return Err(ErrorKind::OtherError(format!(
                            "Failed uploading world archive via SFTP: {e}"
                        ))
                        .as_error());
                    }
                    uploaded += n as u64;
                    if last_emit.elapsed() >= Duration::from_millis(200)
                        || uploaded >= packed_size
                    {
                        emit("uploading", uploaded, Some(packed_size));
                        last_emit = Instant::now();
                    }
                }
                if let Err(e) = remote_stage.shutdown().await {
                    drop(remote_stage);
                    let _ = sftp.remove_file(&stage_remote_path).await;
                    return Err(ErrorKind::OtherError(format!(
                        "Failed finalizing world upload: {e}"
                    ))
                    .as_error());
                }
                drop(remote_stage);
                drop(sftp);

                emit("extracting", 0, None);
                let world_base = sanitize_world_dir_base(
                    req.title.as_deref(),
                    &safe_file_name,
                );
                let tmp_world_name =
                    format!(".axolotl-world-tmp-{}", Uuid::new_v4());
                let quoted_work = shell_quote(&canonical_work_dir)?;
                let quoted_stage = shell_quote(&stage_remote_path)?;
                let quoted_base = shell_quote(&world_base)?;
                let quoted_tmp_world = shell_quote(&tmp_world_name)?;

                let extract_script = format!(
                    r#"
set -e
WORK={quoted_work}
STAGE={quoted_stage}
BASE={quoted_base}
TMP_DIR="$WORK"/{quoted_tmp_world}
cleanup() {{
    rm -f -- "$STAGE"
    rm -rf -- "$TMP_DIR"
}}
trap cleanup 0
if [ -L "$WORK" ] || [ ! -d "$WORK" ]; then
    echo "INVALID_WORK_DIR" >&2
    exit 41
fi
if tar -tzf "$STAGE" | grep -Eq '(^/|^\.\./|/\.\./|/\.\.$)'; then
    echo "UNSAFE_ARCHIVE_ENTRY" >&2
    exit 42
fi
rm -rf -- "$TMP_DIR"
mkdir -p -- "$TMP_DIR"
if ! tar -xzf "$STAGE" -C "$TMP_DIR"; then
    exit 44
fi
if [ ! -f "$TMP_DIR/level.dat" ]; then
    echo "MISSING_LEVEL_DAT" >&2
    exit 45
fi
# Atomically claim a fresh destination directory via mkdir so concurrent
# installs never nest one world inside another (#12).
TARGET_NAME="$BASE"
N=2
CLAIMED=""
while [ "$N" -le 1001 ]; do
    if mkdir -- "$WORK/$TARGET_NAME" 2>/dev/null; then
        CLAIMED="$WORK/$TARGET_NAME"
        break
    fi
    TARGET_NAME="${{BASE}}-${{N}}"
    N=$((N + 1))
done
if [ -z "$CLAIMED" ]; then
    echo "NO_AVAILABLE_WORLD_NAME" >&2
    exit 43
fi
if ! find "$TMP_DIR" -mindepth 1 -maxdepth 1 -exec sh -c '
    dest=$1
    shift
    mv -- "$@" "$dest/"
' sh "$CLAIMED" {{}} +; then
    rm -rf -- "$CLAIMED"
    echo "WORLD_PUBLISH_FAILED" >&2
    exit 46
fi
if [ ! -f "$CLAIMED/level.dat" ]; then
    rm -rf -- "$CLAIMED"
    echo "MISSING_LEVEL_DAT_AFTER_PUBLISH" >&2
    exit 47
fi
printf 'AXL_WORLD_NAME=%s\n' "$TARGET_NAME"
"#
                );

                let out = session
                    .exec_bounded(&extract_script, WORLD_EXTRACT_TIMEOUT)
                    .await?;
                if out.exit_code != 0 {
                    return Err(ErrorKind::OtherError(format!(
                        "Failed extracting world on VPS (exit {}): {}",
                        out.exit_code,
                        out.stderr.trim()
                    ))
                    .as_error());
                }

                let chosen_world = out
                    .stdout
                    .lines()
                    .find_map(|line| {
                        line.trim().strip_prefix("AXL_WORLD_NAME=")
                    })
                    .ok_or_else(|| {
                        ErrorKind::OtherError(
                            "Could not determine installed world directory name"
                                .to_string(),
                        )
                        .as_error()
                    })?;
                let chosen_world = validate_level_name(chosen_world)?;

                // Publication is complete. Retrying the install would duplicate the save.
                let activated = if req.activate_world {
                    match activate_world(data, node, instance, &chosen_world)
                        .await
                    {
                        Ok(_) => true,
                        Err(error) => {
                            tracing::warn!(
                                %error,
                                instance_id = %instance.id,
                                world = %chosen_world,
                                "World installed but activation failed"
                            );
                            false
                        }
                    }
                } else {
                    false
                };

                emit("done", packed_size, Some(packed_size));
                Ok(VpsContentInstallResult {
                    kind: VpsContentKind::World,
                    file_name: safe_file_name.clone(),
                    remote_path: format!("{canonical_work_dir}/{chosen_world}"),
                    size_bytes: packed_size,
                    world_name: Some(chosen_world),
                    activated_world: activated,
                })
            }
        }
    }
    .await;

    let _ = tokio::fs::remove_file(&local_download).await;
    let _ = tokio::fs::remove_file(&local_world_tar).await;
    if result.is_err() {
        emit("failed", 0, None);
    }

    if let Ok(ref installed) = result {
        tracing::info!(
            target: "theseus::vps::content",
            instance_id = %instance.id,
            kind = ?installed.kind,
            file_name = %installed.file_name,
            remote_path = %installed.remote_path,
            activated_world = installed.activated_world,
            "Installed community content onto remote VPS"
        );
    }

    result
}

// =========================================================================
// Instance Resource Management: Datapacks, Worlds & Confined SFTP File View
// =========================================================================

fn validate_datapack_filename(name: &str) -> Result<String> {
    if name != name.trim()
        || name.is_empty()
        || name.len() > 255
        || name.starts_with('.')
        || name.starts_with('-')
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.chars().any(|c| c.is_control())
    {
        return Err(ErrorKind::InputError(
            "Invalid datapack filename".to_string(),
        )
        .as_error());
    }
    let lower = name.to_ascii_lowercase();
    if !lower.ends_with(".zip") && !lower.ends_with(".zip.disabled") {
        return Err(ErrorKind::InputError(
            "Only .zip and .zip.disabled datapack files are permitted"
                .to_string(),
        )
        .as_error());
    }
    Ok(name.to_string())
}

/// Validates and splits a relative path strictly inside `<work_dir>` while
/// preserving exact filename characters (never silently trimming trailing spaces
/// onto a different file — #03). Empty / `"/"` resolves to the instance root.
fn parse_confined_relative_segments(raw: &str) -> Result<Vec<String>> {
    if raw.is_empty() || raw == "/" {
        return Ok(Vec::new());
    }
    if raw.contains('\\') || raw.chars().any(|c| c.is_control()) {
        return Err(ErrorKind::InputError(
            "Remote file path contains invalid characters".to_string(),
        )
        .as_error());
    }
    let stripped = raw.trim_start_matches('/').trim_end_matches('/');
    if stripped.is_empty() {
        return Ok(Vec::new());
    }
    let mut segments = Vec::new();
    for part in stripped.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(ErrorKind::InputError(
                "Remote file path must not contain path traversal segments"
                    .to_string(),
            )
            .as_error());
        }
        segments.push(part.to_string());
    }
    Ok(segments)
}

/// Resolves an existing directory strictly within canonical `<work_dir>`
/// without following any symlink along the chain (#01).
async fn resolve_existing_confined_dir(
    sftp: &russh_sftp::client::SftpSession,
    instance: &VpsInstance,
    segments: &[String],
) -> Result<(String, String)> {
    let canonical_work = verify_registered_work_dir(sftp, instance).await?;

    let mut current = canonical_work.clone();
    for seg in segments {
        current = format!("{current}/{seg}");
        let meta = sftp.symlink_metadata(&current).await.map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed inspecting remote directory '{seg}': {e}"
            ))
            .as_error()
        })?;
        if is_symlink_meta(&meta) {
            return Err(ErrorKind::InputError(format!(
                "Refusing to traverse symbolic link '{seg}'"
            ))
            .as_error());
        }
        if !meta.is_dir() {
            return Err(ErrorKind::InputError(format!(
                "Remote path '{seg}' is not a directory"
            ))
            .as_error());
        }
    }

    let canonical_target = sftp
        .canonicalize(&current)
        .await
        .map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed canonicalizing remote directory: {e}"
            ))
            .as_error()
        })?
        .trim_end_matches('/')
        .to_string();

    if canonical_target != current {
        return Err(ErrorKind::InputError(
            "Remote directory resolves outside instance work directory"
                .to_string(),
        )
        .as_error());
    }

    Ok((canonical_work, canonical_target))
}

/// Resolves a non-root target path `(parent_dir, target_path, leaf_name)`
/// strictly within canonical `<work_dir>`, verifying every parent component is
/// a real directory (no symlinks).
async fn resolve_confined_target(
    sftp: &russh_sftp::client::SftpSession,
    instance: &VpsInstance,
    relative_path: &str,
) -> Result<(String, String, String)> {
    let segments = parse_confined_relative_segments(relative_path)?;
    let (leaf, parent_segments) = segments.split_last().ok_or_else(|| {
        ErrorKind::InputError(
            "Operation cannot target the instance root directory".to_string(),
        )
        .as_error()
    })?;
    let (_, parent_dir) =
        resolve_existing_confined_dir(sftp, instance, parent_segments).await?;
    let target_path = format!("{parent_dir}/{leaf}");
    Ok((parent_dir, target_path, leaf.clone()))
}

pub(crate) async fn list_datapacks(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
) -> Result<Vec<VpsModEntry>> {
    let level_name = resolve_remote_level_name(data, node, instance).await?;
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (_, dp_dir) = ensure_and_canonicalize_subdir(
        &sftp,
        instance,
        &[level_name.as_str(), "datapacks"],
    )
    .await?;

    let entries = sftp.read_dir(&dp_dir).await.map_err(|e| {
        ErrorKind::OtherError(format!(
            "Failed to list remote datapacks directory: {e}"
        ))
        .as_error()
    })?;

    let mut items = Vec::new();
    for entry in entries {
        let name = entry.file_name();
        if validate_datapack_filename(&name).is_err() {
            continue;
        }
        let meta = entry.metadata();
        if meta.is_dir() {
            continue;
        }
        let enabled = name.to_ascii_lowercase().ends_with(".zip");
        items.push(VpsModEntry {
            filename: name,
            enabled,
            size_bytes: meta.size.unwrap_or(0),
            modified_at: meta.mtime.map(i64::from),
        });
    }

    items.sort_by(|a, b| {
        b.enabled.cmp(&a.enabled).then_with(|| {
            a.filename.to_lowercase().cmp(&b.filename.to_lowercase())
        })
    });
    Ok(items)
}

pub(crate) async fn toggle_datapack(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    filename: &str,
    enable: bool,
) -> Result<VpsModEntry> {
    let safe_name = validate_datapack_filename(filename)?;
    let target_name = if enable {
        strip_disabled_suffix_ci(&safe_name).to_string()
    } else if safe_name.to_ascii_lowercase().ends_with(".disabled") {
        safe_name.clone()
    } else {
        format!("{safe_name}.disabled")
    };
    validate_datapack_filename(&target_name)?;

    let level_name = resolve_remote_level_name(data, node, instance).await?;
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (_, dp_dir) = ensure_and_canonicalize_subdir(
        &sftp,
        instance,
        &[level_name.as_str(), "datapacks"],
    )
    .await?;

    let old_path = format!("{dp_dir}/{safe_name}");
    let new_path = format!("{dp_dir}/{target_name}");
    if old_path != new_path {
        sftp.rename(&old_path, &new_path).await.map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed to rename datapack via SFTP: {e}"
            ))
            .as_error()
        })?;
    }

    let meta = sftp.metadata(&new_path).await.ok();
    Ok(VpsModEntry {
        filename: target_name,
        enabled: enable,
        size_bytes: meta.as_ref().and_then(|m| m.size).unwrap_or(0),
        modified_at: meta.and_then(|m| m.mtime).map(i64::from),
    })
}

pub(crate) async fn upload_datapacks(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    local_paths: &[String],
) -> Result<Vec<VpsModEntry>> {
    if local_paths.is_empty() {
        return Ok(Vec::new());
    }
    let level_name = resolve_remote_level_name(data, node, instance).await?;
    let session = get_or_connect_session(data, node).await?;
    let mut uploaded = Vec::with_capacity(local_paths.len());
    for raw_path in local_paths {
        let sftp = session.open_sftp().await?;
        let (raw_dir, canonical_dir) = ensure_and_canonicalize_subdir(
            &sftp,
            instance,
            &[level_name.as_str(), "datapacks"],
        )
        .await?;
        let local = Path::new(raw_path);
        let file_name =
            local.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
                ErrorKind::InputError(
                    "Invalid local datapack file path".to_string(),
                )
                .as_error()
            })?;
        let safe_name = validate_datapack_filename(file_name)?;
        let meta = tokio::fs::metadata(local).await.map_err(|e| {
            ErrorKind::InputError(format!(
                "Cannot read local datapack file: {e}"
            ))
            .as_error()
        })?;
        if !meta.is_file() || meta.len() > MAX_MOD_OR_DATAPACK_BYTES {
            return Err(ErrorKind::InputError(
                "Datapack file must be a regular file under 512 MiB"
                    .to_string(),
            )
            .as_error());
        }
        let (_, size_bytes) = stream_upload_and_commit_file(
            &session,
            sftp,
            local,
            &raw_dir,
            &canonical_dir,
            &safe_name,
            |_, _| {},
        )
        .await?;
        uploaded.push(VpsModEntry {
            enabled: safe_name.to_ascii_lowercase().ends_with(".zip"),
            filename: safe_name,
            size_bytes,
            modified_at: None,
        });
    }
    Ok(uploaded)
}

pub(crate) async fn delete_datapack(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    filename: &str,
) -> Result<()> {
    let safe_name = validate_datapack_filename(filename)?;
    let level_name = resolve_remote_level_name(data, node, instance).await?;
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (_, dp_dir) = ensure_and_canonicalize_subdir(
        &sftp,
        instance,
        &[level_name.as_str(), "datapacks"],
    )
    .await?;
    let target = format!("{dp_dir}/{safe_name}");
    sftp.remove_file(&target).await.map_err(|e| {
        ErrorKind::OtherError(format!(
            "Failed deleting remote datapack via SFTP: {e}"
        ))
        .as_error()
    })?;
    Ok(())
}

pub(crate) async fn list_worlds(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
) -> Result<Vec<VpsWorldEntry>> {
    let active_level = resolve_remote_level_name(data, node, instance).await?;
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (_, work_dir) =
        resolve_existing_confined_dir(&sftp, instance, &[]).await?;

    let entries = sftp.read_dir(&work_dir).await.map_err(|e| {
        ErrorKind::OtherError(format!(
            "Failed listing remote instance directory: {e}"
        ))
        .as_error()
    })?;

    let mut worlds = Vec::new();
    for entry in entries {
        let name = entry.file_name();
        if name.starts_with('.') || validate_level_name(&name).is_err() {
            continue;
        }
        let meta = entry.metadata();
        if !meta.is_dir() || is_symlink_meta(&meta) {
            continue;
        }
        let world_path = format!("{work_dir}/{name}");
        let level_dat = format!("{world_path}/level.dat");
        let has_level_dat = sftp
            .symlink_metadata(&level_dat)
            .await
            .is_ok_and(|m| is_regular_file_meta(&m) && !is_symlink_meta(&m));
        if !has_level_dat {
            continue;
        }
        let dp_dir = format!("{world_path}/datapacks");
        let datapack_count = match sftp.read_dir(&dp_dir).await {
            Ok(dp_entries) => dp_entries
                .into_iter()
                .filter(|e| {
                    !e.metadata().is_dir()
                        && validate_datapack_filename(&e.file_name()).is_ok()
                })
                .count(),
            Err(_) => 0,
        };
        worlds.push(VpsWorldEntry {
            active: name == active_level,
            name,
            datapack_count,
            modified_at: meta.mtime.map(i64::from),
        });
    }

    worlds.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(worlds)
}

pub(crate) async fn activate_world(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    world_name: &str,
) -> Result<VpsInstance> {
    let safe_world = validate_level_name(world_name)?;
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (_, world_dir) = resolve_existing_confined_dir(
        &sftp,
        instance,
        std::slice::from_ref(&safe_world),
    )
    .await?;

    let level_dat = format!("{world_dir}/level.dat");
    let has_level_dat = sftp
        .symlink_metadata(&level_dat)
        .await
        .is_ok_and(|m| is_regular_file_meta(&m) && !is_symlink_meta(&m));
    if !has_level_dat {
        return Err(ErrorKind::InputError(format!(
            "Directory '{safe_world}' does not contain a level.dat file"
        ))
        .as_error());
    }

    drop(sftp);
    let props = read_instance_properties(data, node, instance).await?;
    let updated_props =
        update_level_name_in_properties(&props.content, &safe_world);
    write_instance_properties(data, node, instance, &updated_props).await
}

pub(crate) async fn delete_world(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    world_name: &str,
) -> Result<()> {
    let safe_world = validate_level_name(world_name)?;
    {
        let session = get_or_connect_session(data, node).await?;
        let sftp = session.open_sftp().await?;
        let canonical_work_dir =
            verify_registered_work_dir(&sftp, instance).await?;
        let world_dir = format!("{canonical_work_dir}/{safe_world}");
        let meta = sftp.symlink_metadata(&world_dir).await.map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed inspecting world directory '{safe_world}': {e}"
            ))
            .as_error()
        })?;
        if is_symlink_meta(&meta) || !meta.is_dir() {
            return Err(ErrorKind::InputError(format!(
                "'{safe_world}' is not a valid world directory"
            ))
            .as_error());
        }
        let has_level_dat = sftp
            .symlink_metadata(&format!("{world_dir}/level.dat"))
            .await
            .is_ok_and(|m| is_regular_file_meta(&m) && !is_symlink_meta(&m));
        if !has_level_dat {
            return Err(ErrorKind::InputError(format!(
                "Directory '{safe_world}' does not contain a level.dat file"
            ))
            .as_error());
        }
    }
    delete_target(data, node, instance, &safe_world, DeleteMode::World).await
}

pub(crate) async fn list_instance_files(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    relative_path: &str,
) -> Result<Vec<VpsFileEntry>> {
    let segments = parse_confined_relative_segments(relative_path)?;
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (_, target_dir) =
        resolve_existing_confined_dir(&sftp, instance, &segments).await?;

    let prefix = segments.join("/");
    let entries = sftp.read_dir(&target_dir).await.map_err(|e| {
        ErrorKind::OtherError(format!(
            "Failed listing remote directory via SFTP: {e}"
        ))
        .as_error()
    })?;

    let mut out = Vec::new();
    for entry in entries {
        let name = entry.file_name();
        if name == "."
            || name == ".."
            || name.starts_with(".axolotl-")
            || name == "stdin.pipe"
        {
            continue;
        }
        let meta = entry.metadata();
        if is_symlink_meta(&meta) {
            continue;
        }
        let is_dir = meta.is_dir();
        let entry_path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        out.push(VpsFileEntry {
            name,
            entry_type: if is_dir {
                VpsFileEntryType::Directory
            } else {
                VpsFileEntryType::File
            },
            path: entry_path,
            size_bytes: if is_dir { None } else { meta.size },
            modified_at: meta.mtime.map(i64::from),
        });
    }

    out.sort_by(|a, b| {
        let a_dir = a.entry_type == VpsFileEntryType::Directory;
        let b_dir = b.entry_type == VpsFileEntryType::Directory;
        b_dir
            .cmp(&a_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

pub(crate) async fn read_instance_text_file(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    relative_path: &str,
) -> Result<String> {
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (_, target_path, _) =
        resolve_confined_target(&sftp, instance, relative_path).await?;

    let meta = sftp.symlink_metadata(&target_path).await.map_err(|e| {
        ErrorKind::OtherError(format!("Failed inspecting remote file: {e}"))
            .as_error()
    })?;
    if is_symlink_meta(&meta) || !is_regular_file_meta(&meta) {
        return Err(ErrorKind::InputError(
            "Target must be a regular non-symlink file".to_string(),
        )
        .as_error());
    }
    let size = meta.size.unwrap_or(0);
    if size > MAX_TEXT_FILE_BYTES {
        return Err(ErrorKind::InputError(
            "Remote file exceeds 2 MiB text editor limit".to_string(),
        )
        .as_error());
    }

    let file = sftp
        .open(&target_path)
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    let mut buf = Vec::with_capacity((size as usize).min(2 * 1024 * 1024));
    file.take(MAX_TEXT_FILE_BYTES + 1)
        .read_to_end(&mut buf)
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    if buf.len() as u64 > MAX_TEXT_FILE_BYTES {
        return Err(ErrorKind::InputError(
            "Remote file exceeds 2 MiB text editor limit".to_string(),
        )
        .as_error());
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

pub(crate) async fn write_instance_text_file(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    relative_path: &str,
    content: &str,
) -> Result<()> {
    if content.len() as u64 > MAX_TEXT_FILE_BYTES {
        return Err(ErrorKind::InputError(
            "Text content exceeds 2 MiB limit".to_string(),
        )
        .as_error());
    }
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (parent_dir, target_path, _) =
        resolve_confined_target(&sftp, instance, relative_path).await?;

    match sftp.symlink_metadata(&target_path).await {
        Ok(meta) => {
            if is_symlink_meta(&meta) || meta.is_dir() {
                return Err(ErrorKind::InputError(
                    "Refusing to overwrite symbolic link or directory"
                        .to_string(),
                )
                .as_error());
            }
        }
        Err(SftpError::Status(status))
            if status.status_code == StatusCode::NoSuchFile => {}
        Err(e) => {
            return Err(ErrorKind::OtherError(format!(
                "Failed inspecting remote file before write: {e}"
            ))
            .as_error());
        }
    }

    let tmp_path = format!("{parent_dir}/.axolotl-edit-{}.tmp", Uuid::new_v4());
    let mut remote_file = sftp
        .open_with_flags(
            &tmp_path,
            OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
        )
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    if let Err(e) = remote_file.write_all(content.as_bytes()).await {
        drop(remote_file);
        let _ = sftp.remove_file(&tmp_path).await;
        return Err(ErrorKind::OtherError(e.to_string()).as_error());
    }
    if let Err(e) = remote_file.shutdown().await {
        drop(remote_file);
        let _ = sftp.remove_file(&tmp_path).await;
        return Err(ErrorKind::OtherError(e.to_string()).as_error());
    }
    drop(remote_file);

    let quoted_parent = shell_quote(&parent_dir)?;
    let quoted_tmp = shell_quote(&tmp_path)?;
    let quoted_target = shell_quote(&target_path)?;
    let commit_cmd = format!(
        "if [ -L {quoted_parent} ] || [ -L {quoted_target} ] || [ -d {quoted_target} ]; then rm -f -- {quoted_tmp}; echo 'INVALID_TARGET' >&2; exit 41; fi; mv -f -- {quoted_tmp} {quoted_target}"
    );
    let out = session
        .commit_upload(sftp, &commit_cmd, Duration::from_secs(15), &tmp_path)
        .await?;
    if out.exit_code != 0 {
        return Err(ErrorKind::OtherError(format!(
            "Failed committing remote file (exit {}): {}",
            out.exit_code,
            out.stderr.trim()
        ))
        .as_error());
    }
    Ok(())
}

pub(crate) async fn create_instance_file(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    relative_path: &str,
    is_directory: bool,
) -> Result<()> {
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (_, target_path, _) =
        resolve_confined_target(&sftp, instance, relative_path).await?;

    if is_directory {
        sftp.create_dir(&target_path).await.map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed creating remote directory: {e}"
            ))
            .as_error()
        })?;
    } else {
        let mut f = sftp
            .open_with_flags(
                &target_path,
                OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
            )
            .await
            .map_err(|e| {
                ErrorKind::OtherError(format!(
                    "Failed creating remote file: {e}"
                ))
                .as_error()
            })?;
        let _ = f.shutdown().await;
    }
    Ok(())
}

pub(crate) async fn rename_instance_file(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    old_relative_path: &str,
    new_relative_path: &str,
) -> Result<()> {
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (_, old_target, _) =
        resolve_confined_target(&sftp, instance, old_relative_path).await?;
    let (_, new_target, _) =
        resolve_confined_target(&sftp, instance, new_relative_path).await?;
    let old_segments = parse_confined_relative_segments(old_relative_path)?;
    let new_segments = parse_confined_relative_segments(new_relative_path)?;

    let old_meta = sftp.symlink_metadata(&old_target).await.map_err(|e| {
        ErrorKind::OtherError(format!("Failed inspecting source path: {e}"))
            .as_error()
    })?;
    if is_symlink_meta(&old_meta) {
        return Err(ErrorKind::InputError(
            "Refusing to rename symbolic link".to_string(),
        )
        .as_error());
    }
    if old_meta.is_dir() {
        check_managed_children(data, instance, &old_target).await?;
    }
    let existing_new = sftp.symlink_metadata(&new_target).await.ok();
    if let Some(existing) = existing_new.as_ref()
        && is_symlink_meta(existing)
    {
        return Err(ErrorKind::InputError(
            "Refusing to overwrite symbolic link".to_string(),
        )
        .as_error());
    }

    let touches_old_world = targets_world_data(
        &sftp,
        &instance.work_dir,
        &old_segments,
        old_meta.is_dir(),
    )
    .await?;
    let touches_new_world = existing_new.as_ref().is_some_and(|m| m.is_dir())
        && targets_world_data(&sftp, &instance.work_dir, &new_segments, true)
            .await?;

    let sftp = if touches_old_world || touches_new_world {
        drop(sftp);
        let metrics = get_instance_metrics(data, node, instance).await?;
        let active = resolve_remote_level_name(data, node, instance).await?;
        if touches_old_world {
            check_world_delete(metrics.status, &old_segments[0], &active)?;
        }
        if touches_new_world {
            check_world_delete(metrics.status, &new_segments[0], &active)?;
        }
        let sftp = session.open_sftp().await?;
        resolve_confined_target(&sftp, instance, old_relative_path).await?;
        resolve_confined_target(&sftp, instance, new_relative_path).await?;
        let refreshed_old =
            sftp.symlink_metadata(&old_target).await.map_err(|e| {
                ErrorKind::OtherError(format!(
                    "Failed inspecting source path: {e}"
                ))
                .as_error()
            })?;
        if is_symlink_meta(&refreshed_old) {
            return Err(ErrorKind::InputError(
                "Refusing to rename symbolic link".to_string(),
            )
            .as_error());
        }
        sftp
    } else {
        sftp
    };

    sftp.rename(&old_target, &new_target).await.map_err(|e| {
        ErrorKind::OtherError(format!("Failed renaming remote item: {e}"))
            .as_error()
    })?;
    Ok(())
}

pub(crate) async fn delete_instance_file(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    relative_path: &str,
    recursive: bool,
) -> Result<()> {
    let mode = if recursive {
        DeleteMode::Recursive
    } else {
        DeleteMode::Single
    };
    delete_target(data, node, instance, relative_path, mode).await
}

#[derive(PartialEq, Eq)]
enum DeleteMode {
    Single,
    Recursive,
    World,
}

fn requires_world_check(relative: &[String], has_marker: bool) -> bool {
    relative.last().is_some_and(|name| name == "level.dat")
        || (has_marker
            && relative.first().is_none_or(|name| name != "datapacks"))
}

async fn targets_world_data(
    sftp: &russh_sftp::client::SftpSession,
    work_dir: &str,
    segments: &[String],
    is_dir: bool,
) -> Result<bool> {
    if requires_world_check(segments, false) {
        return Ok(true);
    }
    let mut dir = work_dir.trim_end_matches('/').to_string();
    for (index, part) in segments.iter().enumerate() {
        let relative = &segments[index + 1..];
        if relative.is_empty() && !is_dir {
            break;
        }
        dir.push('/');
        dir.push_str(part);
        match sftp.symlink_metadata(&format!("{dir}/level.dat")).await {
            Ok(_) => return Ok(requires_world_check(relative, true)),
            Err(SftpError::Status(status))
                if status.status_code == StatusCode::NoSuchFile => {}
            Err(e) => {
                return Err(ErrorKind::OtherError(format!(
                    "Failed checking world metadata: {e}"
                ))
                .as_error());
            }
        }
    }
    Ok(false)
}

fn check_world_delete(
    status: VpsInstanceStatus,
    world: &str,
    active: &str,
) -> Result<()> {
    if status == VpsInstanceStatus::Running {
        return Err(ErrorKind::InputError(
            "Stop the server before deleting world data".to_string(),
        )
        .as_error());
    }
    if world == active {
        return Err(ErrorKind::InputError(
            "Cannot delete the currently active world (switch level-name first)".to_string(),
        ).as_error());
    }
    Ok(())
}

async fn delete_target(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    relative_path: &str,
    mode: DeleteMode,
) -> Result<()> {
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (_, target_path, _) =
        resolve_confined_target(&sftp, instance, relative_path).await?;
    let segments = parse_confined_relative_segments(relative_path)?;

    let meta = sftp.symlink_metadata(&target_path).await.map_err(|e| {
        ErrorKind::OtherError(format!("Failed inspecting remote target: {e}"))
            .as_error()
    })?;
    if is_symlink_meta(&meta) {
        return Err(ErrorKind::InputError(
            "Refusing to delete symbolic link".to_string(),
        )
        .as_error());
    }

    let world = &segments[0]; // resolve_confined_target rejects the instance root.
    let (sftp, meta) = if mode == DeleteMode::World
        || targets_world_data(
            &sftp,
            &instance.work_dir,
            &segments,
            meta.is_dir(),
        )
        .await?
    {
        drop(sftp);
        let metrics = get_instance_metrics(data, node, instance).await?;
        let active = resolve_remote_level_name(data, node, instance).await?;
        check_world_delete(metrics.status, world, &active)?;
        let sftp = session.open_sftp().await?;
        resolve_confined_target(&sftp, instance, relative_path).await?;
        let refreshed_meta =
            sftp.symlink_metadata(&target_path).await.map_err(|e| {
                ErrorKind::OtherError(format!(
                    "Failed inspecting remote target: {e}"
                ))
                .as_error()
            })?;
        if is_symlink_meta(&refreshed_meta) {
            return Err(ErrorKind::InputError(
                "Refusing to delete symbolic link".to_string(),
            )
            .as_error());
        }
        (sftp, refreshed_meta)
    } else {
        (sftp, meta)
    };

    if meta.is_dir() {
        check_managed_children(data, instance, &target_path).await?;
    }
    if !meta.is_dir() {
        sftp.remove_file(&target_path).await.map_err(|e| {
            ErrorKind::OtherError(format!("Failed deleting remote file: {e}"))
                .as_error()
        })?;
        return Ok(());
    }

    if mode == DeleteMode::Single {
        sftp.remove_dir(&target_path).await.map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed deleting remote directory: {e}"
            ))
            .as_error()
        })?;
        return Ok(());
    }

    drop(sftp);
    let quoted_work_dir = shell_quote(instance.work_dir.trim_end_matches('/'))?;
    let quoted_target = shell_quote(&target_path)?;
    let cmd = format!(
        r#"
WORKDIR={quoted_work_dir}
TARGET={quoted_target}
if [ -L "$WORKDIR" ] || [ -L "$TARGET" ]; then
    echo 'SYMLINK_REJECTED' >&2
    exit 41
fi
CANON_WORK=$(readlink -f -- "$WORKDIR" 2>/dev/null || true)
CANON_TARGET=$(readlink -f -- "$TARGET" 2>/dev/null || true)
if [ -z "$CANON_WORK" ] || [ "$CANON_WORK" != "$WORKDIR" ] || [ -z "$CANON_TARGET" ] || [ "$CANON_TARGET" != "$TARGET" ]; then
    echo 'SYMLINK_REJECTED' >&2
    exit 41
fi
case "$CANON_TARGET" in
    "$CANON_WORK"/*) ;;
    *)
        echo 'SYMLINK_REJECTED' >&2
        exit 41
        ;;
esac
rm -rf -- "$CANON_TARGET"
"#
    );
    let out = session.exec_bounded(&cmd, Duration::from_secs(60)).await?;
    if out.exit_code != 0 {
        return Err(ErrorKind::OtherError(format!(
            "Failed removing remote directory (exit {}): {}",
            out.exit_code,
            out.stderr.trim()
        ))
        .as_error());
    }
    Ok(())
}

pub(crate) async fn download_instance_file(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    relative_path: &str,
    local_destination: &str,
) -> Result<()> {
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (_, target_path, _) =
        resolve_confined_target(&sftp, instance, relative_path).await?;

    let meta = sftp.symlink_metadata(&target_path).await.map_err(|e| {
        ErrorKind::OtherError(format!("Failed inspecting remote file: {e}"))
            .as_error()
    })?;
    if is_symlink_meta(&meta) || !is_regular_file_meta(&meta) {
        return Err(ErrorKind::InputError(
            "Download target must be a regular non-symlink file".to_string(),
        )
        .as_error());
    }

    let mut remote = sftp
        .open(&target_path)
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    let mut local = tokio::fs::File::create(local_destination)
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    let mut buf = vec![0_u8; 64 * 1024];
    loop {
        let n = remote
            .read(&mut buf)
            .await
            .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
        if n == 0 {
            break;
        }
        local
            .write_all(&buf[..n])
            .await
            .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    }
    local
        .shutdown()
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    Ok(())
}

fn validate_upload_filename(name: &str) -> Result<String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.chars().any(|c| c.is_control())
    {
        return Err(ErrorKind::InputError(
            "Uploaded filename contains invalid characters".to_string(),
        )
        .as_error());
    }
    if name.starts_with(".axolotl-")
        || name == "stdin.pipe"
        || name == "instance.pid"
    {
        return Err(ErrorKind::InputError(format!(
            "Refusing to overwrite reserved internal file '{name}'"
        ))
        .as_error());
    }
    Ok(name.to_string())
}

pub(crate) async fn upload_instance_files(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    relative_dir: &str,
    local_paths: &[String],
) -> Result<Vec<VpsFileEntry>> {
    if local_paths.is_empty() {
        return Ok(Vec::new());
    }
    let segments = parse_confined_relative_segments(relative_dir)?;
    let prefix = segments.join("/");
    let session = get_or_connect_session(data, node).await?;
    let mut uploaded = Vec::with_capacity(local_paths.len());

    for raw_path in local_paths {
        let local = Path::new(raw_path);
        let file_name =
            local.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
                ErrorKind::InputError(
                    "Invalid local file path for upload".to_string(),
                )
                .as_error()
            })?;
        let safe_name = validate_upload_filename(file_name)?;
        let meta = tokio::fs::metadata(local).await.map_err(|e| {
            ErrorKind::InputError(format!(
                "Cannot read local file '{safe_name}': {e}"
            ))
            .as_error()
        })?;
        if !meta.is_file() || meta.len() > MAX_MOD_OR_DATAPACK_BYTES {
            return Err(ErrorKind::InputError(format!(
                "File '{safe_name}' must be a regular file under 512 MiB"
            ))
            .as_error());
        }

        let sftp = session.open_sftp().await?;
        let (raw_dir, canonical_dir) =
            resolve_existing_confined_dir(&sftp, instance, &segments).await?;
        let (_, size_bytes) = stream_upload_and_commit_file(
            &session,
            sftp,
            local,
            &raw_dir,
            &canonical_dir,
            &safe_name,
            |_, _| {},
        )
        .await?;

        let entry_path = if prefix.is_empty() {
            safe_name.clone()
        } else {
            format!("{prefix}/{safe_name}")
        };
        uploaded.push(VpsFileEntry {
            name: safe_name,
            entry_type: VpsFileEntryType::File,
            path: entry_path,
            size_bytes: Some(size_bytes),
            modified_at: None,
        });
    }

    Ok(uploaded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_delete_covers_descendants_and_preserves_datapacks() {
        for path in [
            "save",
            "save/region",
            "/save/region/r.0.0.mca",
            "save/DIM-1/entities",
        ] {
            let segments = parse_confined_relative_segments(path).unwrap();
            assert!(requires_world_check(&segments[1..], true));
            assert!(!requires_world_check(&segments[1..], false));
        }
        let pack = parse_confined_relative_segments("save/datapacks/test.zip")
            .unwrap();
        assert!(!requires_world_check(&pack[1..], true));
        let marker =
            parse_confined_relative_segments("save/level.dat").unwrap();
        assert!(requires_world_check(&marker, false));
    }

    #[test]
    fn world_delete_rejects_running_or_active_saves() {
        use VpsInstanceStatus::{Running, Stopped};
        assert!(check_world_delete(Running, "save", "other").is_err());
        assert!(check_world_delete(Stopped, "save", "save").is_err());
        assert!(check_world_delete(Stopped, "save", "other").is_ok());
    }

    #[test]
    fn validates_content_filenames_and_level_names() {
        assert_eq!(
            validate_content_filename(VpsContentKind::Mod, "lithium.jar")
                .unwrap(),
            "lithium.jar"
        );
        assert!(
            validate_content_filename(VpsContentKind::Mod, "../evil.jar")
                .is_err()
        );
        assert!(
            validate_content_filename(VpsContentKind::Mod, "pack.zip").is_err()
        );

        assert_eq!(
            validate_content_filename(
                VpsContentKind::Datapack,
                "terralith.zip"
            )
            .unwrap(),
            "terralith.zip"
        );
        assert!(
            validate_content_filename(VpsContentKind::Datapack, "mod.jar")
                .is_err()
        );

        assert_eq!(
            validate_content_filename(VpsContentKind::World, "skyblock.zip")
                .unwrap(),
            "skyblock.zip"
        );
        assert!(validate_level_name("world").is_ok());
        assert!(validate_level_name("../etc").is_err());
        assert!(validate_level_name("a/b").is_err());
    }

    #[test]
    fn validates_generic_upload_filenames() {
        assert_eq!(
            validate_upload_filename("server-icon.png").unwrap(),
            "server-icon.png"
        );
        assert_eq!(
            validate_upload_filename("EssentialsX-2.20.jar").unwrap(),
            "EssentialsX-2.20.jar"
        );
        assert!(validate_upload_filename("../escape").is_err());
        assert!(validate_upload_filename("stdin.pipe").is_err());
        assert!(validate_upload_filename("instance.pid").is_err());
        assert!(validate_upload_filename(".axolotl-status.json").is_err());
    }

    #[test]
    fn sanitizes_world_dir_base_and_updates_level_name() {
        assert_eq!(
            sanitize_world_dir_base(Some("SkyBlock 4.10!"), "file.zip"),
            "skyblock-410"
        );
        assert_eq!(
            sanitize_world_dir_base(Some("中文地图"), "my_map.zip"),
            "my-map"
        );
        assert_eq!(
            sanitize_world_dir_base(Some("中文地图"), "地图.zip"),
            "community-world"
        );
        assert_eq!(
            sanitize_world_dir_base(None, "OneBlock_v2.zip"),
            "oneblock-v2"
        );

        let updated = update_level_name_in_properties(
            "# comment\nserver-port=25565\nlevel-name=world\nmotd=Hi\n",
            "skyblock-410",
        );
        assert!(updated.contains("level-name=skyblock-410"));
        assert!(updated.contains("server-port=25565"));
        assert!(updated.contains("# comment"));

        assert_eq!(
            parse_confined_relative_segments("").unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            parse_confined_relative_segments("/").unwrap(),
            Vec::<String>::new()
        );
        let appended =
            update_level_name_in_properties("server-port=25565\n", "my-world");
        assert!(appended.contains("level-name=my-world"));
    }

    #[test]
    fn locates_world_root_prefix_for_flat_and_nested_zips() {
        assert_eq!(
            find_world_root_prefix(&[
                (0, PathBuf::from("level.dat"), false),
                (1, PathBuf::from("region/r.0.0.mca"), false),
            ]),
            Some(PathBuf::new())
        );
        assert_eq!(
            find_world_root_prefix(&[
                (0, PathBuf::from("Backup/MyMap/level.dat"), false),
                (1, PathBuf::from("Backup/MyMap/region/r.0.0.mca"), false),
            ]),
            Some(PathBuf::from("Backup/MyMap"))
        );
        assert_eq!(
            find_world_root_prefix(&[(0, PathBuf::from("readme.txt"), false)]),
            None
        );
    }

    #[test]
    fn rejects_zip_slip_entries() {
        assert!(sanitize_zip_entry_path("../../evil").is_none());
        assert!(sanitize_zip_entry_path("/etc/passwd").is_none());
        assert!(sanitize_zip_entry_path("bad\0name").is_none());
        assert_eq!(
            sanitize_zip_entry_path("My World\\region\\r.0.0.mca"),
            Some(PathBuf::from("My World/region/r.0.0.mca"))
        );
    }

    #[test]
    fn validates_confined_relative_paths_and_datapack_names() {
        assert_eq!(
            parse_confined_relative_segments("config/paper-global.yml")
                .unwrap(),
            vec!["config".to_string(), "paper-global.yml".to_string()]
        );
        assert!(parse_confined_relative_segments("../etc/passwd").is_err());
        assert!(parse_confined_relative_segments("a/../b").is_err());
        assert!(parse_confined_relative_segments("a\\b").is_err());
        assert!(validate_datapack_filename("terralith.zip").is_ok());
        assert!(validate_datapack_filename("terralith.zip.disabled").is_ok());
        assert!(validate_datapack_filename("mod.jar").is_err());
        assert!(validate_datapack_filename("../evil.zip").is_err());
        // #03: Preserve literal spaces in confined relative segments & reject
        // leading/trailing spaces on level names and datapack names.
        assert_eq!(
            parse_confined_relative_segments("notes /file.txt ").unwrap(),
            vec!["notes ".to_string(), "file.txt ".to_string()]
        );
        assert!(validate_level_name("world ").is_err());
        assert!(validate_level_name(" world").is_err());
        assert!(validate_datapack_filename("terralith.zip ").is_err());
        // #37: Case-insensitive .disabled stripping.
        assert_eq!(
            strip_disabled_suffix_ci("terralith.zip.DISABLED"),
            "terralith.zip"
        );
        assert_eq!(
            strip_disabled_suffix_ci("terralith.zip.Disabled"),
            "terralith.zip"
        );
    }
}
