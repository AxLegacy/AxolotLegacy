// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! SFTP-based remote mod management for VPS Minecraft server instances.
//!
//! Security invariants:
//! - Every filename is strictly validated by `validate_mod_filename` (forbids
//!   `/`, `\`, `..`, control chars; allows only `.jar` and `.jar.disabled`).
//! - Canonical remote paths are verified via SFTP `canonicalize` and
//!   `symlink_metadata` to ensure `<work_dir>/mods` is not a symlink and stays
//!   strictly within canonical `<work_dir>`.
//! - Uploads stage into a unique random temp file opened with `CREATE | EXCLUDE | WRITE`,
//!   reject symlink targets, and atomically commit via POSIX `mv -f --` without
//!   ever pre-deleting the existing target file.

use std::path::Path;
use std::time::Duration;

use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileType, OpenFlags, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use crate::api::vps::content::verify_registered_work_dir;

use crate::api::vps::shell::{shell_quote, validate_mod_filename};
use crate::api::vps::ssh::get_or_connect_session;
use crate::api::vps::types::{VpsInstance, VpsModEntry, VpsNodeRecord};
use crate::state::store::Handle;
use crate::{ErrorKind, Result};

const MAX_MOD_FILE_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB safety cap

fn is_symlink_meta(meta: &russh_sftp::client::fs::Metadata) -> bool {
    meta.is_symlink() || meta.file_type() == FileType::Symlink
}

fn format_mods_dir_under(work_dir: &str) -> String {
    let trimmed = work_dir.trim_end_matches('/');
    if trimmed.is_empty() {
        "/mods".to_string()
    } else {
        format!("{trimmed}/mods")
    }
}

fn verify_canonical_mods_dir_within_work_dir(
    canonical_work_dir: &str,
    canonical_mods_dir: &str,
) -> Result<String> {
    let normalized_work_dir = canonical_work_dir.trim_end_matches('/');
    let normalized_mods_dir = canonical_mods_dir.trim_end_matches('/');
    let expected_mods_dir = format_mods_dir_under(normalized_work_dir);
    if normalized_mods_dir != expected_mods_dir {
        return Err(ErrorKind::InputError(
            "Remote mods directory resolves outside instance work directory"
                .to_string(),
        )
        .as_error());
    }
    Ok(normalized_mods_dir.to_string())
}

fn build_atomic_replace_mod_command(
    raw_mods_dir: &str,
    canonical_mods_dir: &str,
    tmp_path: &str,
    target_path: &str,
) -> Result<String> {
    let quoted_mods_dir = shell_quote(canonical_mods_dir)?;
    let quoted_tmp = shell_quote(tmp_path)?;
    let quoted_target = shell_quote(target_path)?;
    let symlink_check = if raw_mods_dir != canonical_mods_dir {
        let quoted_raw_mods_dir = shell_quote(raw_mods_dir)?;
        format!(
            "[ -L {quoted_raw_mods_dir} ] || [ -L {quoted_mods_dir} ] || [ -L {quoted_target} ]"
        )
    } else {
        format!("[ -L {quoted_mods_dir} ] || [ -L {quoted_target} ]")
    };
    Ok(format!(
        "if {symlink_check}; then rm -f -- {quoted_tmp}; echo 'SYMLINK_REJECTED' >&2; exit 41; fi; if [ -d {quoted_target} ]; then rm -f -- {quoted_tmp}; echo 'TARGET_IS_DIR' >&2; exit 42; fi; mv -f -- {quoted_tmp} {quoted_target}"
    ))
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

async fn ensure_and_canonicalize_mods_dir(
    sftp: &russh_sftp::client::SftpSession,
    instance: &VpsInstance,
) -> Result<(String, String)> {
    let canonical_work_dir = verify_registered_work_dir(sftp, instance).await?;
    let mods_dir = format_mods_dir_under(&canonical_work_dir);

    match sftp.symlink_metadata(&mods_dir).await {
        Ok(meta) => {
            if is_symlink_meta(&meta) {
                tracing::warn!(
                    target: "theseus::vps::mods",
                    instance_id = %instance.id,
                    mods_dir = %mods_dir,
                    "Blocked remote mods operation: mods directory is a symbolic link"
                );
                return Err(ErrorKind::InputError(
                    "Remote mods directory must not be a symbolic link"
                        .to_string(),
                )
                .as_error());
            }
            if !meta.is_dir() {
                return Err(ErrorKind::InputError(
                    "Remote mods path exists and is not a directory"
                        .to_string(),
                )
                .as_error());
            }
        }
        Err(SftpError::Status(status))
            if status.status_code == StatusCode::NoSuchFile =>
        {
            let create_result = sftp.create_dir(&mods_dir).await;
            let created_meta =
                sftp.symlink_metadata(&mods_dir).await.map_err(|e| {
                    let e = create_result.err().unwrap_or(e);
                    ErrorKind::OtherError(format!(
                        "Failed to inspect remote mods directory via SFTP: {e}"
                    ))
                    .as_error()
                })?;
            if is_symlink_meta(&created_meta) {
                tracing::warn!(
                    target: "theseus::vps::mods",
                    instance_id = %instance.id,
                    mods_dir = %mods_dir,
                    "Blocked remote mods operation: mods directory is a symbolic link"
                );
                return Err(ErrorKind::InputError(
                    "Remote mods directory must not be a symbolic link"
                        .to_string(),
                )
                .as_error());
            }
            if !created_meta.is_dir() {
                return Err(ErrorKind::InputError(
                    "Remote mods path exists and is not a directory"
                        .to_string(),
                )
                .as_error());
            }
        }
        Err(e) => {
            return Err(ErrorKind::OtherError(format!(
                "Failed to inspect remote mods directory via SFTP: {e}"
            ))
            .as_error());
        }
    }

    let canonical_work_dir =
        sftp.canonicalize(&instance.work_dir).await.map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed to resolve remote instance work directory: {e}"
            ))
            .as_error()
        })?;
    let canonical_mods_dir =
        sftp.canonicalize(&mods_dir).await.map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed to resolve remote mods directory: {e}"
            ))
            .as_error()
        })?;

    let verified_mods_dir = verify_canonical_mods_dir_within_work_dir(
        &canonical_work_dir,
        &canonical_mods_dir,
    )
    .map_err(|err| {
        tracing::warn!(
            target: "theseus::vps::mods",
            instance_id = %instance.id,
            work_dir = %canonical_work_dir,
            mods_dir = %canonical_mods_dir,
            "Blocked remote mods directory resolving outside instance work directory"
        );
        err
    })?;

    Ok((mods_dir, verified_mods_dir))
}

fn join_verified_mod_path(
    canonical_mods_dir: &str,
    filename: &str,
) -> Result<String> {
    let safe_name = validate_mod_filename(filename)?;
    let joined = format!("{canonical_mods_dir}/{safe_name}");
    // Double-check prefix boundary even after filename validation.
    let expected_prefix = format!("{canonical_mods_dir}/");
    if !joined.starts_with(&expected_prefix)
        || joined[expected_prefix.len()..].contains('/')
    {
        tracing::warn!(
            target: "theseus::vps::mods",
            filename = %filename,
            "Blocked suspected path traversal in SFTP mod operation"
        );
        return Err(ErrorKind::InputError(
            "Invalid mod path outside instance mods directory".to_string(),
        )
        .as_error());
    }
    Ok(joined)
}

pub(crate) async fn list_mods(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
) -> Result<Vec<VpsModEntry>> {
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (_, mods_dir) =
        ensure_and_canonicalize_mods_dir(&sftp, instance).await?;

    let entries = sftp.read_dir(&mods_dir).await.map_err(|e| {
        ErrorKind::OtherError(format!(
            "Failed to list remote mods directory: {e}"
        ))
        .as_error()
    })?;

    let mut mods = Vec::new();
    for entry in entries {
        let name = entry.file_name();
        if validate_mod_filename(&name).is_err() {
            continue;
        }
        let meta = entry.metadata();
        if meta.is_dir() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let enabled = lower.ends_with(".jar");
        mods.push(VpsModEntry {
            filename: name,
            enabled,
            size_bytes: meta.size.unwrap_or(0),
            modified_at: meta.mtime.map(i64::from),
        });
    }

    mods.sort_by(|a, b| {
        b.enabled.cmp(&a.enabled).then_with(|| {
            a.filename.to_lowercase().cmp(&b.filename.to_lowercase())
        })
    });

    tracing::debug!(
        target: "theseus::vps::mods",
        instance_id = %instance.id,
        count = mods.len(),
        "Listed remote server mods via SFTP"
    );
    Ok(mods)
}

pub(crate) async fn toggle_mod(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    filename: &str,
    enable: bool,
) -> Result<VpsModEntry> {
    let safe_name = validate_mod_filename(filename)?;
    let target_name = if enable {
        strip_disabled_suffix_ci(&safe_name).to_string()
    } else if safe_name.to_ascii_lowercase().ends_with(".disabled") {
        safe_name.clone()
    } else {
        format!("{safe_name}.disabled")
    };
    validate_mod_filename(&target_name)?;

    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (_, mods_dir) =
        ensure_and_canonicalize_mods_dir(&sftp, instance).await?;

    let old_path = join_verified_mod_path(&mods_dir, &safe_name)?;
    let new_path = join_verified_mod_path(&mods_dir, &target_name)?;

    if old_path != new_path {
        sftp.rename(&old_path, &new_path).await.map_err(|e| {
            ErrorKind::OtherError(format!("Failed to rename mod via SFTP: {e}"))
                .as_error()
        })?;
    }

    let meta = sftp.metadata(&new_path).await.ok();
    tracing::info!(
        target: "theseus::vps::mods",
        instance_id = %instance.id,
        from = %safe_name,
        to = %target_name,
        enabled = enable,
        "Toggled remote mod state via SFTP"
    );

    Ok(VpsModEntry {
        filename: target_name,
        enabled: enable,
        size_bytes: meta.as_ref().and_then(|m| m.size).unwrap_or(0),
        modified_at: meta.and_then(|m| m.mtime).map(i64::from),
    })
}

pub(crate) async fn upload_mods(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    local_paths: &[String],
) -> Result<Vec<VpsModEntry>> {
    if local_paths.is_empty() {
        return Ok(Vec::new());
    }

    let session = get_or_connect_session(data, node).await?;
    let mut uploaded = Vec::with_capacity(local_paths.len());
    for raw_path in local_paths {
        let sftp = session.open_sftp().await?;
        let (raw_mods_dir, mods_dir) =
            ensure_and_canonicalize_mods_dir(&sftp, instance).await?;
        let local = Path::new(raw_path);
        let file_name =
            local.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
                ErrorKind::InputError("Invalid local mod file path".to_string())
                    .as_error()
            })?;
        let safe_name = validate_mod_filename(file_name)?;

        let meta = tokio::fs::metadata(local).await.map_err(|e| {
            ErrorKind::InputError(format!("Cannot read local mod file: {e}"))
                .as_error()
        })?;
        if !meta.is_file() || meta.len() > MAX_MOD_FILE_BYTES {
            return Err(ErrorKind::InputError(
                "Mod file must be a regular file under 512 MiB".to_string(),
            )
            .as_error());
        }

        let mut local_file =
            tokio::fs::File::open(local).await.map_err(|e| {
                ErrorKind::OtherError(format!(
                    "Failed opening local mod file: {e}"
                ))
                .as_error()
            })?;

        let target_path = join_verified_mod_path(&mods_dir, &safe_name)?;

        match sftp.symlink_metadata(&target_path).await {
            Ok(target_meta) => {
                if is_symlink_meta(&target_meta) {
                    tracing::warn!(
                        target: "theseus::vps::mods",
                        instance_id = %instance.id,
                        filename = %safe_name,
                        "Blocked SFTP mod upload targeting a symbolic link"
                    );
                    return Err(ErrorKind::InputError(
                        "Refusing to overwrite symbolic link in remote mods directory"
                            .to_string(),
                    )
                    .as_error());
                }
                if target_meta.is_dir() {
                    return Err(ErrorKind::InputError(
                        "Refusing to overwrite directory in remote mods directory"
                            .to_string(),
                    )
                    .as_error());
                }
            }
            Err(SftpError::Status(status))
                if status.status_code == StatusCode::NoSuchFile => {}
            Err(e) => {
                return Err(ErrorKind::OtherError(format!(
                    "Failed to inspect remote mod destination via SFTP: {e}"
                ))
                .as_error());
            }
        }

        let tmp_path =
            format!("{mods_dir}/.axolotl-upload-{}.tmp", Uuid::new_v4());
        let commit_cmd = build_atomic_replace_mod_command(
            &raw_mods_dir,
            &mods_dir,
            &tmp_path,
            &target_path,
        )?;

        let mut remote_file = sftp
            .open_with_flags(
                &tmp_path,
                OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
            )
            .await
            .map_err(|e| {
                ErrorKind::OtherError(format!(
                    "Failed to open remote upload file via SFTP: {e}"
                ))
                .as_error()
            })?;

        // Stream in 64 KiB chunks instead of loading up to 512 MiB into RAM (#38).
        let mut buf = vec![0_u8; 64 * 1024];
        let mut total_written: u64 = 0;
        loop {
            let n = match local_file.read(&mut buf).await {
                Ok(n) => n,
                Err(e) => {
                    let _ = remote_file.shutdown().await;
                    drop(remote_file);
                    let _ = sftp.remove_file(&tmp_path).await;
                    return Err(ErrorKind::OtherError(format!(
                        "Failed reading local mod file: {e}"
                    ))
                    .as_error());
                }
            };
            if n == 0 {
                break;
            }
            total_written = total_written.saturating_add(n as u64);
            if total_written > MAX_MOD_FILE_BYTES {
                let _ = remote_file.shutdown().await;
                drop(remote_file);
                let _ = sftp.remove_file(&tmp_path).await;
                return Err(ErrorKind::InputError(
                    "Mod file must be a regular file under 512 MiB".to_string(),
                )
                .as_error());
            }
            if let Err(e) = remote_file.write_all(&buf[..n]).await {
                let _ = remote_file.shutdown().await;
                drop(remote_file);
                let _ = sftp.remove_file(&tmp_path).await;
                return Err(ErrorKind::OtherError(format!(
                    "Failed uploading mod via SFTP: {e}"
                ))
                .as_error());
            }
        }
        if let Err(e) = remote_file.shutdown().await {
            drop(remote_file);
            let _ = sftp.remove_file(&tmp_path).await;
            return Err(ErrorKind::OtherError(format!(
                "Failed finalizing SFTP mod upload: {e}"
            ))
            .as_error());
        }
        drop(remote_file);

        // Atomically replace destination via POSIX `mv -f` (rename(2)) after re-checking
        // symlinks, never deleting the existing target file prior to replacement.
        let commit_out = session
            .commit_upload(
                sftp,
                &commit_cmd,
                Duration::from_secs(15),
                &tmp_path,
            )
            .await?;
        if commit_out.exit_code != 0 {
            if commit_out.exit_code == 41
                || commit_out.stderr.contains("SYMLINK_REJECTED")
            {
                tracing::warn!(
                    target: "theseus::vps::mods",
                    instance_id = %instance.id,
                    filename = %safe_name,
                    "Blocked atomic mod replacement due to remote symlink"
                );
                return Err(ErrorKind::InputError(
                    "Refusing to overwrite symbolic link in remote mods directory"
                        .to_string(),
                )
                .as_error());
            }
            if commit_out.exit_code == 42
                || commit_out.stderr.contains("TARGET_IS_DIR")
            {
                return Err(ErrorKind::InputError(
                    "Refusing to overwrite directory in remote mods directory"
                        .to_string(),
                )
                .as_error());
            }
            return Err(ErrorKind::OtherError(format!(
                "Failed committing uploaded mod atomically (exit {}): {}",
                commit_out.exit_code,
                commit_out.stderr.trim()
            ))
            .as_error());
        }

        let enabled = safe_name.to_ascii_lowercase().ends_with(".jar");
        uploaded.push(VpsModEntry {
            filename: safe_name,
            enabled,
            size_bytes: total_written,
            modified_at: None,
        });
    }

    tracing::info!(
        target: "theseus::vps::mods",
        instance_id = %instance.id,
        uploaded_count = uploaded.len(),
        "Uploaded remote mods via SFTP"
    );
    Ok(uploaded)
}

pub(crate) async fn delete_mod(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    filename: &str,
) -> Result<()> {
    let safe_name = validate_mod_filename(filename)?;
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let (_, mods_dir) =
        ensure_and_canonicalize_mods_dir(&sftp, instance).await?;
    let target_path = join_verified_mod_path(&mods_dir, &safe_name)?;

    sftp.remove_file(&target_path).await.map_err(|e| {
        ErrorKind::OtherError(format!(
            "Failed deleting remote mod via SFTP: {e}"
        ))
        .as_error()
    })?;

    tracing::info!(
        target: "theseus::vps::mods",
        instance_id = %instance.id,
        filename = %safe_name,
        "Deleted remote mod via SFTP"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_mods_dir_must_stay_within_work_dir() {
        assert_eq!(
            verify_canonical_mods_dir_within_work_dir(
                "/srv/mc/inst1",
                "/srv/mc/inst1/mods",
            )
            .unwrap(),
            "/srv/mc/inst1/mods"
        );
        assert_eq!(
            verify_canonical_mods_dir_within_work_dir(
                "/srv/mc/inst1/",
                "/srv/mc/inst1/mods/",
            )
            .unwrap(),
            "/srv/mc/inst1/mods"
        );
        assert!(
            verify_canonical_mods_dir_within_work_dir("/srv/mc/inst1", "/etc",)
                .is_err()
        );
        assert!(
            verify_canonical_mods_dir_within_work_dir(
                "/srv/mc/inst1",
                "/srv/mc/inst1_evil/mods",
            )
            .is_err()
        );
        assert!(
            verify_canonical_mods_dir_within_work_dir(
                "/srv/mc/inst1",
                "/srv/mc/inst1/other",
            )
            .is_err()
        );
    }

    #[test]
    fn atomic_replace_command_checks_symlinks_and_uses_mv_f() {
        let cmd = build_atomic_replace_mod_command(
            "/srv/mc/inst1/mods",
            "/srv/mc/inst1/mods",
            "/srv/mc/inst1/mods/.axolotl-upload-1234.tmp",
            "/srv/mc/inst1/mods/sodium.jar",
        )
        .unwrap();
        assert!(cmd.contains("[ -L '/srv/mc/inst1/mods' ]"));
        assert!(cmd.contains("[ -L '/srv/mc/inst1/mods/sodium.jar' ]"));
        assert!(cmd.contains("echo 'SYMLINK_REJECTED' >&2; exit 41"));
        assert!(cmd.contains(
            "mv -f -- '/srv/mc/inst1/mods/.axolotl-upload-1234.tmp' '/srv/mc/inst1/mods/sodium.jar'"
        ));
    }

    #[test]
    fn atomic_replace_command_checks_both_raw_and_canonical_mods_dir() {
        let cmd = build_atomic_replace_mod_command(
            "/srv/mc/inst1/mods",
            "/var/srv/mc/inst1/mods",
            "/var/srv/mc/inst1/mods/.axolotl-upload-1234.tmp",
            "/var/srv/mc/inst1/mods/sodium.jar",
        )
        .unwrap();
        assert!(cmd.contains("[ -L '/srv/mc/inst1/mods' ]"));
        assert!(cmd.contains("[ -L '/var/srv/mc/inst1/mods' ]"));
        assert!(cmd.contains("[ -L '/var/srv/mc/inst1/mods/sodium.jar' ]"));
    }

    #[test]
    fn strip_disabled_suffix_handles_mixed_case() {
        assert_eq!(
            strip_disabled_suffix_ci("sodium.jar.DISABLED"),
            "sodium.jar"
        );
        assert_eq!(
            strip_disabled_suffix_ci("sodium.jar.Disabled"),
            "sodium.jar"
        );
        assert_eq!(strip_disabled_suffix_ci("sodium.jar"), "sodium.jar");
    }
}
