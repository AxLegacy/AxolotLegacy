// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! Multi-instance remote Minecraft server creation, keepalive lifecycle
//! (`tmux` primary / `systemd --user` secondary / `screen` fallback + unified
//! POSIX wrapper & named FIFO), process metrics, and port connectivity checks.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use chrono::Utc;
use russh_sftp::protocol::{FileType, OpenFlags, StatusCode};
#[cfg(test)]
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use uuid::Uuid;

use crate::api::servers::PackDownload;
use crate::api::vps::shell::{
    redact_sensitive_text, shell_quote, validate_instance_id,
};
use crate::api::vps::ssh::{VpsSession, get_or_connect_session};
use crate::api::vps::types::{
    VpsDiscoveredInstance, VpsInstance, VpsInstanceCreateRequest,
    VpsInstanceImportRequest, VpsInstanceMetrics, VpsInstanceStatus,
    VpsInstanceUpdateRequest, VpsKeepaliveBackend, VpsNodeRecord,
    VpsPortCheckResult, VpsPropertiesDocument,
};
use crate::state::store::{Handle, vps as store};
use crate::util::fetch::{
    ContentValidation, DownloadRequest, Integrity, ResourceClass,
    download_to_path,
};
use crate::util::server_ping::get_server_status;
use crate::{ErrorKind, Result, State};

const INSTANCE_OP_TIMEOUT: Duration = Duration::from_secs(30);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(300);

// Linux stat field 22 is field 20 after removing the parenthesized process name.
const PROC_START_TICKS: &str = r#"awk '{ sub(/^.*\) /, ""); print $20 }' "#;

/// Unified POSIX wrapper script deployed to `~/.axolotl/bin/run-instance.sh`.
/// Uses a named FIFO (`stdin.pipe`) kept open with `exec 3<>stdin.pipe` so
/// commands can be sent cleanly regardless of keepalive backend, logs all
/// stdout/stderr to `console.log`, and records exit code + OOM (137) hint into
/// `.axolotl-status.json`.
const RUN_INSTANCE_WRAPPER: &str = r#"#!/bin/sh
set -u
WORKDIR="$1"
JAVA_BIN="$2"
MEM_MB="$3"
JAR_NAME="$4"
shift 4

cd "$WORKDIR" || exit 1
[ -p stdin.pipe ] || mkfifo stdin.pipe
touch console.log

# Keep write descriptor open so Java stdin never sees premature EOF.
exec 3<>stdin.pipe

CLEANED=0
cleanup_state() {
    if [ "$CLEANED" -eq 0 ]; then
        CLEANED=1
        EC="${1:-1}"
        OOM_FLAG=0
        if [ "$EC" -eq 137 ]; then
            OOM_FLAG=1
        fi
        printf '{"state":"stopped","exitCode":%s,"oomKilled":%s,"exitedAt":%s}\n' "$EC" "$OOM_FLAG" "$(date +%s)" > .axolotl-status.json
        rm -f instance.pid
        exec 3>&- 2>/dev/null || true
        rm -f stdin.pipe
    fi
}
trap 'cleanup_state $?' EXIT

printf '{"state":"running","pid":%s,"startedAt":%s}\n' "$$" "$(date +%s)" > .axolotl-status.json

case "$JAR_NAME" in
    *-installer.jar)
        if [ -f run.sh ]; then
            JAR_NAME=run.sh
        elif [ -f "${JAR_NAME%-installer.jar}.jar" ]; then
            JAR_NAME="${JAR_NAME%-installer.jar}.jar"
        elif [ -f "${JAR_NAME%-installer.jar}-universal.jar" ]; then
            JAR_NAME="${JAR_NAME%-installer.jar}-universal.jar"
        else
            exit 1
        fi
        ;;
esac

USED_RUN_SH=0
if [ -f run.sh ] && { [ "$JAR_NAME" = run.sh ] || [ ! -f "$JAR_NAME" ]; }; then
    USED_RUN_SH=1
    # Forge / NeoForge modern installer generates run.sh / user_jvm_args.txt
    printf -- '-Xms%sm\n-Xmx%sm\n' "$MEM_MB" "$MEM_MB" > user_jvm_args.txt
    for arg in "$@"; do
        case "$arg" in
            *[[:space:]\"\#\\]*)
                esc=$(printf '%s' "$arg" | sed 's/\\/\\\\/g; s/"/\\"/g')
                printf '"%s"\n' "$esc" >> user_jvm_args.txt
                ;;
            *)
                printf '%s\n' "$arg" >> user_jvm_args.txt
                ;;
        esac
    done
    RUN_SHELL=sh
    FIRST_LINE=$(head -n 1 run.sh 2>/dev/null || true)
    case "$FIRST_LINE" in
        *bash*)
            if command -v bash >/dev/null 2>&1; then
                RUN_SHELL=bash
            fi
            ;;
    esac
    PATH="$(dirname "$JAVA_BIN"):$PATH" "$RUN_SHELL" ./run.sh nogui <&3 >> console.log 2>&1 &
else
    "$JAVA_BIN" "-Xms${MEM_MB}M" "-Xmx${MEM_MB}M" "$@" -jar "$JAR_NAME" nogui <&3 >> console.log 2>&1 &
fi

LAUNCH_PID=$!
TRACKED_PID="$LAUNCH_PID"

# Standard Forge/NeoForge run.sh invokes `java` without `exec`, so $! is `sh`.
# Briefly wait for the child `java` process so instance.pid tracks the real JVM
# for accurate RSS metrics and Force Kill without orphaning Java.
if [ "$USED_RUN_SH" -eq 1 ]; then
    i=0
    while [ "$i" -lt 15 ] && kill -0 "$LAUNCH_PID" 2>/dev/null; do
        CHILD_JAVA=""
        for P in /proc/[0-9]*; do
            [ -r "$P/status" ] || continue
            CPID="${P#/proc/}"
            PPID_VAL=$(awk '/^PPid:/ { print $2; exit }' "$P/status" 2>/dev/null)
            [ "$PPID_VAL" = "$LAUNCH_PID" ] || continue
            COMM=$(cat "$P/comm" 2>/dev/null || true)
            case "$COMM" in
                java*)
                    CHILD_JAVA="$CPID"
                    break
                    ;;
            esac
        done
        if [ -n "$CHILD_JAVA" ]; then
            TRACKED_PID="$CHILD_JAVA"
            break
        fi
        sleep 0.1 2>/dev/null || sleep 1
        i=$((i + 1))
    done
fi

BOOT_ID=$(cat /proc/sys/kernel/random/boot_id 2>/dev/null || true)
START_TICKS=$(awk '{ sub(/^.*\) /, ""); print $20 }' "/proc/$TRACKED_PID/stat" 2>/dev/null || true)
if [ -n "$BOOT_ID" ] && [ -n "$START_TICKS" ]; then
    PID_TEMP=$(mktemp .instance-pid.XXXXXX) || exit 1
    if [ -d instance.pid ] || [ -L instance.pid ] ||
       ! printf '%s %s %s\n' "$TRACKED_PID" "$BOOT_ID" "$START_TICKS" > "$PID_TEMP" ||
       ! mv -f -- "$PID_TEMP" instance.pid; then
        rm -f -- "$PID_TEMP"
        exit 1
    fi
fi
wait "$LAUNCH_PID"
EXIT_CODE=$?

cleanup_state "$EXIT_CODE"
trap - EXIT
exit "$EXIT_CODE"
"#;

pub(crate) async fn create_instance<F: Future<Output = bool> + Send>(
    data: &Handle,
    node: &VpsNodeRecord,
    req: VpsInstanceCreateRequest,
    confirm_repair: impl FnOnce(usize, usize, String) -> F + Send,
    on_progress: &(dyn Fn(String) + Sync),
) -> Result<VpsInstance> {
    let jar_name = sanitize_jar_filename(&req.jar_name)?;
    let display_name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&jar_name)
        .to_string();

    if !(256..=131_072).contains(&req.memory_mb) {
        return Err(ErrorKind::InputError(
            "Memory allocation must be between 256 MB and 131072 MB"
                .to_string(),
        )
        .as_error());
    }
    if req.java_path.trim().is_empty() || !req.java_path.starts_with('/') {
        return Err(ErrorKind::InputError(
            "Java path must be a valid absolute path on the remote VPS"
                .to_string(),
        )
        .as_error());
    }
    let download_url = req.download_url.trim();
    validate_https_url(download_url)?;
    let expected_checksum =
        ExpectedJarChecksum::parse(req.expected_sha1.as_deref())?;

    let slug_base: String = display_name
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(24)
        .collect();
    let short_id = &Uuid::new_v4().to_string()[..8];
    let raw_id = if slug_base.is_empty() {
        format!("srv-{short_id}")
    } else {
        format!("{slug_base}-{short_id}")
    };
    let instance_id = validate_instance_id(&raw_id)?;
    let has_modpack = req.modpack_path.is_some();
    let local_pack_download = req.local_pack_download;
    let server_type = req.server_type.clone();
    let game_version = req.game_version.clone();
    let log_install_failure =
        |stage: &str,
         fallback_mode: &str,
         repaired_count: usize,
         pack_total_count: usize,
         err: &crate::Error| {
            let error = redact_sensitive_text(
                &err.to_string(),
                &[&node.host],
                &[&node.username],
            );
            tracing::warn!(
                target: "theseus::vps::instances",
                node_id = %node.id,
                instance_id = %instance_id,
                server_type = %server_type,
                game_version = %game_version,
                stage,
                has_modpack,
                local_pack_download,
                fallback_mode,
                repaired_count,
                pack_total_count,
                %error,
                "Remote Minecraft server instance installation failed"
            );
        };
    let initial_fallback_mode = if local_pack_download {
        "local_pack_download"
    } else {
        "none"
    };
    let pack = if let Some(path) = req.modpack_path.as_deref() {
        if local_pack_download {
            tracing::info!(
                target: "theseus::vps::instances",
                node_id = %node.id,
                instance_id = %instance_id,
                server_type = %server_type,
                game_version = %game_version,
                fallback_mode = "local_pack_download",
                "Preparing VPS modpack installation in local fallback mode"
            );
        }
        let temp = tempfile::tempdir().map_err(|e| {
            let err = ErrorKind::OtherError(e.to_string()).as_error();
            log_install_failure(
                "prepare_pack",
                initial_fallback_mode,
                0,
                0,
                &err,
            );
            err
        })?;
        let downloads = crate::api::servers::prepare_server_pack(
            &instance_id,
            temp.path(),
            path,
            &req.game_version,
            &req.server_type,
            req.loader_version.as_deref(),
            req.local_pack_download,
            on_progress,
        )
        .await
        .inspect_err(|err| {
            log_install_failure(
                "prepare_pack",
                initial_fallback_mode,
                0,
                0,
                err,
            );
        })?;
        Some((temp, downloads))
    } else {
        None
    };

    let pack_total_count = pack
        .as_ref()
        .map(|(_, downloads)| downloads.len())
        .unwrap_or(0);
    let session =
        get_or_connect_session(data, node)
            .await
            .inspect_err(|err| {
                log_install_failure(
                    "connect_ssh",
                    initial_fallback_mode,
                    0,
                    pack_total_count,
                    err,
                );
            })?;
    ensure_wrapper_script(&session).await.inspect_err(|err| {
        log_install_failure(
            "deploy_wrapper",
            initial_fallback_mode,
            0,
            pack_total_count,
            err,
        );
    })?;

    // Resolve $HOME on remote host so work_dir is stored as a normalized absolute path.
    let home_out = session
        .exec_bounded("printf '%s' \"$HOME\"", INSTANCE_OP_TIMEOUT)
        .await
        .inspect_err(|err| {
            log_install_failure(
                "resolve_home",
                initial_fallback_mode,
                0,
                pack_total_count,
                err,
            );
        })?;
    let remote_home = home_out.stdout.trim();
    if !remote_home.starts_with('/') {
        let err = ErrorKind::OtherError(
            "Could not resolve remote $HOME directory".to_string(),
        )
        .as_error();
        log_install_failure(
            "resolve_home",
            initial_fallback_mode,
            0,
            pack_total_count,
            &err,
        );
        return Err(err);
    }
    let work_dir = format!("{remote_home}/axolotl-servers/{instance_id}");
    let quoted_dir = shell_quote(&work_dir)?;
    let quoted_jar = shell_quote(&jar_name)?;
    let quoted_url = shell_quote(download_url)?;
    let verify_snippet = expected_checksum.remote_verify_snippet("JAR_FILE");

    // Claim a new directory exclusively. Only this attempt may clean it up.
    let claim = session
        .exec_bounded(
            &format!(
                "umask 077; mkdir -p -- {}/axolotl-servers && mkdir -- {quoted_dir}",
                shell_quote(remote_home)?
            ),
            INSTANCE_OP_TIMEOUT,
        )
        .await
        .inspect_err(|err| {
            log_install_failure(
                "claim_work_dir",
                initial_fallback_mode,
                0,
                pack_total_count,
                err,
            );
        })?;
    if claim.exit_code != 0 {
        let err = ErrorKind::OtherError(format!(
            "Cannot create server directory: {}",
            claim.stderr.trim()
        ))
        .as_error();
        log_install_failure(
            "claim_work_dir",
            initial_fallback_mode,
            0,
            pack_total_count,
            &err,
        );
        return Err(err);
    }

    let mut stage = "setup";
    let mut fallback_mode = initial_fallback_mode;
    let mut repaired_count: usize = 0;
    let result = async {
        let setup_script = format!(
            r#"
set -e
mkdir -p -- {quoted_dir}/mods
cd -- {quoted_dir}
JAR_FILE={quoted_jar}
rm -f -- "./$JAR_FILE"
if command -v curl >/dev/null 2>&1; then
    if ! curl -fsSL --proto '=https' --proto-redir '=https' --retry 2 --connect-timeout 15 -o "./$JAR_FILE" {quoted_url}; then
        rm -f -- "./$JAR_FILE"
        exit 43
    fi
elif command -v wget >/dev/null 2>&1 && wget --help 2>&1 | grep -q -- --https-only; then
    if ! wget --https-only --max-redirect=10 -q -O "./$JAR_FILE" {quoted_url}; then
        rm -f -- "./$JAR_FILE"
        exit 43
    fi
else
    exit 42
fi
{verify_snippet}
"#
        );
        on_progress(format!("Downloading and verifying {jar_name}"));
        if let Some((_, downloads)) = &pack {
            if req.local_pack_download {
                stage = "upload_jar_local_fallback";
                upload_jar_via_sftp(
                    &session, download_url, &work_dir, &jar_name, &expected_checksum,
                ).await?;
                stage = "verify_jar_local_fallback";
                verify_remote_jar(&session, &work_dir, &jar_name, &expected_checksum)
                    .await?;
            } else {
                stage = "build_pack_script";
                let script = pack_download_script(setup_script, downloads, &jar_name, false)?;
                download_or_repair_pack(
                    &session,
                    &work_dir,
                    &instance_id,
                    &jar_name,
                    downloads,
                    &script,
                    confirm_repair,
                    on_progress,
                    &mut stage,
                    &mut repaired_count,
                    &mut fallback_mode,
                )
                .await?;
            }
        } else {
            stage = "download_jar_remote";
            let dl_out = session.exec_bounded(&setup_script, INSTALL_TIMEOUT).await?;
            if dl_out.exit_code != 0 {
                if dl_out.exit_code == 55 {
                    return Err(ErrorKind::OtherError(
                        "Remote VPS lacks sha1sum/sha256sum and openssl required to verify server JAR integrity"
                            .to_string(),
                    )
                    .as_error());
                }
                fallback_mode = "local_jar_sftp_fallback";
                tracing::warn!(
                    target: "theseus::vps::instances",
                    node_id = %node.id,
                    instance_id = %instance_id,
                    remote_exit_code = dl_out.exit_code,
                    fallback_mode,
                    "Remote server JAR download failed; falling back to local download and SFTP upload"
                );
                on_progress(format!(
                    "Remote download failed (exit {}); falling back to local download and SFTP upload for {jar_name}",
                    dl_out.exit_code
                ));
                stage = "upload_jar_local_fallback";
                upload_jar_via_sftp(
                    &session,
                    download_url,
                    &work_dir,
                    &jar_name,
                    &expected_checksum,
                )
                .await?;
                stage = "verify_jar_local_fallback";
                verify_remote_jar(&session, &work_dir, &jar_name, &expected_checksum)
                    .await?;
            }
        }
        // Re-verify the installer immediately before executing it.
        let launch_jar = if req.is_installer {
            stage = "run_installer";
            on_progress(format!("Running {jar_name} on the VPS"));
            let quoted_java = shell_quote(req.java_path.trim())?;
            let (installer_args, launch_script) = if req.server_type == "fabric" {
                let game_version = shell_quote(&req.game_version)?;
                let loader = req
                    .loader_version
                    .as_deref()
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| {
                        ErrorKind::InputError(
                            "Fabric requires a loader version".to_string(),
                        )
                        .as_error()
                    })?;
                let loader = shell_quote(loader)?;
                (
                    format!("server -mcversion {game_version} -loader {loader} -downloadMinecraft"),
                    "[ -f fabric-server-launch.jar ] && printf 'fabric-server-launch.jar'".to_string(),
                )
            } else {
                let basename =
                    jar_name.strip_suffix("-installer.jar").ok_or_else(|| {
                        ErrorKind::InputError(
                            "Invalid server installer JAR name".to_string(),
                        )
                        .as_error()
                    })?;
                let legacy_jar = shell_quote(&format!("{basename}.jar"))?;
                let universal_jar =
                    shell_quote(&format!("{basename}-universal.jar"))?;
                (
                    "--installServer".to_string(),
                    format!(
                        "if [ -f run.sh ]; then printf 'run.sh'; elif [ -f {legacy_jar} ]; then printf '%s' {legacy_jar}; elif [ -f {universal_jar} ]; then printf '%s' {universal_jar}; else exit 56; fi"
                    ),
                )
            };
            let install_cmd = format!(
                r#"
set -e
cd -- {quoted_dir}
JAR_FILE={quoted_jar}
{verify_snippet}
{quoted_java} -jar "./$JAR_FILE" {installer_args} >&2
{launch_script}
"#
            );
            let inst_out =
                session.exec_bounded(&install_cmd, INSTALL_TIMEOUT).await?;
            if inst_out.exit_code != 0 {
                return Err(ErrorKind::OtherError(format!(
                    "Server installer failed (exit {}): {}",
                    inst_out.exit_code,
                    inst_out.stderr.trim()
                ))
                .as_error());
            }
            let output = inst_out.stdout.trim();
            if output == "run.sh" {
                output.to_string()
            } else {
                sanitize_jar_filename(output)?
            }
        } else {
            jar_name
        };

        // Write eula.txt, server.properties (port), and isomorphic axolotl-server.json.
        let now = Utc::now().timestamp();
        let instance = VpsInstance {
            id: instance_id.clone(),
            node_id: node.id.clone(),
            name: display_name,
            jar_name: launch_jar,
            work_dir: work_dir.clone(),
            server_type: req.server_type,
            game_version: req.game_version,
            loader_version: req.loader_version,
            java_path: req.java_path.trim().to_string(),
            memory_mb: req.memory_mb,
            jvm_args: req.jvm_args,
            port: req.port,
            eula_accepted: req.eula_accepted,
            created_at: now,
            updated_at: now,
        };

        if let Some((pack, _)) = pack {
            stage = if local_pack_download {
                "upload_local_pack_fallback"
            } else {
                "upload_pack_overrides"
            };
            on_progress("Uploading prepared pack files via SFTP".into());
            upload_server_pack(&session, pack.path(), &instance.work_dir).await?;
        }
        stage = "write_metadata";
        write_instance_metadata_files(&session, &instance).await?;
        stage = "insert_db";
        store::insert_instance(data, &instance).await?;
        tracing::info!(
            target: "theseus::vps::instances",
            node_id = %node.id,
            instance_id = %instance.id,
            server_type = %instance.server_type,
            game_version = %instance.game_version,
            port = instance.port,
            memory_mb = instance.memory_mb,
            has_modpack,
            local_pack_download,
            fallback_mode,
            repaired_count,
            pack_total_count,
            "Created remote Minecraft server instance"
        );
        Ok(instance)
    }
    .await;
    if let Err(ref err) = result {
        log_install_failure(
            stage,
            fallback_mode,
            repaired_count,
            pack_total_count,
            err,
        );
        let cleanup = format!("rm -rf -- {quoted_dir}");
        if !matches!(session.exec_bounded(&cleanup, INSTANCE_OP_TIMEOUT).await, Ok(out) if out.exit_code == 0)
        {
            tracing::warn!(%work_dir, "Could not clean up incomplete VPS installation");
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn download_or_repair_pack<F: Future<Output = bool> + Send>(
    session: &VpsSession,
    work_dir: &str,
    instance_id: &str,
    jar_name: &str,
    downloads: &[PackDownload],
    script: &str,
    confirm_repair: impl FnOnce(usize, usize, String) -> F + Send,
    on_progress: &(dyn Fn(String) + Sync),
    stage: &mut &'static str,
    repaired_count: &mut usize,
    fallback_mode: &mut &'static str,
) -> Result<()> {
    let quoted_dir = shell_quote(work_dir)?;
    *stage = "download_pack_remote";
    let status =
        run_pack_download(session, work_dir, script, downloads, on_progress)
            .await?;
    *stage = "parse_pack_report";
    let missing = missing_pack_files(downloads, &status)?;
    if !missing.is_empty() {
        let details = missing
            .iter()
            .take(8)
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if missing.len() == downloads.len() {
            *fallback_mode = "local_pack_download_required";
            tracing::warn!(
                target: "theseus::vps::instances",
                %instance_id,
                missing_count = missing.len(),
                total_count = downloads.len(),
                fallback_mode = *fallback_mode,
                "No modpack files downloaded on VPS; full local fallback required"
            );
            return Err(ErrorKind::OtherError(format!(
                "No pack files downloaded on VPS:\n{details}"
            ))
            .as_error());
        }
        *stage = "confirm_pack_repair";
        tracing::info!(
            target: "theseus::vps::instances",
            %instance_id,
            missing_count = missing.len(),
            total_count = downloads.len(),
            "Some modpack files failed on VPS; prompting for incremental SFTP repair"
        );
        if !confirm_repair(missing.len(), downloads.len(), details).await {
            tracing::info!(
                target: "theseus::vps::instances",
                %instance_id,
                missing_count = missing.len(),
                total_count = downloads.len(),
                "Incremental modpack repair cancelled by user"
            );
            return Err(ErrorKind::OtherError(
                "Modpack repair cancelled".into(),
            )
            .as_error());
        }
        *fallback_mode = "incremental_pack_repair";
        *repaired_count = missing.len();
        tracing::info!(
            target: "theseus::vps::instances",
            %instance_id,
            repair_count = *repaired_count,
            total_count = downloads.len(),
            fallback_mode = *fallback_mode,
            "Starting incremental modpack repair over SFTP"
        );
        *stage = "build_repair_verify_script";
        let verify = pack_download_script(
            format!("set -e\ncd -- {quoted_dir}\n"),
            &missing,
            jar_name,
            true,
        )?;
        *stage = "repair_pack_local_download";
        let repair = tempfile::tempdir()
            .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
        crate::api::servers::download_pack_files(
            instance_id,
            repair.path(),
            missing,
            on_progress,
        )
        .await?;
        *stage = "repair_pack_sftp_upload";
        on_progress(format!(
            "Uploading and verifying {} missing files via SFTP",
            *repaired_count
        ));
        upload_server_pack(session, repair.path(), work_dir).await?;
        *stage = "repair_pack_remote_verify";
        run_pack_download(session, work_dir, &verify, &[], on_progress).await?;
        tracing::info!(
            target: "theseus::vps::instances",
            %instance_id,
            repaired_count = *repaired_count,
            total_count = downloads.len(),
            fallback_mode = *fallback_mode,
            "Completed incremental modpack repair and remote verification"
        );
    }
    Ok(())
}

// Match one status byte to each local manifest entry. Never accept paths
// or download URLs from the remote report.
fn missing_pack_files(
    downloads: &[PackDownload],
    status: &str,
) -> Result<Vec<PackDownload>> {
    if status.len() != downloads.len()
        || !status.bytes().all(|b| matches!(b, b'0' | b'1'))
    {
        return Err(ErrorKind::OtherError(
            "Incomplete VPS download report".into(),
        )
        .as_error());
    }
    Ok(downloads
        .iter()
        .zip(status.bytes())
        .filter(|(_, b)| *b == b'0')
        .map(|(file, _)| file.clone())
        .collect())
}

fn pack_download_script(
    mut script: String,
    downloads: &[PackDownload],
    jar_name: &str,
    verify_only: bool,
) -> Result<String> {
    script.push_str(r#"
verify_pack_file() {
    if [ -n "$5" ] && [ "$(wc -c < "$1")" -ne "$5" ]; then
        echo "Size mismatch: $dest" >&2
        return 1
    fi
    for alg in sha512 sha1; do
        if [ "$alg" = sha512 ]; then expected=$3; else expected=$4; fi
        [ -n "$expected" ] || continue
        if command -v "$alg"sum >/dev/null 2>&1; then
            actual=$("$alg"sum "$1" | awk '{print $1}')
        else
            actual=$(openssl dgst "-$alg" "$1" | awk '{print $NF}')
        fi
        if [ "$actual" != "$expected" ]; then
            echo "Checksum mismatch: $dest" >&2
            return 1
        fi
    done
}
fetch_pack_file() {
    dest="./$1"
    url=$2
    if [ "$verify_only" = 1 ]; then
        verify_pack_file "$dest" "$url" "$3" "$4" "$5" || exit 54
        return
    fi
    mkdir -p -- "$(dirname -- "$dest")"
    if [ -e "$dest" ] || [ -L "$dest" ]; then
        echo "Duplicate destination: $dest" >&2
        exit 57
    fi
    part=$(mktemp "./.pack-part.XXXXXXXX")
    failed=0
    if command -v curl >/dev/null 2>&1; then
        curl -gfsSL --proto '=https' --proto-redir '=https' --retry 2 --connect-timeout 15 -o "$part" -- "$url" || failed=1
    elif command -v wget >/dev/null 2>&1 && wget --help 2>&1 | grep -q -- --https-only; then
        wget -q --https-only --max-redirect=10 -O "$part" -- "$url" || failed=1
    else
        failed=1
    fi
    if [ "$failed" = 0 ] && verify_pack_file "$part" "$url" "$3" "$4" "$5"; then
        mv -- "$part" "$dest"
        printf '1\n'
    else
        rm -f -- "$part"
        printf '0\n'
    fi
}
"#);
    script.push_str(if verify_only {
        "verify_only=1\n"
    } else {
        "verify_only=0\n"
    });
    for (index, file) in downloads.iter().enumerate() {
        if !verify_only {
            let _ = writeln!(script, "printf 'axolotl-file {index}\\n'");
        }
        validate_https_url(&file.url)?;
        if file.path == jar_name || file.path == "run.sh" {
            return Err(ErrorKind::InputError(format!(
                "Modpack file conflicts with server launcher: {}",
                file.path
            ))
            .as_error());
        }
        let integrity = &file.integrity;
        let sha512 = integrity
            .sha512
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let sha1 = integrity
            .sha1
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let size = integrity.size.map(|n| n.to_string()).unwrap_or_default();
        let _ = writeln!(
            script,
            "fetch_pack_file {} {} {} {} '{}'",
            shell_quote(&file.path)?,
            shell_quote(&file.url)?,
            shell_quote(&sha512)?,
            shell_quote(&sha1)?,
            size,
        );
    }
    Ok(script)
}

async fn run_pack_download(
    session: &VpsSession,
    work_dir: &str,
    script: &str,
    downloads: &[PackDownload],
    on_progress: &(dyn Fn(String) + Sync),
) -> Result<String> {
    let path = format!("{work_dir}/.axolotl-download-{}.sh", Uuid::new_v4());
    let sftp = session.open_sftp().await?;
    let mut output = sftp
        .open_with_flags(
            &path,
            OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
        )
        .await
        .map_err(|e| {
            ErrorKind::OtherError(format!("Cannot upload download script: {e}"))
                .as_error()
        })?;
    output
        .write_all(script.as_bytes())
        .await
        .map_err(|e| crate::util::io::IOError::with_path(e, &path))?;
    output
        .shutdown()
        .await
        .map_err(|e| crate::util::io::IOError::with_path(e, &path))?;
    drop(output);
    let command = format!("sh {}", shell_quote(&path)?);
    let mut status = String::new();
    let result = session
        .exec_streaming(
            &command,
            Duration::from_secs(3600),
            |line| {
                consume_pack_download_line(
                    &line,
                    downloads,
                    &mut status,
                    on_progress,
                );
                std::future::ready(())
            },
            std::future::pending(),
        )
        .await;
    let _ = sftp.remove_file(&path).await;
    let out = result?;
    if out.exit_code != 0 {
        let detail = out
            .stderr
            .lines()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        return Err(ErrorKind::OtherError(format!(
            "VPS modpack download failed (exit {}): {detail}",
            out.exit_code
        ))
        .as_error());
    }
    Ok(status)
}

fn consume_pack_download_line(
    line: &str,
    downloads: &[PackDownload],
    status: &mut String,
    mut on_progress: impl FnMut(String),
) {
    if let Some(index) = download_progress_index(line) {
        if let Some(file) = downloads.get(index) {
            on_progress(format!(
                "[{}/{}] VPS downloading {}",
                index + 1,
                downloads.len(),
                file.path
            ));
        }
    } else if status.len() <= downloads.len() {
        if matches!(line, "0" | "1") {
            status.push_str(line);
        } else {
            status.push('?');
        }
    }
}

fn download_progress_index(line: &str) -> Option<usize> {
    line.strip_prefix("axolotl-file ")?.parse().ok()
}

async fn upload_server_pack(
    session: &VpsSession,
    root: &std::path::Path,
    work_dir: &str,
) -> Result<()> {
    let sftp = session.open_sftp().await?;
    let mut pending = vec![(root.to_owned(), work_dir.to_owned())];
    while let Some((local, remote)) = pending.pop() {
        let mut entries = tokio::fs::read_dir(&local)
            .await
            .map_err(|e| crate::util::io::IOError::with_path(e, &local))?;
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| crate::util::io::IOError::with_path(e, &local))?
        {
            let path = entry.path();
            let name = entry.file_name().into_string().map_err(|_| {
                ErrorKind::InputError("Invalid pack filename".into()).as_error()
            })?;
            if local == root
                && matches!(name.as_str(), "eula.txt" | "axolotl-server.json")
            {
                continue;
            }
            let target = format!("{remote}/{name}");
            let kind = entry
                .file_type()
                .await
                .map_err(|e| crate::util::io::IOError::with_path(e, &path))?;
            if kind.is_dir() {
                if let Err(e) = sftp.create_dir(&target).await {
                    let existing = sftp.symlink_metadata(&target).await;
                    if !existing.is_ok_and(|m| m.is_dir() && !m.is_symlink()) {
                        return Err(ErrorKind::OtherError(format!(
                            "Cannot create pack directory {name}: {e}"
                        ))
                        .as_error());
                    }
                }
                pending.push((path, target));
            } else if kind.is_file() {
                match sftp.symlink_metadata(&target).await {
                    Ok(existing) => {
                        if existing.is_symlink() || existing.is_dir() {
                            return Err(ErrorKind::InputError(format!(
                                "Refusing to overwrite symlink or directory for pack file {name}"
                            ))
                            .as_error());
                        }
                    }
                    Err(russh_sftp::client::error::Error::Status(status))
                        if status.status_code == StatusCode::NoSuchFile => {}
                    Err(e) => {
                        return Err(ErrorKind::OtherError(format!(
                            "Cannot inspect pack destination {name}: {e}"
                        ))
                        .as_error());
                    }
                }
                let mut input =
                    tokio::fs::File::open(&path).await.map_err(|e| {
                        crate::util::io::IOError::with_path(e, &path)
                    })?;
                let mut output = sftp
                    .open_with_flags(
                        &target,
                        OpenFlags::CREATE
                            | OpenFlags::TRUNCATE
                            | OpenFlags::WRITE,
                    )
                    .await
                    .map_err(|e| {
                        ErrorKind::OtherError(format!(
                            "Cannot write pack file {name}: {e}"
                        ))
                        .as_error()
                    })?;
                tokio::io::copy(&mut input, &mut output).await.map_err(
                    |e| crate::util::io::IOError::with_path(e, &path),
                )?;
                output.shutdown().await.map_err(|e| {
                    crate::util::io::IOError::with_path(e, &path)
                })?;
            }
        }
    }
    Ok(())
}

pub(crate) async fn update_instance(
    data: &Handle,
    node: &VpsNodeRecord,
    mut instance: VpsInstance,
    req: VpsInstanceUpdateRequest,
) -> Result<VpsInstance> {
    let previous_port = instance.port;
    let mut name_changed = false;
    if let Some(name) = req.name.as_deref().map(str::trim)
        && !name.is_empty()
        && name != instance.name
    {
        instance.name = name.to_string();
        name_changed = true;
    }
    let mut runtime_changed = false;
    if let Some(java_path) = req.java_path.as_deref().map(str::trim)
        && java_path.starts_with('/')
        && java_path != instance.java_path
    {
        instance.java_path = java_path.to_string();
        runtime_changed = true;
    }
    if let Some(memory_mb) = req.memory_mb {
        if !(256..=131_072).contains(&memory_mb) {
            return Err(ErrorKind::InputError(
                "Memory allocation must be between 256 MB and 131072 MB"
                    .to_string(),
            )
            .as_error());
        }
        if memory_mb != instance.memory_mb {
            instance.memory_mb = memory_mb;
            runtime_changed = true;
        }
    }
    if let Some(jvm_args) = req.jvm_args
        && jvm_args != instance.jvm_args
    {
        instance.jvm_args = jvm_args;
        runtime_changed = true;
    }
    let mut port_changed = false;
    if let Some(port) = req.port {
        if port == 0 {
            return Err(ErrorKind::InputError(
                "Server port must be between 1 and 65535".to_string(),
            )
            .as_error());
        }
        if port != previous_port {
            instance.port = port;
            port_changed = true;
        }
    }
    instance.updated_at = Utc::now().timestamp();

    // Incremental update (#08, #10):
    // - Explicit port change MUST atomically update remote server.properties
    //   (without touching eula.txt or any user server.properties.bak) and
    //   propagate errors before persisting locally.
    // - Pure rename or local runtime-parameter edits NEVER rewrite eula.txt or
    //   server.properties; if connected and axolotl-server.json already exists,
    //   sync the manifest and propagate write failures.
    if port_changed {
        let session = get_or_connect_session(data, node).await?;
        update_remote_instance_config(&session, &instance, true).await?;
    } else if (name_changed || runtime_changed)
        && crate::api::vps::ssh::get_connection_state(&node.id)
            == crate::api::vps::types::VpsConnectionState::Connected
    {
        let session = get_or_connect_session(data, node).await?;
        update_remote_instance_config(&session, &instance, false).await?;
    }

    let updated = store::update_instance_existing(data, &instance).await?;
    if !updated {
        return Err(ErrorKind::InputError(format!(
            "VPS instance '{}' no longer exists",
            instance.id
        ))
        .as_error());
    }
    Ok(instance)
}

fn has_nested_managed_child(
    target_dir: &str,
    target_id: &str,
    siblings: &[VpsInstance],
) -> Option<String> {
    let norm_target = target_dir.trim_end_matches('/');
    let prefix = format!("{norm_target}/");
    siblings.iter().find_map(|other| {
        if other.id == target_id {
            return None;
        }
        let other_dir = other.work_dir.trim_end_matches('/');
        if other_dir == norm_target || other_dir.starts_with(&prefix) {
            Some(format!("{} ({})", other.name, other_dir))
        } else {
            None
        }
    })
}

pub(super) async fn check_managed_children(
    data: &Handle,
    instance: &VpsInstance,
    target_dir: &str,
) -> Result<()> {
    let siblings =
        store::list_instances_for_node(data, &instance.node_id).await?;
    if let Some(child) =
        has_nested_managed_child(target_dir, &instance.id, &siblings)
    {
        return Err(ErrorKind::InputError(format!(
            "Cannot remove '{target_dir}' because it contains a managed instance: {child}. Unmanage or destroy it first."
        )).as_error());
    }
    Ok(())
}

pub(crate) async fn delete_instance(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    delete_remote_files: bool,
) -> Result<()> {
    // Unmanage mode: detach the instance from Axolotl without stopping any
    // remote process or touching any remote files (works even when offline).
    if !delete_remote_files {
        tracing::info!(
            target: "theseus::vps::instances",
            node_id = %node.id,
            instance_id = %instance.id,
            "Detached remote instance from Axolotl management (remote files preserved)"
        );
        return store::delete_instance(data, &instance.id).await;
    }

    // Destroy mode (#36): validate path, check nested managed child instances,
    // and verify remote directory boundaries BEFORE stopping any process.
    let normalized_dir = validate_destroyable_work_dir(&instance.work_dir)?;
    check_managed_children(data, instance, &normalized_dir).await?;

    let session = get_or_connect_session(data, node).await?;
    let quoted_dir = shell_quote(&normalized_dir)?;
    let quoted_id = shell_quote(&validate_instance_id(&instance.id)?)?;
    let quoted_jar = shell_quote(&instance.jar_name)?;

    // Pre-kill safety verification (#36): never stop a process for a directory
    // that would fail canonical/safety/marker checks anyway.
    let precheck_out = session
        .exec_bounded(
            &format!(
                r#"
set -e
DIR={quoted_dir}
HOME_DIR=$(readlink -f -- "$HOME" 2>/dev/null || printf '%s' "$HOME")
ROOT="$HOME_DIR/axolotl-servers"
if [ -L "$DIR" ]; then
    echo "UNSAFE_SYMLINK_INSTANCE_DIRECTORY" >&2
    exit 1
fi
if [ -e "$DIR" ]; then
    if [ ! -d "$DIR" ]; then
        echo "NOT_A_DIRECTORY" >&2
        exit 1
    fi
    RESOLVED=$(readlink -f -- "$DIR")
    if [ -z "$RESOLVED" ] || [ "$RESOLVED" != "$DIR" ]; then
        echo "UNSAFE_CANONICAL_PATH_MISMATCH" >&2
        exit 1
    fi
    case "$RESOLVED" in
        /|/root|/home|/opt|/srv|/var|/var/games|/etc|/usr|/bin|/sbin|/lib|/lib64|/boot|/dev|/proc|/sys|/tmp|/run|/mnt|/media)
            echo "UNSAFE_SYSTEM_DIRECTORY" >&2
            exit 1
            ;;
    esac
    if [ "$RESOLVED" = "$HOME_DIR" ] || [ "$RESOLVED" = "$ROOT" ]; then
        echo "UNSAFE_HOME_DIRECTORY" >&2
        exit 1
    fi
    if [ "$RESOLVED" != "$ROOT"/{quoted_id} ]; then
        if [ ! -f "$RESOLVED/server.properties" ] &&
           [ ! -f "$RESOLVED/eula.txt" ] &&
           [ ! -f "$RESOLVED/instance.pid" ] &&
           [ ! -f "$RESOLVED/.axolotl-status.json" ] &&
           [ ! -f "$RESOLVED/run.sh" ] &&
           [ ! -f "$RESOLVED"/{quoted_jar} ]; then
            echo "UNSAFE_NON_MINECRAFT_DIRECTORY" >&2
            exit 1
        fi
    fi
fi
"#
            ),
            INSTANCE_OP_TIMEOUT,
        )
        .await?;
    if precheck_out.exit_code != 0 {
        return Err(ErrorKind::InputError(format!(
            "Refusing to destroy remote instance directory (exit {}): {}",
            precheck_out.exit_code,
            precheck_out.stderr.trim()
        ))
        .as_error());
    }

    kill_instance_with_session(&session, node, instance).await?;

    // Re-check nested child instances right before rm -rf in case another
    // instance was imported concurrently (#36).
    check_managed_children(data, instance, &normalized_dir).await?;

    let rm_out = session
        .exec_bounded(
            &format!(
                r#"
set -e
DIR={quoted_dir}
HOME_DIR=$(readlink -f -- "$HOME" 2>/dev/null || printf '%s' "$HOME")
ROOT="$HOME_DIR/axolotl-servers"
if [ -L "$DIR" ]; then
    echo "UNSAFE_SYMLINK_INSTANCE_DIRECTORY" >&2
    exit 1
fi
if [ -e "$DIR" ]; then
    if [ ! -d "$DIR" ]; then
        echo "NOT_A_DIRECTORY" >&2
        exit 1
    fi
    RESOLVED=$(readlink -f -- "$DIR")
    if [ -z "$RESOLVED" ] || [ "$RESOLVED" != "$DIR" ]; then
        echo "UNSAFE_CANONICAL_PATH_MISMATCH" >&2
        exit 1
    fi
    case "$RESOLVED" in
        /|/root|/home|/opt|/srv|/var|/var/games|/etc|/usr|/bin|/sbin|/lib|/lib64|/boot|/dev|/proc|/sys|/tmp|/run|/mnt|/media)
            echo "UNSAFE_SYSTEM_DIRECTORY" >&2
            exit 1
            ;;
    esac
    if [ "$RESOLVED" = "$HOME_DIR" ] || [ "$RESOLVED" = "$ROOT" ]; then
        echo "UNSAFE_HOME_DIRECTORY" >&2
        exit 1
    fi
    # Refuse to delete while any external Java process (exact or uncertain) is still associated with this directory.
    {EXTERNAL_JAVA_HELPERS_SH}
    find_external_java_for_dir "$RESOLVED"
    if [ -n "$EXT_PID" ]; then
        echo "EXTERNAL_PROCESS_STILL_RUNNING:$EXT_PID" >&2
        exit 1
    fi
    if [ "$RESOLVED" != "$ROOT"/{quoted_id} ]; then
        # For adopted external directories, require at least one Minecraft server marker.
        if [ ! -f "$RESOLVED/server.properties" ] &&
           [ ! -f "$RESOLVED/eula.txt" ] &&
           [ ! -f "$RESOLVED/instance.pid" ] &&
           [ ! -f "$RESOLVED/.axolotl-status.json" ] &&
           [ ! -f "$RESOLVED/run.sh" ] &&
           [ ! -f "$RESOLVED"/{quoted_jar} ]; then
            echo "UNSAFE_NON_MINECRAFT_DIRECTORY" >&2
            exit 1
        fi
    fi
    rm -rf -- "$RESOLVED"
fi
[ ! -e "$DIR" ] && [ ! -L "$DIR" ]
"#
            ),
            INSTANCE_OP_TIMEOUT,
        )
        .await?;
    if rm_out.exit_code != 0 {
        return Err(ErrorKind::OtherError(format!(
            "Failed to destroy remote instance directory (exit {}): {}",
            rm_out.exit_code,
            rm_out.stderr.trim()
        ))
        .as_error());
    }

    tracing::info!(
        target: "theseus::vps::instances",
        node_id = %node.id,
        instance_id = %instance.id,
        "Destroyed remote instance directory and removed management record"
    );
    store::delete_instance(data, &instance.id).await
}

pub(crate) async fn start_instance(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
) -> Result<()> {
    if node.keepalive_backend == VpsKeepaliveBackend::None {
        return Err(ErrorKind::InputError(
            "No keepalive backend (tmux / screen / systemd linger) is installed on this VPS. Please install tmux first."
                .to_string(),
        )
        .as_error());
    }

    let session = get_or_connect_session(data, node).await?;

    // Guard against double-starting an instance whose directory already hosts
    // an active external Java process (e.g. imported while running in systemd/MCSM/screen),
    // and fail fast when the current SSH user lacks write permission to work_dir.
    let quoted_dir = shell_quote(&instance.work_dir)?;
    let conflict_check = session
        .exec_bounded(
            &format!(
                r#"
{EXTERNAL_JAVA_HELPERS_SH}
WORKDIR=$(readlink -f -- {quoted_dir} 2>/dev/null || printf '%s' {quoted_dir})
if [ -n "$WORKDIR" ]; then
    find_external_java_for_dir "$WORKDIR"
    if [ -n "$EXT_PID" ]; then
        printf 'AXL_RUNNING_PID=%s\n' "$EXT_PID"
        exit 0
    fi
    if [ ! -w "$WORKDIR" ]; then
        printf 'AXL_READONLY_DIR=1\n'
        exit 0
    fi
fi
"#
            ),
            INSTANCE_OP_TIMEOUT,
        )
        .await?;
    if let Some(pid) = conflict_check
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix("AXL_RUNNING_PID="))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Err(ErrorKind::InputError(format!(
            "VPS_ERR_ALREADY_RUNNING:{pid}:{}",
            instance.work_dir
        ))
        .as_error());
    }
    if conflict_check
        .stdout
        .lines()
        .any(|line| line.trim() == "AXL_READONLY_DIR=1")
    {
        return Err(ErrorKind::InputError(format!(
            "VPS_ERR_READONLY_DIR:{}",
            instance.work_dir
        ))
        .as_error());
    }

    ensure_wrapper_script(&session).await?;

    let sess_name = format!("axl-{}", instance.id);
    let quoted_sess = shell_quote(&sess_name)?;
    let quoted_java = shell_quote(&instance.java_path)?;
    let quoted_jar = shell_quote(&instance.jar_name)?;
    let mem_str = instance.memory_mb.to_string();

    let mut extra_args = String::new();
    for arg in &instance.jvm_args {
        let trimmed = arg.trim();
        if !trimmed.is_empty() {
            extra_args.push(' ');
            extra_args.push_str(&shell_quote(trimmed)?);
        }
    }

    let wrapper_call = format!(
        "\"$HOME/.axolotl/bin/run-instance.sh\" {quoted_dir} {quoted_java} {mem_str} {quoted_jar}{extra_args}"
    );

    let start_cmd = match node.keepalive_backend {
        VpsKeepaliveBackend::Tmux => {
            let quoted_inner = shell_quote(&wrapper_call)?;
            format!(
                "if tmux has-session -t {quoted_sess} 2>/dev/null; then exit 0; fi; tmux new-session -d -s {quoted_sess} sh -c {quoted_inner}"
            )
        }
        VpsKeepaliveBackend::SystemdUser => {
            let quoted_inner = shell_quote(&wrapper_call)?;
            format!(
                "XDG_RUNTIME_DIR=\"${{XDG_RUNTIME_DIR:-/run/user/$(id -u)}}\"; export XDG_RUNTIME_DIR; if systemctl --user is-active --quiet {quoted_sess}.service 2>/dev/null; then exit 0; fi; systemctl --user reset-failed {quoted_sess}.service 2>/dev/null || true; systemd-run --user --collect --unit={quoted_sess} --working-directory={quoted_dir} sh -c {quoted_inner}"
            )
        }
        VpsKeepaliveBackend::Screen => {
            let quoted_inner = shell_quote(&wrapper_call)?;
            let quoted_suffix = shell_quote(&format!(".{sess_name}"))?;
            format!(
                "if screen -ls 2>/dev/null | awk -v s={quoted_suffix} 'index($1, s) == length($1) - length(s) + 1 && length($1) > length(s) {{ found=1 }} END {{ exit !found }}'; then exit 0; fi; screen -dmS {quoted_sess} sh -c {quoted_inner}"
            )
        }
        VpsKeepaliveBackend::None => unreachable!(),
    };

    let out = session
        .exec_bounded(&start_cmd, INSTANCE_OP_TIMEOUT)
        .await?;
    if out.exit_code != 0 {
        return Err(ErrorKind::OtherError(format!(
            "Failed to start remote instance (exit {}): {}",
            out.exit_code,
            out.stderr.trim()
        ))
        .as_error());
    }
    tracing::info!(
        target: "theseus::vps::instances",
        node_id = %node.id,
        instance_id = %instance.id,
        keepalive = node.keepalive_backend.as_str(),
        "Started remote Minecraft server instance"
    );
    Ok(())
}

pub(crate) async fn stop_instance(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
) -> Result<()> {
    let session = get_or_connect_session(data, node).await?;
    let quoted_dir = shell_quote(&instance.work_dir)?;
    let read_instance_process = read_instance_process_script();
    let cmd = format!(
        r#"
WORKDIR={quoted_dir}
PIDFILE="$WORKDIR/instance.pid"
PID=""
if [ -f "$PIDFILE" ]; then
    {read_instance_process}
fi
if [ -n "$PID" ] && [ -p "$WORKDIR/stdin.pipe" ]; then
    # Bounded FIFO write (#06): never hang indefinitely if a stale pipe has no reader.
    if command -v timeout >/dev/null 2>&1; then
        if timeout 3 sh -c 'printf "stop\n" > "$1"' _ "$WORKDIR/stdin.pipe" 2>/dev/null; then
            exit 0
        fi
        echo "STALE_STDIN_PIPE_NO_READER" >&2
        exit 42
    else
        ( printf 'stop\n' > "$WORKDIR/stdin.pipe" ) &
        WP=$!
        I=0
        while kill -0 "$WP" 2>/dev/null; do
            if [ "$I" -ge 6 ]; then
                kill -9 "$WP" 2>/dev/null || true
                wait "$WP" 2>/dev/null || true
                echo "STALE_STDIN_PIPE_NO_READER" >&2
                exit 42
            fi
            sleep 0.5
            I=$((I + 1))
        done
        wait "$WP"
        exit $?
    fi
fi
{EXTERNAL_JAVA_HELPERS_SH}
find_external_java_for_dir "$WORKDIR"
if [ -n "$EXT_PID" ]; then
    # Only signal an external process when attribution is exact and unambiguous (#23).
    if [ "$EXT_CONFIDENCE" != "exact" ] || [ "$EXT_MATCH_COUNT" != "1" ]; then
        printf 'EXTERNAL_PROCESS_AMBIGUOUS:%s:%s\n' "$EXT_PID" "$EXT_CONFIDENCE" >&2
        exit 44
    fi
    if [ -n "$EXT_UNIT" ] && command -v systemctl >/dev/null 2>&1; then
        if systemctl stop "$EXT_UNIT" 2>/dev/null; then
            exit 0
        fi
    fi
    if kill -TERM "$EXT_PID" 2>/dev/null; then
        exit 0
    fi
    if [ -n "$EXT_UNIT" ]; then
        printf 'EXTERNAL_STOP_DENIED:%s:%s\n' "$EXT_PID" "$EXT_UNIT" >&2
    else
        printf 'EXTERNAL_STOP_DENIED:%s:\n' "$EXT_PID" >&2
    fi
    exit 43
fi
if [ -p "$WORKDIR/stdin.pipe" ] && [ -z "$PID" ]; then
    # Clean up stale FIFO left behind by an exited managed server (#06).
    rm -f -- "$WORKDIR/stdin.pipe" 2>/dev/null || true
    echo "STALE_STDIN_PIPE_NO_READER" >&2
    exit 42
fi
"#
    );
    let out = session.exec_bounded(&cmd, INSTANCE_OP_TIMEOUT).await?;
    if out.exit_code == 42 {
        return Err(ErrorKind::InputError(
            "Server console pipe has no active reader (process already exited or hung); use Force Kill if the process is still alive."
                .to_string(),
        )
        .as_error());
    }
    if out.exit_code == 44 {
        return Err(ErrorKind::InputError(
            "Cannot stop this instance automatically because external process ownership is ambiguous. Stop the server directly on the VPS."
                .to_string(),
        )
        .as_error());
    }
    if out.exit_code == 43 {
        let detail = out.stderr.trim();
        let parts: Vec<&str> = detail.split(':').collect();
        let pid_str = parts.get(1).copied().unwrap_or("");
        let unit_str = parts.get(2).copied().unwrap_or("");
        return Err(ErrorKind::InputError(format!(
            "VPS_ERR_EXTERNAL_STOP_DENIED:{pid_str}:{unit_str}"
        ))
        .as_error());
    }
    if out.exit_code != 0 {
        return Err(ErrorKind::OtherError(format!(
            "Failed to stop remote instance (exit {}): {}",
            out.exit_code,
            out.stderr.trim()
        ))
        .as_error());
    }
    Ok(())
}

pub(crate) async fn kill_instance(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
) -> Result<()> {
    let session = get_or_connect_session(data, node).await?;
    kill_instance_with_session(&session, node, instance).await
}

async fn kill_instance_with_session(
    session: &VpsSession,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
) -> Result<()> {
    let script = build_kill_instance_script(node.keepalive_backend, instance)?;
    let out = session.exec_bounded(&script, INSTANCE_OP_TIMEOUT).await?;
    if out.exit_code == 44 {
        return Err(ErrorKind::InputError(
            "Cannot force-kill this instance automatically because external process ownership is ambiguous. Stop the server directly on the VPS."
                .to_string(),
        )
        .as_error());
    }
    if out.exit_code == 43 {
        let detail = out.stderr.trim();
        let parts: Vec<&str> = detail.split(':').collect();
        let pid_str = parts.get(1).copied().unwrap_or("");
        let unit_str = parts.get(2).copied().unwrap_or("");
        return Err(ErrorKind::InputError(format!(
            "VPS_ERR_EXTERNAL_KILL_DENIED:{pid_str}:{unit_str}"
        ))
        .as_error());
    }
    if out.exit_code != 0 {
        return Err(ErrorKind::OtherError(format!(
            "Failed to stop remote instance (exit {}): {}",
            out.exit_code,
            out.stderr.trim()
        ))
        .as_error());
    }
    Ok(())
}

fn build_kill_instance_script(
    keepalive_backend: VpsKeepaliveBackend,
    instance: &VpsInstance,
) -> Result<String> {
    let sess_name = format!("axl-{}", instance.id);
    let quoted_sess = shell_quote(&sess_name)?;
    let quoted_dir = shell_quote(&instance.work_dir)?;
    let backend_kill = match keepalive_backend {
        VpsKeepaliveBackend::Tmux => {
            format!(
                "if tmux has-session -t {quoted_sess} 2>/dev/null; then tmux kill-session -t {quoted_sess} 2>/dev/null || ! tmux has-session -t {quoted_sess} 2>/dev/null || exit 1; fi"
            )
        }
        VpsKeepaliveBackend::SystemdUser => {
            format!(
                "XDG_RUNTIME_DIR=\"${{XDG_RUNTIME_DIR:-/run/user/$(id -u)}}\"; export XDG_RUNTIME_DIR; if systemctl --user is-active --quiet {quoted_sess}.service 2>/dev/null; then systemctl --user stop {quoted_sess}.service || ! systemctl --user is-active --quiet {quoted_sess}.service 2>/dev/null || exit 1; fi; systemctl --user reset-failed {quoted_sess}.service 2>/dev/null || true"
            )
        }
        VpsKeepaliveBackend::Screen => {
            let quoted_suffix = shell_quote(&format!(".{sess_name}"))?;
            format!(
                "for SID in $(screen -ls 2>/dev/null | awk -v s={quoted_suffix} 'index($1, s) == length($1) - length(s) + 1 && length($1) > length(s) {{ print $1 }}'); do screen -S \"$SID\" -X quit 2>/dev/null || true; done"
            )
        }
        VpsKeepaliveBackend::None => String::new(),
    };
    let read_instance_process = read_instance_process_script();
    Ok(format!(
        r#"
set -u
{backend_kill}
WORKDIR={quoted_dir}
PIDFILE="$WORKDIR/instance.pid"
if [ -f "$PIDFILE" ]; then
    {read_instance_process}
    if [ -n "$PID" ]; then
        if [ -z "$RECORDED_BOOT_ID" ] || [ -z "$RECORDED_START_TICKS" ]; then
            # Older launchers wrote only a PID. The service manager above was
            # still used, but an unverified surviving PID must not be signalled.
            echo "INSTANCE_PROCESS_IDENTITY_UNAVAILABLE" >&2
            exit 1
        fi
        if ! kill -9 "$PID" 2>/dev/null && kill -0 "$PID" 2>/dev/null; then
            echo "FAILED_TO_KILL_PID:$PID" >&2
            exit 1
        fi
    fi
    rm -f -- "$PIDFILE" "$WORKDIR/stdin.pipe"
else
    {EXTERNAL_JAVA_HELPERS_SH}
    find_external_java_for_dir "$WORKDIR"
    if [ -n "$EXT_PID" ]; then
        if [ "$EXT_CONFIDENCE" != "exact" ] || [ "$EXT_MATCH_COUNT" != "1" ]; then
            printf 'EXTERNAL_PROCESS_AMBIGUOUS:%s:%s\n' "$EXT_PID" "$EXT_CONFIDENCE" >&2
            exit 44
        fi
        if [ -n "$EXT_UNIT" ] && command -v systemctl >/dev/null 2>&1; then
            if systemctl stop "$EXT_UNIT" 2>/dev/null; then
                exit 0
            fi
        fi
        if kill -9 "$EXT_PID" 2>/dev/null; then
            exit 0
        fi
        if [ -n "$EXT_UNIT" ]; then
            printf 'EXTERNAL_KILL_DENIED:%s:%s\n' "$EXT_PID" "$EXT_UNIT" >&2
        else
            printf 'EXTERNAL_KILL_DENIED:%s:\n' "$EXT_PID" >&2
        fi
        exit 43
    fi
fi
"#
    ))
}

pub(crate) fn read_instance_process_script() -> String {
    format!(
        r#"
PID=""
CANDIDATE=""
RECORDED_BOOT_ID=""
RECORDED_START_TICKS=""
EXTRA=""
read -r CANDIDATE RECORDED_BOOT_ID RECORDED_START_TICKS EXTRA < "$PIDFILE" || true
case "$CANDIDATE" in
    ''|*[!0-9]*) CANDIDATE="" ;;
esac
if [ -n "$CANDIDATE" ] && [ "$CANDIDATE" -gt 1 ] 2>/dev/null && [ -z "$EXTRA" ]; then
    EXPECTED_CWD=$(readlink -f -- "$WORKDIR" 2>/dev/null || true)
    PROC_CWD=$(readlink -f -- "/proc/$CANDIDATE/cwd" 2>/dev/null || true)
    if [ -n "$EXPECTED_CWD" ] && [ "$PROC_CWD" = "$EXPECTED_CWD" ]; then
        if [ -z "$RECORDED_BOOT_ID" ] && [ -z "$RECORDED_START_TICKS" ]; then
            PID="$CANDIDATE"
        else
            BOOT_ID=$(cat /proc/sys/kernel/random/boot_id 2>/dev/null || true)
            START_TICKS=$({PROC_START_TICKS} "/proc/$CANDIDATE/stat" 2>/dev/null || true)
            if [ -n "$BOOT_ID" ] && [ "$BOOT_ID" = "$RECORDED_BOOT_ID" ] &&
               [ -n "$START_TICKS" ] && [ "$START_TICKS" = "$RECORDED_START_TICKS" ]; then
                PID="$CANDIDATE"
            fi
        fi
    fi
fi
"#
    )
}

pub(crate) const EXTERNAL_JAVA_HELPERS_SH: &str = r#"
parse_xmx_token() {
    case "$1" in
        -Xmx*[gG])
            NUM=$(printf '%s' "$1" | sed 's/^-Xmx//; s/[gG]$//')
            case "$NUM" in ''|*[!0-9]*) return 0 ;; esac
            printf '%s' "$((NUM * 1024))"
            ;;
        -Xmx*[mM])
            NUM=$(printf '%s' "$1" | sed 's/^-Xmx//; s/[mM]$//')
            case "$NUM" in ''|*[!0-9]*) return 0 ;; esac
            printf '%s' "$NUM"
            ;;
    esac
}

extract_xmx_from_text() {
    TOK=$(printf '%s\n' "$1" | tr ' \t\r' '\n' | grep -m1 -E '^-Xmx[0-9]+[mMgG]$' || true)
    if [ -n "$TOK" ]; then
        parse_xmx_token "$TOK"
    fi
}

extract_xmx_from_jvm_args_file() {
    F="$1"
    [ -r "$F" ] || return 0
    TOK=$(sed 's/#.*$//' "$F" 2>/dev/null | tr ' \t\r' '\n' | grep -m1 -E '^-Xmx[0-9]+[mMgG]$' || true)
    if [ -n "$TOK" ]; then
        parse_xmx_token "$TOK"
    fi
}

extract_java_from_systemd_show() {
    SHOW_OUT="$1"
    J=$(printf '%s\n' "$SHOW_OUT" | sed -n 's/^ExecStart=.*path=\([^ ;]*\/java[0-9]*\) .*/\1/p' | head -n 1 || true)
    if [ -n "$J" ] && [ -x "$J" ]; then
        printf '%s' "$J"
        return 0
    fi
    J=$(printf '%s\n' "$SHOW_OUT" | sed -n 's/^ExecStart=.*argv\[\]=\([^ ;]*\/java[0-9]*\) .*/\1/p' | head -n 1 || true)
    if [ -n "$J" ] && [ -x "$J" ]; then
        printf '%s' "$J"
        return 0
    fi
    JH=$(printf '%s\n' "$SHOW_OUT" | sed -n 's/^Environment=//p' | tr ' ' '\n' | sed -n 's/^JAVA_HOME=//p' | head -n 1 || true)
    if [ -n "$JH" ] && [ -x "$JH/bin/java" ]; then
        printf '%s' "$JH/bin/java"
        return 0
    fi
    ENV_PATH=$(printf '%s\n' "$SHOW_OUT" | sed -n 's/^Environment=//p' | tr ' ' '\n' | sed -n 's/^PATH=//p' | head -n 1 || true)
    if [ -n "$ENV_PATH" ]; then
        OLD_IFS="$IFS"
        IFS=':'
        for PD in $ENV_PATH; do
            if [ -n "$PD" ] && [ -x "$PD/java" ]; then
                IFS="$OLD_IFS"
                printf '%s' "$PD/java"
                return 0
            fi
        done
        IFS="$OLD_IFS"
    fi
}

extract_java_from_unit_file() {
    UF="$1"
    [ -r "$UF" ] || return 0
    J=$(sed -n 's/^[[:space:]]*ExecStart[[:space:]]*=[[:space:]]*-\?\([^[:space:]]*\/java[0-9]*\)\([[:space:]].*\)\?$/\1/p' "$UF" 2>/dev/null | head -n 1 || true)
    if [ -n "$J" ] && [ -x "$J" ]; then
        printf '%s' "$J"
        return 0
    fi
    JH=$(sed -n 's/^[[:space:]]*Environment[[:space:]]*=[[:space:]]*"\?JAVA_HOME=\([^"[:space:]]*\).*/\1/p' "$UF" 2>/dev/null | head -n 1 || true)
    if [ -n "$JH" ] && [ -x "$JH/bin/java" ]; then
        printf '%s' "$JH/bin/java"
        return 0
    fi
}

extract_java_from_script_file() {
    SF="$1"
    [ -r "$SF" ] || return 0
    J=$(sed 's/#.*$//' "$SF" 2>/dev/null | tr ' \t\r"'"'" '\n' | grep -m1 -E '^/.*/java[0-9]*$' || true)
    if [ -n "$J" ] && [ -x "$J" ]; then
        printf '%s' "$J"
        return 0
    fi
}

is_port_listening_local() {
    CHK_PORT="$1"
    [ -n "$CHK_PORT" ] || return 1
    if command -v ss >/dev/null 2>&1; then
        ss -tln 2>/dev/null | grep -Eq "[:.]${CHK_PORT}([[:space:]]|$)"
        return $?
    fi
    return 0
}

find_external_java_for_dir() {
    EXT_PID=""
    EXT_UNIT=""
    EXT_MEM_BYTES=""
    EXT_JAVA=""
    EXT_XMX_MB=""
    EXT_CONFIDENCE=""
    EXT_MATCH_COUNT=0
    T_DIR=$(readlink -f -- "$1" 2>/dev/null || printf '%s' "$1")
    [ -n "$T_DIR" ] && [ -d "$T_DIR" ] || return 0
    T_DIR_UID=$(stat -c '%u' -- "$T_DIR" 2>/dev/null || true)

    for P in /proc/[0-9]*; do
        [ -d "$P" ] || continue
        P_CMD=$(tr '\0' '\n' < "$P/cmdline" 2>/dev/null || true)
        [ -n "$P_CMD" ] || continue
        JAVA_ARG=$(printf '%s\n' "$P_CMD" | sed -n '1p')
        JAVA_BN=$(basename -- "$JAVA_ARG" 2>/dev/null || printf '%s' "$JAVA_ARG")
        case "$JAVA_BN" in
            java|java[0-9]*) ;;
            *) continue ;;
        esac

        MATCH=0
        MATCH_CONF=""
        M_UNIT=""
        M_SHOW=""

        # 1. Exact CWD check (authoritative when readable: same user or root).
        # If /proc/$P/cwd IS readable and points to a DIFFERENT directory, NEVER
        # let cmdline/heuristic checks override it (#23).
        P_CWD=$(readlink -f -- "$P/cwd" 2>/dev/null || true)
        if [ -n "$P_CWD" ]; then
            if [ "$P_CWD" = "$T_DIR" ]; then
                MATCH=1
                MATCH_CONF="exact"
            else
                continue
            fi
        fi

        # 2. Cross-user systemd cgroup -> systemctl show WorkingDirectory (exact).
        if [ "$MATCH" -eq 0 ] && [ -z "$P_CWD" ]; then
            M_UNIT=$(sed -n 's|.*/\([^/]*\.service\)$|\1|p' "$P/cgroup" 2>/dev/null | head -n 1 || true)
            if [ -n "$M_UNIT" ] && command -v systemctl >/dev/null 2>&1; then
                M_SHOW=$(systemctl show "$M_UNIT" --no-pager -p WorkingDirectory -p Environment -p ExecStart -p MemoryCurrent 2>/dev/null || true)
                U_WD=$(printf '%s\n' "$M_SHOW" | sed -n 's/^WorkingDirectory=//p' | head -n 1 || true)
                if [ -n "$U_WD" ]; then
                    U_WD_C=$(readlink -f -- "$U_WD" 2>/dev/null || printf '%s' "$U_WD")
                    if [ "$U_WD_C" = "$T_DIR" ]; then
                        MATCH=1
                        MATCH_CONF="exact"
                    else
                        # Explicit systemd WorkingDirectory belongs to a different directory.
                        continue
                    fi
                fi
            fi
        fi

        # 3. Cross-user absolute launch target (-jar /path or @/path) inside target directory (#23).
        # Deliberately ignores arbitrary -D property arguments to prevent cross-dir false matches.
        if [ "$MATCH" -eq 0 ] && [ -z "$P_CWD" ]; then
            PREV_ABS=""
            while IFS= read -r ARG; do
                [ -n "$ARG" ] || continue
                if [ "$PREV_ABS" = "-jar" ]; then
                    case "$ARG" in
                        "$T_DIR"/*)
                            MATCH=1
                            MATCH_CONF="exact"
                            break
                            ;;
                    esac
                fi
                case "$ARG" in
                    @"$T_DIR"/*)
                        MATCH=1
                        MATCH_CONF="exact"
                        break
                        ;;
                esac
                PREV_ABS="$ARG"
            done <<EOF_EXT_ARGS
$(printf '%s\n' "$P_CMD" | sed '1d')
EOF_EXT_ARGS
        fi

        # 4. Cross-user non-systemd speculative fallback (display-only: heuristic, NEVER exact) (#23).
        if [ "$MATCH" -eq 0 ] && [ -z "$P_CWD" ] && [ -n "$T_DIR_UID" ]; then
            P_UID=$(awk '/^Uid:/{print $2; exit}' "$P/status" 2>/dev/null || true)
            if [ -n "$P_UID" ] && [ "$P_UID" = "$T_DIR_UID" ]; then
                PREV_ARG=""
                while IFS= read -r ARG; do
                    [ -n "$ARG" ] || continue
                    case "$ARG" in
                        @*/*)
                            REL="${ARG#@}"
                            case "$REL" in
                                /*) ;;
                                *)
                                    if [ -f "$T_DIR/$REL" ]; then
                                        MATCH=1
                                        MATCH_CONF="heuristic"
                                        break
                                    fi
                                    ;;
                            esac
                            ;;
                    esac
                    if [ "$PREV_ARG" = "-jar" ]; then
                        case "$ARG" in
                            /*) ;;
                            *)
                                if [ -f "$T_DIR/$ARG" ]; then
                                    T_PORT="25565"
                                    if [ -r "$T_DIR/server.properties" ]; then
                                        P_VAL=$(awk -F '=' '/^[[:space:]]*server-port[[:space:]]*=/{gsub(/[^0-9]/, "", $2); print $2; exit}' "$T_DIR/server.properties" 2>/dev/null || true)
                                        [ -n "$P_VAL" ] && T_PORT="$P_VAL"
                                    fi
                                    if is_port_listening_local "$T_PORT"; then
                                        MATCH=1
                                        MATCH_CONF="heuristic"
                                        break
                                    fi
                                fi
                                ;;
                        esac
                    fi
                    PREV_ARG="$ARG"
                done <<EOF_REL_ARGS
$(printf '%s\n' "$P_CMD" | sed '1d')
EOF_REL_ARGS
            fi
        fi

        if [ "$MATCH" -eq 1 ]; then
            EXT_MATCH_COUNT=$((EXT_MATCH_COUNT + 1))
            # Prefer an exact match over an earlier heuristic match.
            if [ -z "$EXT_PID" ] || { [ "$EXT_CONFIDENCE" != "exact" ] && [ "$MATCH_CONF" = "exact" ]; }; then
                EXT_PID="${P#/proc/}"
                EXT_CONFIDENCE="$MATCH_CONF"
                if [ -z "$M_UNIT" ]; then
                    M_UNIT=$(sed -n 's|.*/\([^/]*\.service\)$|\1|p' "$P/cgroup" 2>/dev/null | head -n 1 || true)
                fi
                EXT_UNIT="$M_UNIT"
                EXT_JAVA=""
                case "$JAVA_ARG" in
                    /*) EXT_JAVA="$JAVA_ARG" ;;
                esac
                if [ -z "$EXT_JAVA" ]; then
                    EXE_P=$(readlink -f -- "$P/exe" 2>/dev/null || true)
                    case "$EXE_P" in
                        /*) EXT_JAVA="$EXE_P" ;;
                    esac
                fi
                if [ -z "$EXT_JAVA" ] && [ -n "$M_SHOW" ]; then
                    EXT_JAVA=$(extract_java_from_systemd_show "$M_SHOW")
                fi
                EXT_XMX_MB=$(extract_xmx_from_text "$P_CMD")
                if [ -z "$EXT_XMX_MB" ] && [ -n "$M_SHOW" ]; then
                    EXT_XMX_MB=$(extract_xmx_from_text "$M_SHOW")
                fi
                if [ -z "$EXT_XMX_MB" ] && [ -r "$T_DIR/user_jvm_args.txt" ]; then
                    EXT_XMX_MB=$(extract_xmx_from_jvm_args_file "$T_DIR/user_jvm_args.txt")
                fi
                if [ -n "$M_SHOW" ]; then
                    EXT_MEM_BYTES=$(printf '%s\n' "$M_SHOW" | sed -n 's/^MemoryCurrent=\([0-9][0-9]*\)$/\1/p' | head -n 1 || true)
                fi
            fi
        fi
    done

    if [ -n "$EXT_PID" ]; then
        return 0
    fi

    # 5. Fallback for hidepid=2 environments via active running systemd services (exact).
    if command -v systemctl >/dev/null 2>&1; then
        UNITS=$(systemctl list-units --type=service --state=running --no-pager --no-legend 2>/dev/null | awk '{print $1}' | grep -Ev '^(systemd-|dbus|ssh|sshd|cron|crond|getty@|serial-getty@|user@|polkit|rsyslog|ModemManager|multipathd|udisks2|upower|unattended-upgrades|qemu-guest-agent|vmtoolsd|network|NetworkManager|ufw|firewalld|fail2ban|docker|containerd|snapd|irqbalance|acpid|atd|auditd)' || true)
        for U in $UNITS; do
            M_SHOW=$(systemctl show "$U" --no-pager -p MainPID -p WorkingDirectory -p Environment -p ExecStart -p MemoryCurrent 2>/dev/null || true)
            U_WD=$(printf '%s\n' "$M_SHOW" | sed -n 's/^WorkingDirectory=//p' | head -n 1 || true)
            [ -n "$U_WD" ] || continue
            U_WD_C=$(readlink -f -- "$U_WD" 2>/dev/null || printf '%s' "$U_WD")
            [ "$U_WD_C" = "$T_DIR" ] || continue
            case "$M_SHOW" in
                *java*|*run.sh*|*launch.sh*|*start.sh*|*.jar*) ;;
                *) continue ;;
            esac
            U_PID=$(printf '%s\n' "$M_SHOW" | sed -n 's/^MainPID=\([0-9][0-9]*\)$/\1/p' | head -n 1 || true)
            if [ -n "$U_PID" ] && [ "$U_PID" -gt 1 ] 2>/dev/null; then
                EXT_PID="$U_PID"
                EXT_UNIT="$U"
                EXT_CONFIDENCE="exact"
                EXT_MATCH_COUNT=1
                EXT_MEM_BYTES=$(printf '%s\n' "$M_SHOW" | sed -n 's/^MemoryCurrent=\([0-9][0-9]*\)$/\1/p' | head -n 1 || true)
                EXT_JAVA=$(extract_java_from_systemd_show "$M_SHOW")
                EXT_XMX_MB=$(extract_xmx_from_text "$M_SHOW")
                if [ -z "$EXT_XMX_MB" ] && [ -r "$T_DIR/user_jvm_args.txt" ]; then
                    EXT_XMX_MB=$(extract_xmx_from_jvm_args_file "$T_DIR/user_jvm_args.txt")
                fi
                return 0
            fi
        done
    fi
}
"#;

pub(crate) async fn get_instance_metrics(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
) -> Result<VpsInstanceMetrics> {
    let session = get_or_connect_session(data, node).await?;
    let quoted_dir = shell_quote(&instance.work_dir)?;
    let read_instance_process = read_instance_process_script();
    let script = format!(
        r#"
PID=""
EXT_MEM_BYTES=""
EXT_UNIT=""
EXT_CONFIDENCE="exact"
EXT_MATCH_COUNT=1
EXTERNALLY_MANAGED=0
WORKDIR={quoted_dir}
WRITABLE=0
[ -w "$WORKDIR" ] && WRITABLE=1
PIDFILE="$WORKDIR/instance.pid"
if [ -f "$PIDFILE" ]; then
    {read_instance_process}
fi
if [ -z "$PID" ]; then
    # Fallback for externally started / imported instances (including cross-user
    # systemd services where /proc/<pid>/cwd is not readable by non-root SSH users).
    {EXTERNAL_JAVA_HELPERS_SH}
    find_external_java_for_dir "$WORKDIR"
    PID="$EXT_PID"
    if [ -n "$PID" ]; then
        EXTERNALLY_MANAGED=1
    fi
fi
if [ -n "$PID" ]; then
    if [ ! -p "$WORKDIR/stdin.pipe" ]; then
        EXTERNALLY_MANAGED=1
    fi
    CONTROLLABLE=0
    if [ "$EXTERNALLY_MANAGED" -eq 0 ] && [ -p "$WORKDIR/stdin.pipe" ] && [ -w "$WORKDIR/stdin.pipe" ]; then
        CONTROLLABLE=1
    elif [ "$EXT_CONFIDENCE" = "exact" ] && [ "$EXT_MATCH_COUNT" = "1" ]; then
        ME_UID=$(id -u 2>/dev/null || echo 1)
        if [ "$ME_UID" = "0" ]; then
            CONTROLLABLE=1
        else
            PROC_UID=$(awk '/^Uid:/{{print $2; exit}}' "/proc/$PID/status" 2>/dev/null || true)
            if [ -n "$PROC_UID" ] && [ "$PROC_UID" = "$ME_UID" ]; then
                CONTROLLABLE=1
            fi
        fi
    fi
    RSS_KB=$(awk '/^VmRSS:/{{print $2; exit}}' "/proc/$PID/status" 2>/dev/null || true)
    if [ -z "$RSS_KB" ] && [ -n "$EXT_MEM_BYTES" ]; then
        RSS_KB=$((EXT_MEM_BYTES / 1024))
    fi
    printf 'RUNNING=1\nPID=%s\nRSS_KB=%s\nWRITABLE=%s\nEXTERNALLY_MANAGED=%s\nCONTROLLABLE=%s\nEXT_UNIT=%s\n' "$PID" "${{RSS_KB:-0}}" "$WRITABLE" "$EXTERNALLY_MANAGED" "$CONTROLLABLE" "$EXT_UNIT"
else
    printf 'RUNNING=0\nWRITABLE=%s\nEXTERNALLY_MANAGED=0\nCONTROLLABLE=%s\nEXT_UNIT=\n' "$WRITABLE" "$WRITABLE"
    if [ -f {quoted_dir}/.axolotl-status.json ]; then
        printf 'STATUS_JSON=%s\n' "$(cat {quoted_dir}/.axolotl-status.json 2>/dev/null)"
    fi
fi
"#
    );
    let out = session.exec_bounded(&script, INSTANCE_OP_TIMEOUT).await?;
    if out.exit_code != 0 {
        return Err(ErrorKind::OtherError(format!(
            "Failed probing remote instance status (exit {}): {}",
            out.exit_code,
            out.stderr.trim()
        ))
        .as_error());
    }

    parse_instance_metrics_output(instance, &out.stdout, node).await
}

async fn parse_instance_metrics_output(
    instance: &VpsInstance,
    stdout: &str,
    node: &VpsNodeRecord,
) -> Result<VpsInstanceMetrics> {
    let parsed = parse_metrics_fields(stdout)?;
    let (
        running,
        pid,
        rss_bytes,
        last_exit_code,
        oom_killed,
        writable,
        externally_managed,
        controllable,
        external_unit,
    ) = parsed;

    let status = if running {
        VpsInstanceStatus::Running
    } else if oom_killed {
        VpsInstanceStatus::OomKilled
    } else if last_exit_code.is_some_and(|c| c != 0) {
        VpsInstanceStatus::Crashed
    } else {
        VpsInstanceStatus::Stopped
    };

    // Ping Minecraft server for live player count & latency when running.
    let (players_online, players_max, ping_ms) = if running {
        match get_server_status(
            &(node.host.as_str(), instance.port),
            (node.host.as_str(), instance.port),
            None,
        )
        .await
        {
            Ok(st) => (
                st.players.as_ref().map(|p| p.online),
                st.players.as_ref().map(|p| p.max),
                st.ping,
            ),
            Err(_) => (None, None, None),
        }
    } else {
        (None, None, None)
    };

    Ok(VpsInstanceMetrics {
        instance_id: instance.id.clone(),
        status,
        pid,
        rss_bytes,
        allocated_bytes: u64::from(instance.memory_mb)
            .saturating_mul(1024 * 1024),
        last_exit_code,
        players_online,
        players_max,
        ping_ms,
        writable,
        externally_managed,
        controllable,
        external_unit,
    })
}

#[allow(clippy::type_complexity)]
fn parse_metrics_fields(
    stdout: &str,
) -> Result<(
    bool,
    Option<u32>,
    u64,
    Option<i32>,
    bool,
    bool,
    bool,
    bool,
    Option<String>,
)> {
    let mut running: Option<bool> = None;
    let mut pid: Option<u32> = None;
    let mut rss_bytes: u64 = 0;
    let mut last_exit_code: Option<i32> = None;
    let mut oom_killed = false;
    let mut writable = false;
    let mut externally_managed = false;
    let mut controllable = false;
    let mut external_unit: Option<String> = None;

    for raw_line in stdout.lines() {
        let line = raw_line.trim_end_matches('\r');
        if let Some(v) = line.strip_prefix("RUNNING=") {
            match v.trim() {
                "1" => running = Some(true),
                "0" => running = Some(false),
                _ => {}
            }
        } else if let Some(v) = line.strip_prefix("PID=") {
            pid = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("RSS_KB=") {
            rss_bytes =
                v.trim().parse::<u64>().unwrap_or(0).saturating_mul(1024);
        } else if let Some(v) = line.strip_prefix("WRITABLE=") {
            writable = v.trim() == "1";
        } else if let Some(v) = line.strip_prefix("EXTERNALLY_MANAGED=") {
            externally_managed = v.trim() == "1";
        } else if let Some(v) = line.strip_prefix("CONTROLLABLE=") {
            controllable = v.trim() == "1";
        } else if let Some(v) = line.strip_prefix("EXT_UNIT=") {
            let trimmed = v.trim();
            external_unit = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            };
        } else if let Some(raw_json) = line.strip_prefix("STATUS_JSON=")
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(raw_json)
        {
            last_exit_code = val
                .get("exitCode")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32);
            oom_killed =
                val.get("oomKilled").and_then(|v| v.as_i64()).unwrap_or(0) == 1;
        }
    }

    // Require explicit RUNNING=0|1 output; never silently default to Stopped/writable/controllable (#29).
    let Some(running) = running else {
        return Err(ErrorKind::OtherError(
            "Remote instance metrics probe produced incomplete output (missing RUNNING status)"
                .to_string(),
        )
        .as_error());
    };

    Ok((
        running,
        pid,
        rss_bytes,
        last_exit_code,
        oom_killed,
        writable,
        externally_managed,
        controllable,
        external_unit,
    ))
}

pub(crate) async fn check_instance_port(
    node: &VpsNodeRecord,
    instance: &VpsInstance,
) -> Result<VpsPortCheckResult> {
    let start = Instant::now();
    let tcp_ok = tokio::time::timeout(
        Duration::from_secs(4),
        TcpStream::connect((node.host.as_str(), instance.port)),
    )
    .await
    .ok()
    .and_then(|r| r.ok())
    .is_some();

    if !tcp_ok {
        return Ok(VpsPortCheckResult {
            host: node.host.clone(),
            port: instance.port,
            reachable: false,
            latency_ms: None,
            players_online: None,
            players_max: None,
        });
    }

    let latency_ms = Some(start.elapsed().as_millis() as u64);
    let ping = get_server_status(
        &(node.host.as_str(), instance.port),
        (node.host.as_str(), instance.port),
        None,
    )
    .await
    .ok();

    Ok(VpsPortCheckResult {
        host: node.host.clone(),
        port: instance.port,
        reachable: true,
        latency_ms: ping
            .as_ref()
            .and_then(|p| p.ping)
            .and_then(|ms| u64::try_from(ms).ok())
            .or(latency_ms),
        players_online: ping
            .as_ref()
            .and_then(|p| p.players.as_ref())
            .map(|p| p.online),
        players_max: ping
            .as_ref()
            .and_then(|p| p.players.as_ref())
            .map(|p| p.max),
    })
}

async fn ensure_wrapper_script(session: &VpsSession) -> Result<()> {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD
        .encode(RUN_INSTANCE_WRAPPER.as_bytes());
    let quoted_b64 = shell_quote(&b64)?;
    let cmd = format!(
        "mkdir -p \"$HOME/.axolotl/bin\" && printf '%s' {quoted_b64} | base64 -d > \"$HOME/.axolotl/bin/run-instance.sh\" && chmod 700 \"$HOME/.axolotl/bin/run-instance.sh\""
    );
    let out = session.exec_bounded(&cmd, INSTANCE_OP_TIMEOUT).await?;
    if out.exit_code != 0 {
        return Err(ErrorKind::OtherError(format!(
            "Failed to deploy wrapper script: {}",
            out.stderr.trim()
        ))
        .as_error());
    }
    Ok(())
}

async fn write_instance_metadata_files(
    session: &VpsSession,
    instance: &VpsInstance,
) -> Result<()> {
    use base64::Engine as _;
    let eula_content = if instance.eula_accepted {
        "eula=true\n"
    } else {
        "eula=false\n"
    };
    let manifest_json = serde_json::to_string_pretty(&serde_json::json!({
        "id": instance.id,
        "name": instance.name,
        "serverType": instance.server_type,
        "gameVersion": instance.game_version,
        "loaderVersion": instance.loader_version,
        "jarName": instance.jar_name,
        "javaPath": instance.java_path,
        "memoryMb": instance.memory_mb,
        "jvmArgs": instance.jvm_args,
        "port": instance.port,
        "createdAt": instance.created_at,
    }))?;

    let quoted_dir = shell_quote(&instance.work_dir)?;
    let b64_eula =
        base64::engine::general_purpose::STANDARD.encode(eula_content);
    let b64_manifest = base64::engine::general_purpose::STANDARD
        .encode(manifest_json.as_bytes());
    let q_eula = shell_quote(&b64_eula)?;
    let q_manifest = shell_quote(&b64_manifest)?;
    let port = instance.port;

    let cmd = format!(
        r#"
set -e
cd {quoted_dir}
printf '%s' {q_eula} | base64 -d > eula.txt
printf '%s' {q_manifest} | base64 -d > axolotl-server.json
if [ ! -f server.properties ]; then
    printf 'server-port=%s\n' {port} > server.properties
elif grep -q '^server-port=' server.properties; then
    TMP_PROPS=$(mktemp .server.properties.XXXXXX)
    if sed "s/^server-port=.*/server-port={port}/" server.properties > "$TMP_PROPS"; then
        mv -f -- "$TMP_PROPS" server.properties
    else
        rm -f -- "$TMP_PROPS"
        exit 1
    fi
else
    printf '\nserver-port=%s\n' {port} >> server.properties
fi
"#
    );
    let out = session.exec_bounded(&cmd, INSTANCE_OP_TIMEOUT).await?;
    if out.exit_code != 0 {
        return Err(ErrorKind::OtherError(format!(
            "Failed to write remote instance config files (exit {}): {}",
            out.exit_code,
            out.stderr.trim()
        ))
        .as_error());
    }
    Ok(())
}

/// Incrementally updates remote metadata for an existing instance (#08, #10):
/// - NEVER overwrites `eula.txt` or touches `server.properties.bak`.
/// - Only updates `server-port=` in `server.properties` atomically when
///   `update_port` is true.
/// - Only updates `axolotl-server.json` if it already exists on disk.
async fn update_remote_instance_config(
    session: &VpsSession,
    instance: &VpsInstance,
    update_port: bool,
) -> Result<()> {
    use base64::Engine as _;
    let manifest_json = serde_json::to_string_pretty(&serde_json::json!({
        "id": instance.id,
        "name": instance.name,
        "serverType": instance.server_type,
        "gameVersion": instance.game_version,
        "loaderVersion": instance.loader_version,
        "jarName": instance.jar_name,
        "javaPath": instance.java_path,
        "memoryMb": instance.memory_mb,
        "jvmArgs": instance.jvm_args,
        "port": instance.port,
        "createdAt": instance.created_at,
    }))?;
    let quoted_dir = shell_quote(&instance.work_dir)?;
    let b64_manifest = base64::engine::general_purpose::STANDARD
        .encode(manifest_json.as_bytes());
    let q_manifest = shell_quote(&b64_manifest)?;
    let port = instance.port;
    let port_snippet = if update_port {
        format!(
            r#"
if [ ! -f server.properties ]; then
    printf 'server-port=%s\n' {port} > server.properties
elif grep -q '^server-port=' server.properties; then
    TMP_PROPS=$(mktemp .server.properties.XXXXXX)
    if sed "s/^server-port=.*/server-port={port}/" server.properties > "$TMP_PROPS"; then
        mv -f -- "$TMP_PROPS" server.properties
    else
        rm -f -- "$TMP_PROPS"
        exit 1
    fi
else
    printf '\nserver-port=%s\n' {port} >> server.properties
fi
"#
        )
    } else {
        String::new()
    };

    let cmd = format!(
        r#"
set -e
cd {quoted_dir}
if [ -f axolotl-server.json ]; then
    TMP_MANIFEST=$(mktemp .axolotl-server.json.XXXXXX)
    if printf '%s' {q_manifest} | base64 -d > "$TMP_MANIFEST"; then
        mv -f -- "$TMP_MANIFEST" axolotl-server.json
    else
        rm -f -- "$TMP_MANIFEST"
        exit 1
    fi
fi
{port_snippet}
"#
    );
    let out = session.exec_bounded(&cmd, INSTANCE_OP_TIMEOUT).await?;
    if out.exit_code != 0 {
        return Err(ErrorKind::OtherError(format!(
            "Failed to update remote instance config (exit {}): {}",
            out.exit_code,
            out.stderr.trim()
        ))
        .as_error());
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExpectedJarChecksum {
    Sha1(String),
    Sha256(String),
}

impl ExpectedJarChecksum {
    fn parse(raw: Option<&str>) -> Result<Self> {
        let value =
            raw.map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| {
                ErrorKind::InputError(
                    "A valid expected SHA-1 (40 hex chars) or SHA-256 (64 hex chars) checksum is required before downloading or running a server JAR"
                        .to_string(),
                )
                .as_error()
            })?;

        if let Some(hex) = value
            .strip_prefix("sha1:")
            .or_else(|| value.strip_prefix("SHA1:"))
        {
            if hex.len() == 40 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Ok(Self::Sha1(hex.to_ascii_lowercase()));
            }
            return Err(ErrorKind::InputError(
                "Expected SHA-1 checksum must be exactly 40 hexadecimal characters"
                    .to_string(),
            )
            .as_error());
        }

        if let Some(hex) = value
            .strip_prefix("sha256:")
            .or_else(|| value.strip_prefix("SHA256:"))
        {
            if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Ok(Self::Sha256(hex.to_ascii_lowercase()));
            }
            return Err(ErrorKind::InputError(
                "Expected SHA-256 checksum must be exactly 64 hexadecimal characters"
                    .to_string(),
            )
            .as_error());
        }

        if value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(Self::Sha1(value.to_ascii_lowercase()));
        }
        if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(Self::Sha256(value.to_ascii_lowercase()));
        }

        Err(ErrorKind::InputError(
            "Expected checksum must be a valid 40-character SHA-1 or 64-character SHA-256 hexadecimal digest"
                .to_string(),
        )
        .as_error())
    }

    fn to_integrity(&self) -> Integrity {
        match self {
            Self::Sha1(expected) => Integrity {
                sha1: Some(expected.clone()),
                content: ContentValidation::Jar,
                ..Integrity::default()
            },
            Self::Sha256(expected) => Integrity {
                sha256: Some(expected.clone()),
                content: ContentValidation::Jar,
                ..Integrity::default()
            },
        }
    }

    #[cfg(test)]
    fn verify_bytes(&self, bytes: &[u8]) -> Result<()> {
        let (algo, expected, actual) = match self {
            Self::Sha1(expected) => (
                "SHA-1",
                expected.as_str(),
                sha1_smol::Sha1::from(bytes).hexdigest(),
            ),
            Self::Sha256(expected) => (
                "SHA-256",
                expected.as_str(),
                format!("{:x}", Sha256::digest(bytes)),
            ),
        };
        if actual != expected {
            return Err(ErrorKind::InputError(format!(
                "Downloaded server JAR {algo} checksum mismatch (expected {expected}, got {actual})"
            ))
            .as_error());
        }
        Ok(())
    }

    fn remote_verify_snippet(&self, file_var: &str) -> String {
        let (sum_cmd, openssl_alg, expected) = match self {
            Self::Sha1(digest) => ("sha1sum", "sha1", digest.as_str()),
            Self::Sha256(digest) => ("sha256sum", "sha256", digest.as_str()),
        };
        format!(
            r#"
EXPECTED_HASH='{expected}'
if command -v {sum_cmd} >/dev/null 2>&1; then
    ACTUAL_HASH=$({sum_cmd} "./${file_var}" | awk '{{print $1}}' | tr 'A-F' 'a-f')
elif command -v openssl >/dev/null 2>&1; then
    ACTUAL_HASH=$(openssl dgst -{openssl_alg} "./${file_var}" | awk '{{print $NF}}' | tr 'A-F' 'a-f')
else
    rm -f -- "./${file_var}"
    echo "NO_HASH_TOOL" >&2
    exit 55
fi
if [ "$ACTUAL_HASH" != "$EXPECTED_HASH" ]; then
    rm -f -- "./${file_var}"
    echo "JAR_CHECKSUM_MISMATCH" >&2
    exit 54
fi
"#
        )
    }
}

fn validate_https_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url).ok();
    if parsed.is_some_and(|u| {
        u.scheme() == "https"
            && u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
    }) {
        return Ok(());
    }
    Err(ErrorKind::InputError(
        "Server download URL must use https:// without embedded credentials"
            .to_string(),
    )
    .as_error())
}

async fn verify_remote_jar(
    session: &VpsSession,
    work_dir: &str,
    jar_name: &str,
    checksum: &ExpectedJarChecksum,
) -> Result<()> {
    let quoted_dir = shell_quote(work_dir)?;
    let quoted_jar = shell_quote(jar_name)?;
    let verify_snippet = checksum.remote_verify_snippet("JAR_FILE");
    let script = format!(
        r#"
set -e
cd -- {quoted_dir}
JAR_FILE={quoted_jar}
if [ ! -f "./$JAR_FILE" ]; then
    echo "JAR_NOT_FOUND" >&2
    exit 53
fi
{verify_snippet}
"#
    );
    let out = session.exec_bounded(&script, INSTANCE_OP_TIMEOUT).await?;
    if out.exit_code != 0 {
        return Err(ErrorKind::OtherError(format!(
            "Remote server JAR checksum verification failed (exit {}): {}",
            out.exit_code,
            out.stderr.trim()
        ))
        .as_error());
    }
    Ok(())
}

async fn upload_jar_via_sftp(
    session: &VpsSession,
    url: &str,
    work_dir: &str,
    jar_name: &str,
    checksum: &ExpectedJarChecksum,
) -> Result<()> {
    validate_https_url(url)?;

    let state = State::get().await?;
    let staging_root = state.directories.caches_dir().join("vps-staging");
    crate::util::io::create_dir_all(&staging_root).await?;
    let local_jar = staging_root.join(format!("{}-{jar_name}", Uuid::new_v4()));

    let request = DownloadRequest::new(url, ResourceClass::Loader)
        .with_integrity(checksum.to_integrity())
        .with_large_file_download_policy();

    let transfer_result = async {
        download_to_path(request, &local_jar, &state.download_semaphore, None)
            .await?;

        let quoted_dir = shell_quote(work_dir)?;
        let prep = session
            .exec_bounded(
                &format!("mkdir -p -- {quoted_dir}/mods"),
                INSTANCE_OP_TIMEOUT,
            )
            .await?;
        if prep.exit_code != 0 {
            return Err(ErrorKind::OtherError(format!(
                "Failed to prepare remote instance directory (exit {}): {}",
                prep.exit_code,
                prep.stderr.trim()
            ))
            .as_error());
        }

        let mut local_file = tokio::fs::File::open(&local_jar)
            .await
            .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
        let remote_path = format!("{work_dir}/{jar_name}");
        let sftp = session.open_sftp().await?;
        let mut file = sftp
            .create(&remote_path)
            .await
            .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
        let mut buf = vec![0_u8; 64 * 1024];
        loop {
            let n = local_file
                .read(&mut buf)
                .await
                .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
            if n == 0 {
                break;
            }
            if let Err(e) = file.write_all(&buf[..n]).await {
                let _ = sftp.remove_file(&remote_path).await;
                return Err(ErrorKind::OtherError(e.to_string()).as_error());
            }
        }
        if let Err(e) = file.shutdown().await {
            let _ = sftp.remove_file(&remote_path).await;
            return Err(ErrorKind::OtherError(e.to_string()).as_error());
        }
        Ok(())
    }
    .await;

    let _ = tokio::fs::remove_file(&local_jar).await;
    transfer_result
}

fn sanitize_jar_filename(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 180
        || trimmed.starts_with('.')
        || trimmed.starts_with('-')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.chars().any(|c| c.is_control())
        || !trimmed.to_ascii_lowercase().ends_with(".jar")
    {
        return Err(ErrorKind::InputError(
            "Server jar filename must be a valid .jar filename without path separators"
                .to_string(),
        )
        .as_error());
    }
    Ok(trimmed.to_string())
}

/// Validates a launch target for imported instances: either a safe `*.jar`
/// filename or `run.sh` (used by modern Forge/NeoForge servers).
fn sanitize_launch_target(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed == "run.sh" {
        return Ok("run.sh".to_string());
    }
    sanitize_jar_filename(trimmed)
}

/// Validates that `work_dir` is a safe, non-system, non-home absolute directory
/// path before allowing permanent remote deletion ("Destroy instance").
fn validate_destroyable_work_dir(raw: &str) -> Result<String> {
    if raw != raw.trim() {
        return Err(ErrorKind::InputError(
            "Remote instance directory path cannot have leading or trailing whitespace"
                .to_string(),
        )
        .as_error());
    }
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty()
        || !trimmed.starts_with('/')
        || trimmed.contains('\0')
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err(ErrorKind::InputError(
            "Invalid remote instance directory path".to_string(),
        )
        .as_error());
    }

    let segments: Vec<&str> =
        trimmed.split('/').filter(|s| !s.is_empty()).collect();
    if segments.iter().any(|s| *s == "." || *s == "..") {
        return Err(ErrorKind::InputError(
            "Remote instance directory path cannot contain '.' or '..'"
                .to_string(),
        )
        .as_error());
    }
    if segments.len() < 2 {
        return Err(ErrorKind::InputError(
            "Refusing to destroy a root or top-level system directory"
                .to_string(),
        )
        .as_error());
    }

    let first = segments[0];
    if matches!(
        first,
        "etc"
            | "usr"
            | "bin"
            | "sbin"
            | "lib"
            | "lib64"
            | "boot"
            | "dev"
            | "proc"
            | "sys"
            | "run"
    ) {
        return Err(ErrorKind::InputError(format!(
            "Refusing to destroy directory under system path /{first}"
        ))
        .as_error());
    }
    if first == "home" && segments.len() < 3 {
        return Err(ErrorKind::InputError(
            "Refusing to destroy a user home directory".to_string(),
        )
        .as_error());
    }
    if matches!(trimmed, "/var/games" | "/opt/mcsmanager") {
        return Err(ErrorKind::InputError(format!(
            "Refusing to destroy shared directory {trimmed}"
        ))
        .as_error());
    }

    Ok(format!("/{}", segments.join("/")))
}

fn validate_remote_abs_dir(raw: &str) -> Result<String> {
    if raw != raw.trim() {
        return Err(ErrorKind::InputError(
            "Remote directory path must not have leading or trailing whitespace"
                .to_string(),
        )
        .as_error());
    }
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty()
        || !trimmed.starts_with('/')
        || trimmed.contains('\0')
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err(ErrorKind::InputError(
            "Remote directory must be a valid absolute path starting with '/'"
                .to_string(),
        )
        .as_error());
    }
    let segments: Vec<&str> =
        trimmed.split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() || segments.iter().any(|s| *s == "." || *s == "..") {
        return Err(ErrorKind::InputError(
            "Remote directory cannot be '/' or contain relative path segments"
                .to_string(),
        )
        .as_error());
    }
    Ok(format!("/{}", segments.join("/")))
}

const MAX_SCAN_CUSTOM_PATHS: usize = 10;
const SCAN_TIMEOUT: Duration = Duration::from_secs(40);

/// Scans a remote VPS for existing Minecraft server instances across:
/// 1) running Java server processes (via `/proc/<pid>/cwd` & `cmdline`),
/// 2) bounded directory scans under `$HOME`, `/opt`, `/srv`, `/var/games`,
///    and MCSManager daemon directories (or targeted `custom_paths` when given).
pub(crate) async fn scan_remote_instances(
    data: &Handle,
    node: &VpsNodeRecord,
    custom_paths: Vec<String>,
) -> Result<Vec<VpsDiscoveredInstance>> {
    let mut validated_custom: Vec<String> = Vec::new();
    for raw in custom_paths.into_iter().take(MAX_SCAN_CUSTOM_PATHS) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        validated_custom.push(validate_remote_abs_dir(trimmed)?);
    }

    let session = get_or_connect_session(data, node).await?;
    let existing = store::list_instances_for_node(data, &node.id).await?;
    let managed_dirs: HashSet<String> = existing
        .iter()
        .map(|inst| inst.work_dir.trim_end_matches('/').to_string())
        .collect();

    let script = build_scan_instances_script(&validated_custom)?;
    let out = session.exec_bounded(&script, SCAN_TIMEOUT).await?;
    if out.exit_code != 0 && !out.stdout.contains("AXL_DISC_DONE") {
        return Err(ErrorKind::OtherError(format!(
            "Failed to scan remote instances (exit {}): {}",
            out.exit_code,
            out.stderr.trim()
        ))
        .as_error());
    }

    let mut discovered = parse_discovered_instances(&out.stdout, &managed_dirs);
    // Unmanaged first, then running externally first, then alphabetical by work_dir.
    discovered.sort_by(|a, b| {
        a.already_managed
            .cmp(&b.already_managed)
            .then_with(|| b.running_externally.cmp(&a.running_externally))
            .then_with(|| a.work_dir.cmp(&b.work_dir))
    });
    Ok(discovered)
}

fn build_scan_instances_script(custom_paths: &[String]) -> Result<String> {
    let manual_mode = !custom_paths.is_empty();
    let mut custom_block = String::new();
    for path in custom_paths {
        let quoted = shell_quote(path)?;
        let _ = writeln!(custom_block, "add_candidate {quoted} manual");
    }

    let auto_block = if manual_mode {
        String::new()
    } else {
        r#"
# 1. Inspect running Java processes across all users (/proc + systemd cgroup + cmdline paths).
for P in /proc/[0-9]*; do
    [ -d "$P" ] || continue
    P_CMD=$(tr '\0' '\n' < "$P/cmdline" 2>/dev/null || true)
    [ -n "$P_CMD" ] || continue
    JAVA_ARG=$(printf '%s\n' "$P_CMD" | sed -n '1p')
    JAVA_BN=$(basename -- "$JAVA_ARG" 2>/dev/null || printf '%s' "$JAVA_ARG")
    case "$JAVA_BN" in
        java|java[0-9]*) ;;
        *) continue ;;
    esac

    P_CWD=$(readlink -f -- "$P/cwd" 2>/dev/null || true)
    JAVA_RES=""
    case "$JAVA_ARG" in
        /*) JAVA_RES="$JAVA_ARG" ;;
    esac
    if [ -z "$JAVA_RES" ]; then
        EXE_PATH=$(readlink -f -- "$P/exe" 2>/dev/null || true)
        case "$EXE_PATH" in
            /*) JAVA_RES="$EXE_PATH" ;;
        esac
    fi
    XMX_MB=$(extract_xmx_from_text "$P_CMD")

    # Cross-user fallback A: systemd cgroup -> systemctl show WorkingDirectory / JAVA_HOME / ExecStart.
    if [ -z "$P_CWD" ] || [ -z "$JAVA_RES" ]; then
        UNIT=$(sed -n 's|.*/\([^/]*\.service\)$|\1|p' "$P/cgroup" 2>/dev/null | head -n 1 || true)
        if [ -n "$UNIT" ] && command -v systemctl >/dev/null 2>&1; then
            SHOW_OUT=$(systemctl show "$UNIT" --no-pager -p WorkingDirectory -p Environment -p ExecStart 2>/dev/null || true)
            if [ -z "$P_CWD" ]; then
                U_WD=$(printf '%s\n' "$SHOW_OUT" | sed -n 's/^WorkingDirectory=//p' | head -n 1 || true)
                if [ -n "$U_WD" ] && [ -d "$U_WD" ]; then
                    P_CWD=$(readlink -f -- "$U_WD" 2>/dev/null || printf '%s' "$U_WD")
                fi
            fi
            if [ -z "$JAVA_RES" ]; then
                JAVA_RES=$(extract_java_from_systemd_show "$SHOW_OUT")
            fi
            if [ -z "$XMX_MB" ]; then
                XMX_MB=$(extract_xmx_from_text "$SHOW_OUT")
            fi
        fi
    fi

    # Cross-user fallback B: absolute path inside cmdline arguments (e.g. -jar /opt/vanilla-a/server.jar).
    if [ -z "$P_CWD" ]; then
        while IFS= read -r ARG; do
            [ -n "$ARG" ] || continue
            CLEAN="${ARG#@}"
            case "$CLEAN" in
                -D*=/*) CLEAN="${CLEAN#*=}" ;;
            esac
            case "$CLEAN" in
                /usr/*|/lib/*|/lib64/*|/etc/*|/tmp/*|/dev/*|/proc/*|/sys/*) continue ;;
                /*)
                    if [ -e "$CLEAN" ]; then
                        CAND=""
                        case "$CLEAN" in
                            */libraries/*) CAND="${CLEAN%%/libraries/*}" ;;
                            *) CAND=$(dirname -- "$CLEAN") ;;
                        esac
                        if [ -d "$CAND" ] && { [ -f "$CAND/server.properties" ] || [ -f "$CAND/eula.txt" ] || [ -f "$CAND/run.sh" ]; }; then
                            P_CWD=$(readlink -f -- "$CAND" 2>/dev/null || printf '%s' "$CAND")
                            break
                        fi
                    fi
                    ;;
            esac
        done <<EOF_PROC_ARGS
$(printf '%s\n' "$P_CMD" | sed '1d')
EOF_PROC_ARGS
    fi

    if [ -n "$P_CWD" ] && [ -d "$P_CWD" ]; then
        record_running "$P_CWD" "$JAVA_RES" "$XMX_MB"
    fi
done

# 1b. Also check active running systemd services (handles hidepid=2 and custom paths outside /opt).
if command -v systemctl >/dev/null 2>&1; then
    UNITS=$(systemctl list-units --type=service --state=running --no-pager --no-legend 2>/dev/null | awk '{print $1}' | grep -Ev '^(systemd-|dbus|ssh|sshd|cron|crond|getty@|serial-getty@|user@|polkit|rsyslog|ModemManager|multipathd|udisks2|upower|unattended-upgrades|qemu-guest-agent|vmtoolsd|network|NetworkManager|ufw|firewalld|fail2ban|docker|containerd|snapd|irqbalance|acpid|atd|auditd)' || true)
    for U in $UNITS; do
        SHOW_OUT=$(systemctl show "$U" --no-pager -p MainPID -p WorkingDirectory -p Environment -p ExecStart 2>/dev/null || true)
        U_WD=$(printf '%s\n' "$SHOW_OUT" | sed -n 's/^WorkingDirectory=//p' | head -n 1 || true)
        [ -n "$U_WD" ] && [ -d "$U_WD" ] || continue
        case "$SHOW_OUT" in
            *java*|*run.sh*|*launch.sh*|*start.sh*|*.jar*) ;;
            *) continue ;;
        esac
        U_CANON=$(readlink -f -- "$U_WD" 2>/dev/null || printf '%s' "$U_WD")
        if ! awk -F '\t' -v d="$U_CANON" '$1 == d { found=1; exit } END { exit !found }' "$RUN_FILE" 2>/dev/null; then
            U_JAVA=$(extract_java_from_systemd_show "$SHOW_OUT")
            U_XMX=$(extract_xmx_from_text "$SHOW_OUT")
            record_running "$U_CANON" "$U_JAVA" "$U_XMX"
        fi
    done
fi

# 2. Bounded directory scan (no symlink traversal, pruned caches/runtimes).
AXL_ROOT=$(readlink -f -- "$HOME/axolotl-servers" 2>/dev/null || true)
if [ -n "$AXL_ROOT" ] && [ -d "$AXL_ROOT" ]; then
    find "$AXL_ROOT" -maxdepth 2 \( -name server.properties -o -name eula.txt -o -name run.sh \) -type f 2>/dev/null | while IFS= read -r F; do
        add_candidate "$(dirname "$F")" axolotl_dir
    done
fi

for ROOT in "$HOME" /opt /srv /var/games /opt/mcsmanager/daemon/data/InstanceData; do
    [ -d "$ROOT" ] && [ -r "$ROOT" ] || continue
    find "$ROOT" -maxdepth 3 \
        \( -name .cache -o -name .local -o -name .axolotl -o -name .git -o -name node_modules -o -name .npm -o -name .cargo -o -name .rustup -o -name .venv -o -name venv -o -name .m2 -o -name .gradle -o -name runtimes -o -name .minecraft \) -prune \
        -o \( -name server.properties -o -name eula.txt \) -type f -print 2>/dev/null | while IFS= read -r F; do
            add_candidate "$(dirname "$F")" scan
        done
done
"#
        .to_string()
    };

    Ok(format!(
        r#"
set -u
TMP_LIST=$(mktemp)
TMP_SRC=$(mktemp)
RUN_FILE=$(mktemp)
trap 'rm -f "$TMP_LIST" "$TMP_SRC" "$RUN_FILE"' 0

{EXTERNAL_JAVA_HELPERS_SH}

add_candidate() {{
    RAW_D="$1"
    SRC="$2"
    [ -d "$RAW_D" ] && [ ! -L "$RAW_D" ] || return 0
    CANON=$(readlink -f -- "$RAW_D" 2>/dev/null || true)
    [ -n "$CANON" ] && [ -d "$CANON" ] || return 0
    # Exclude Minecraft client directories.
    if [ -f "$CANON/launcher_profiles.json" ] && [ -f "$CANON/options.txt" ]; then
        return 0
    fi
    if ! grep -Fqx "$CANON" "$TMP_LIST" 2>/dev/null; then
        COUNT=$(wc -l < "$TMP_LIST" 2>/dev/null || echo 0)
        if [ "$COUNT" -lt 50 ]; then
            printf '%s\n' "$CANON" >> "$TMP_LIST"
            printf '%s\t%s\n' "$CANON" "$SRC" >> "$TMP_SRC"
        fi
    fi
}}

record_running() {{
    R_DIR="$1"
    R_JAVA="$2"
    R_XMX="$3"
    [ -n "$R_DIR" ] && [ -d "$R_DIR" ] || return 0
    if [ -f "$R_DIR/server.properties" ] || [ -f "$R_DIR/eula.txt" ] || [ -f "$R_DIR/run.sh" ]; then
        if [ -z "$R_XMX" ] && [ -r "$R_DIR/user_jvm_args.txt" ]; then
            R_XMX=$(extract_xmx_from_jvm_args_file "$R_DIR/user_jvm_args.txt")
        fi
        printf '%s\t%s\t%s\n' "$R_DIR" "$R_JAVA" "$R_XMX" >> "$RUN_FILE"
        add_candidate "$R_DIR" running_process
    fi
}}

{auto_block}
{custom_block}

while IFS= read -r DIR; do
    [ -n "$DIR" ] && [ -d "$DIR" ] || continue
    SRC=$(awk -F '\t' -v d="$DIR" '$1 == d {{ print $2; exit }}' "$TMP_SRC" 2>/dev/null || echo scan)

    WRITABLE=0
    [ -w "$DIR" ] && WRITABLE=1

    RUNNING=0
    JAVA_BIN=""
    XMX_MB=""
    RUN_LINE=$(awk -F '\t' -v d="$DIR" '$1 == d {{ print $2 "\t" $3; exit }}' "$RUN_FILE" 2>/dev/null || true)
    if [ -n "$RUN_LINE" ]; then
        RUNNING=1
        JAVA_BIN=$(printf '%s' "$RUN_LINE" | cut -f1)
        XMX_MB=$(printf '%s' "$RUN_LINE" | cut -f2)
    else
        # Also verify cross-user / non-systemd / manual-probed running Java processes.
        find_external_java_for_dir "$DIR"
        if [ -n "$EXT_PID" ]; then
            RUNNING=1
            JAVA_BIN="$EXT_JAVA"
            XMX_MB="$EXT_XMX_MB"
        fi
    fi

    # Enrich Java path / memory from user_jvm_args.txt, launch scripts, or matching systemd unit files.
    if [ -z "$XMX_MB" ] && [ -r "$DIR/user_jvm_args.txt" ]; then
        XMX_MB=$(extract_xmx_from_jvm_args_file "$DIR/user_jvm_args.txt")
    fi
    if [ -z "$JAVA_BIN" ] || [ -z "$XMX_MB" ]; then
        for SHF in "$DIR/launch.sh" "$DIR/start.sh" "$DIR/run.sh"; do
            [ -r "$SHF" ] || continue
            if [ -z "$JAVA_BIN" ]; then
                JAVA_BIN=$(extract_java_from_script_file "$SHF")
            fi
            if [ -z "$XMX_MB" ]; then
                XMX_MB=$(extract_xmx_from_jvm_args_file "$SHF")
            fi
        done
    fi
    if [ -z "$JAVA_BIN" ] || [ -z "$XMX_MB" ]; then
        for UF in /etc/systemd/system/*.service; do
            [ -r "$UF" ] || continue
            if grep -Fqx "WorkingDirectory=$DIR" "$UF" 2>/dev/null; then
                if [ -z "$JAVA_BIN" ]; then
                    JAVA_BIN=$(extract_java_from_unit_file "$UF")
                fi
                if [ -z "$XMX_MB" ]; then
                    XMX_MB=$(extract_xmx_from_jvm_args_file "$UF")
                fi
                break
            fi
        done
    fi

    PORT=""
    if [ -f "$DIR/server.properties" ]; then
        PORT=$(awk -F '=' '/^[[:space:]]*server-port[[:space:]]*=/{{gsub(/[^0-9]/, "", $2); print $2; exit}}' "$DIR/server.properties" 2>/dev/null || true)
    fi

    EULA=0
    if [ -f "$DIR/eula.txt" ] && grep -Eq '^[[:space:]]*eula[[:space:]]*=[[:space:]]*true([[:space:]]|$)' "$DIR/eula.txt" 2>/dev/null; then
        EULA=1
    fi

    HAS_RUN_SH=0
    [ -f "$DIR/run.sh" ] && HAS_RUN_SH=1

    HAS_FABRIC_DIR=0
    [ -d "$DIR/.fabric" ] && HAS_FABRIC_DIR=1

    HAS_NEOFORGE_LIB=0
    [ -d "$DIR/libraries/net/neoforged" ] && HAS_NEOFORGE_LIB=1

    HAS_FORGE_LIB=0
    [ -d "$DIR/libraries/net/minecraftforge" ] && HAS_FORGE_LIB=1

    HAS_PAPER_CFG=0
    if [ -f "$DIR/config/paper-global.yml" ] || [ -f "$DIR/paper.yml" ] || [ -f "$DIR/purpur.yml" ] || [ -f "$DIR/spigot.yml" ]; then
        HAS_PAPER_CFG=1
    fi

    JARS=""
    for J in "$DIR"/*.jar; do
        [ -f "$J" ] || continue
        BN=$(basename "$J")
        case "$BN" in
            installer.jar|Installer.jar|*-installer.jar|*-Installer.jar|*-installer-*.jar) continue ;;
        esac
        if [ -z "$JARS" ]; then
            JARS="$BN"
        else
            JARS="$JARS,$BN"
        fi
    done

    # Skip empty/unrelated directories unless explicitly probed manually.
    if [ -z "$JARS" ] && [ "$HAS_RUN_SH" -eq 0 ] && [ "$RUNNING" -eq 0 ] && [ "$SRC" != "manual" ]; then
        continue
    fi

    VERSIONS_DIRS=""
    if [ -d "$DIR/versions" ]; then
        for V in "$DIR/versions"/*; do
            [ -e "$V" ] || continue
            VBN=$(basename "$V")
            if [ -z "$VERSIONS_DIRS" ]; then
                VERSIONS_DIRS="$VBN"
            else
                VERSIONS_DIRS="$VERSIONS_DIRS,$VBN"
            fi
        done
    fi

    MC_LIB_VER=""
    if [ -d "$DIR/libraries/net/minecraft/server" ]; then
        for V in "$DIR/libraries/net/minecraft/server"/*; do
            [ -e "$V" ] || continue
            MC_LIB_VER=$(basename "$V")
            break
        done
    fi
    if [ -z "$MC_LIB_VER" ]; then
        for UARGS in "$DIR"/libraries/net/neoforged/neoforge/*/unix_args.txt "$DIR"/libraries/net/minecraftforge/forge/*/unix_args.txt; do
            [ -r "$UARGS" ] || continue
            MC_LIB_VER=$(sed -n 's/.*--fml\.mcVersion[[:space:]][[:space:]]*\([0-9A-Za-z._-]*\).*/\1/p' "$UARGS" 2>/dev/null | head -n 1 || true)
            [ -n "$MC_LIB_VER" ] && break
        done
    fi

    LOG_VER=""
    if [ -r "$DIR/logs/latest.log" ]; then
        LOG_VER=$(head -n 800 "$DIR/logs/latest.log" 2>/dev/null | sed -n 's/.*Starting minecraft server version \([0-9A-Za-z._-]*\).*/\1/p; s/.*Loading Minecraft \([0-9A-Za-z._-]*\) with Fabric Loader.*/\1/p' | head -n 1 || true)
    fi

    JAR_VER=""
    if [ -z "$LOG_VER" ] && [ -z "$MC_LIB_VER" ] && [ -z "$VERSIONS_DIRS" ] && [ -r "$DIR/server.jar" ]; then
        if command -v unzip >/dev/null 2>&1; then
            JAR_VER=$(unzip -p "$DIR/server.jar" version.json 2>/dev/null | sed -n 's/.*"id"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1 || true)
        elif command -v python3 >/dev/null 2>&1; then
            JAR_VER=$(python3 -c 'import sys,zipfile,json
try:
    with zipfile.ZipFile(sys.argv[1]) as z:
        print(json.loads(z.read("version.json")).get("id",""))
except Exception:
    pass' "$DIR/server.jar" 2>/dev/null || true)
        fi
    fi

    printf 'AXL_DISC_BEGIN\n'
    printf 'DIR=%s\n' "$DIR"
    printf 'SOURCE=%s\n' "$SRC"
    printf 'WRITABLE=%s\n' "$WRITABLE"
    printf 'RUNNING=%s\n' "$RUNNING"
    printf 'JAVA=%s\n' "$JAVA_BIN"
    printf 'XMX_MB=%s\n' "$XMX_MB"
    printf 'PORT=%s\n' "$PORT"
    printf 'EULA=%s\n' "$EULA"
    printf 'HAS_RUN_SH=%s\n' "$HAS_RUN_SH"
    printf 'HAS_FABRIC_DIR=%s\n' "$HAS_FABRIC_DIR"
    printf 'HAS_NEOFORGE_LIB=%s\n' "$HAS_NEOFORGE_LIB"
    printf 'HAS_FORGE_LIB=%s\n' "$HAS_FORGE_LIB"
    printf 'HAS_PAPER_CFG=%s\n' "$HAS_PAPER_CFG"
    printf 'JARS=%s\n' "$JARS"
    printf 'VERSIONS_DIRS=%s\n' "$VERSIONS_DIRS"
    printf 'MC_LIB_VER=%s\n' "$MC_LIB_VER"
    printf 'LOG_VER=%s\n' "$LOG_VER"
    printf 'JAR_VER=%s\n' "$JAR_VER"
    printf 'AXL_DISC_END\n'
done < "$TMP_LIST"
printf 'AXL_DISC_DONE\n'
"#
    ))
}

fn parse_discovered_instances(
    stdout: &str,
    managed_dirs: &HashSet<String>,
) -> Vec<VpsDiscoveredInstance> {
    let mut results = Vec::new();
    let mut in_block = false;
    let mut fields: HashMap<String, String> = HashMap::new();

    for raw_line in stdout.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line == "AXL_DISC_BEGIN" {
            in_block = true;
            fields.clear();
            continue;
        }
        if line == "AXL_DISC_END" {
            if in_block
                && let Some(item) =
                    build_discovered_entry(&fields, managed_dirs)
            {
                results.push(item);
            }
            in_block = false;
            fields.clear();
            continue;
        }
        if in_block && let Some((k, v)) = line.split_once('=') {
            fields.insert(k.to_string(), v.to_string());
        }
    }

    results
}

fn build_discovered_entry(
    fields: &HashMap<String, String>,
    managed_dirs: &HashSet<String>,
) -> Option<VpsDiscoveredInstance> {
    let dir = fields.get("DIR")?.trim().trim_end_matches('/').to_string();
    if dir.is_empty() || !dir.starts_with('/') {
        return None;
    }

    let suggested_name = dir
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("minecraft-server")
        .to_string();

    let has_run_sh = fields.get("HAS_RUN_SH").map(String::as_str) == Some("1");
    let has_fabric_dir =
        fields.get("HAS_FABRIC_DIR").map(String::as_str) == Some("1");
    let has_neoforge_lib =
        fields.get("HAS_NEOFORGE_LIB").map(String::as_str) == Some("1");
    let has_forge_lib =
        fields.get("HAS_FORGE_LIB").map(String::as_str) == Some("1");
    let has_paper_cfg =
        fields.get("HAS_PAPER_CFG").map(String::as_str) == Some("1");

    let mut jar_candidates: Vec<String> = fields
        .get("JARS")
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    if has_run_sh && !jar_candidates.iter().any(|j| j == "run.sh") {
        jar_candidates.push("run.sh".to_string());
    }

    let versions_dirs: Vec<String> = fields
        .get("VERSIONS_DIRS")
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let mc_lib_ver = fields
        .get("MC_LIB_VER")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(String::from);
    let log_ver = fields
        .get("LOG_VER")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(String::from);
    let jar_ver = fields
        .get("JAR_VER")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(String::from);

    let server_type = infer_server_type(
        has_neoforge_lib,
        has_forge_lib,
        has_fabric_dir,
        has_paper_cfg,
        &jar_candidates,
    );
    let suggested_jar =
        pick_suggested_jar(&server_type, has_run_sh, &jar_candidates);
    let game_version = infer_game_version(
        log_ver.as_deref(),
        mc_lib_ver.as_deref(),
        jar_ver.as_deref(),
        &versions_dirs,
        &jar_candidates,
    );

    let port = fields
        .get("PORT")
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|p| *p >= 1)
        .unwrap_or(25565);
    let eula_accepted = fields.get("EULA").map(String::as_str) == Some("1");
    let writable = fields.get("WRITABLE").map(String::as_str) == Some("1");
    let running_externally =
        fields.get("RUNNING").map(String::as_str) == Some("1");
    let detected_java_path = fields
        .get("JAVA")
        .map(|s| s.trim())
        .filter(|s| s.starts_with('/'))
        .map(String::from);
    let detected_memory_mb = fields
        .get("XMX_MB")
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|m| (256..=131_072).contains(m));
    let source_hint = fields
        .get("SOURCE")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "scan".to_string());
    let already_managed = managed_dirs.contains(&dir);

    Some(VpsDiscoveredInstance {
        work_dir: dir,
        suggested_name,
        server_type,
        game_version,
        jar_candidates,
        suggested_jar,
        port,
        eula_accepted,
        writable,
        already_managed,
        running_externally,
        detected_java_path,
        detected_memory_mb,
        source_hint,
    })
}

fn infer_server_type(
    has_neoforge_lib: bool,
    has_forge_lib: bool,
    has_fabric_dir: bool,
    has_paper_cfg: bool,
    jars: &[String],
) -> String {
    let lower_jars: Vec<String> =
        jars.iter().map(|j| j.to_ascii_lowercase()).collect();
    if has_neoforge_lib || lower_jars.iter().any(|j| j.contains("neoforge")) {
        "neoforge".to_string()
    } else if has_forge_lib || lower_jars.iter().any(|j| j.contains("forge")) {
        "forge".to_string()
    } else if has_fabric_dir || lower_jars.iter().any(|j| j.contains("fabric"))
    {
        "fabric".to_string()
    } else if has_paper_cfg
        || lower_jars.iter().any(|j| {
            j.contains("paper")
                || j.contains("purpur")
                || j.contains("spigot")
                || j.contains("leaf")
                || j.contains("folia")
        })
    {
        "paper".to_string()
    } else {
        "vanilla".to_string()
    }
}

fn pick_suggested_jar(
    server_type: &str,
    has_run_sh: bool,
    jars: &[String],
) -> String {
    if matches!(server_type, "forge" | "neoforge") && has_run_sh {
        return "run.sh".to_string();
    }
    if let Some(matched) = jars.iter().find(|j| {
        let lower = j.to_ascii_lowercase();
        lower != "run.sh" && lower.contains(server_type)
    }) {
        return matched.clone();
    }
    if let Some(server_jar) = jars.iter().find(|j| {
        let lower = j.to_ascii_lowercase();
        lower == "server.jar" || lower.contains("server")
    }) {
        return server_jar.clone();
    }
    jars.first()
        .cloned()
        .unwrap_or_else(|| "server.jar".to_string())
}

fn extract_mc_version_token(raw: &str) -> Option<String> {
    // Match standard Minecraft versions: 1.7..1.29(.z) or year-based 26.x(.z).
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        if bytes[i].is_ascii_digit()
            && (i == 0 || !bytes[i - 1].is_ascii_digit())
        {
            let start = i;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let major: u32 = raw[start..i].parse().ok().unwrap_or(0);
            if i < len
                && bytes[i] == b'.'
                && (major == 1 || (25..=40).contains(&major))
            {
                let minor_start = i + 1;
                let mut j = minor_start;
                while j < len && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j > minor_start {
                    let minor: u32 =
                        raw[minor_start..j].parse().ok().unwrap_or(999);
                    let valid_minor = if major == 1 {
                        (7..=30).contains(&minor)
                    } else {
                        minor <= 20
                    };
                    if valid_minor {
                        let mut end = j;
                        if end < len && bytes[end] == b'.' {
                            let patch_start = end + 1;
                            let mut k = patch_start;
                            while k < len && bytes[k].is_ascii_digit() {
                                k += 1;
                            }
                            if k > patch_start {
                                end = k;
                            }
                        }
                        return Some(raw[start..end].to_string());
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    None
}

fn infer_game_version(
    log_ver: Option<&str>,
    mc_lib_ver: Option<&str>,
    jar_ver: Option<&str>,
    versions_dirs: &[String],
    jars: &[String],
) -> Option<String> {
    if let Some(v) = log_ver.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(v.to_string());
    }
    if let Some(v) =
        mc_lib_ver.and_then(extract_mc_version_token).or_else(|| {
            mc_lib_ver
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
        })
    {
        return Some(v);
    }
    for v in versions_dirs {
        if let Some(tok) = extract_mc_version_token(v) {
            return Some(tok);
        }
    }
    if let Some(v) = jar_ver.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(v.to_string());
    }
    for j in jars {
        if let Some(tok) = extract_mc_version_token(j) {
            return Some(tok);
        }
    }
    None
}

/// Adopts an existing remote Minecraft server directory into the node's
/// managed instance group without modifying or overwriting its files.
pub(crate) async fn import_existing_instance(
    data: &Handle,
    node: &VpsNodeRecord,
    req: VpsInstanceImportRequest,
) -> Result<VpsInstance> {
    let raw_dir = validate_remote_abs_dir(&req.work_dir)?;
    let jar_name = sanitize_launch_target(&req.jar_name)?;
    if !(256..=131_072).contains(&req.memory_mb) {
        return Err(ErrorKind::InputError(
            "Memory allocation must be between 256 MB and 131072 MB"
                .to_string(),
        )
        .as_error());
    }
    if req.java_path.trim().is_empty() || !req.java_path.starts_with('/') {
        return Err(ErrorKind::InputError(
            "Java executable path must be an absolute path on the remote host"
                .to_string(),
        )
        .as_error());
    }
    if req.port == 0 {
        return Err(ErrorKind::InputError(
            "Server port must be between 1 and 65535".to_string(),
        )
        .as_error());
    }

    let session = get_or_connect_session(data, node).await?;
    let quoted_dir = shell_quote(&raw_dir)?;
    let quoted_jar = shell_quote(&jar_name)?;
    let verify_out = session
        .exec_bounded(
            &format!(
                r#"
set -e
RAW={quoted_dir}
if [ ! -d "$RAW" ] || [ -L "$RAW" ]; then
    echo "NOT_A_REAL_DIRECTORY" >&2
    exit 1
fi
CANON=$(readlink -f -- "$RAW")
if [ -z "$CANON" ] || [ ! -d "$CANON" ]; then
    echo "CANONICALIZE_FAILED" >&2
    exit 1
fi
if [ ! -f "$CANON"/{quoted_jar} ]; then
    echo "LAUNCH_TARGET_NOT_FOUND" >&2
    exit 1
fi
EULA=0
if [ -f "$CANON/eula.txt" ] && grep -Eq '^[[:space:]]*eula[[:space:]]*=[[:space:]]*true([[:space:]]|$)' "$CANON/eula.txt" 2>/dev/null; then
    EULA=1
fi
printf 'AXL_IMPORT_DIR=%s\nAXL_IMPORT_EULA=%s\n' "$CANON" "$EULA"
"#
            ),
            INSTANCE_OP_TIMEOUT,
        )
        .await?;
    if verify_out.exit_code != 0 {
        return Err(ErrorKind::InputError(format!(
            "Cannot import remote server directory (exit {}): {}",
            verify_out.exit_code,
            verify_out.stderr.trim()
        ))
        .as_error());
    }

    let canonical_dir = verify_out
        .stdout
        .lines()
        .find_map(|l| l.strip_prefix("AXL_IMPORT_DIR="))
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| s.starts_with('/'))
        .ok_or_else(|| {
            ErrorKind::OtherError(
                "Could not resolve canonical path of remote server directory"
                    .to_string(),
            )
            .as_error()
        })?;
    let eula_accepted = verify_out
        .stdout
        .lines()
        .find_map(|l| l.strip_prefix("AXL_IMPORT_EULA="))
        .map(|s| s.trim() == "1")
        .unwrap_or(false);

    // Reject duplicate adoption of the same canonical work_dir on this node.
    let existing = store::list_instances_for_node(data, &node.id).await?;
    if existing
        .iter()
        .any(|inst| inst.work_dir.trim_end_matches('/') == canonical_dir)
    {
        return Err(ErrorKind::InputError(format!(
            "Remote directory {canonical_dir} is already managed on this VPS node"
        ))
        .as_error());
    }

    let display_name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| {
            canonical_dir
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(&jar_name)
                .to_string()
        });
    let server_type = req.server_type.trim().to_ascii_lowercase();
    let trimmed_type = server_type.trim_start_matches('-');
    let slug_prefix = if trimmed_type.is_empty()
        || !trimmed_type
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        "imported"
    } else {
        &trimmed_type[..trimmed_type.len().min(32)]
    };
    let raw_instance_id = format!(
        "{}-{}",
        slug_prefix,
        &Uuid::new_v4().simple().to_string()[..8]
    );
    let instance_id = validate_instance_id(&raw_instance_id)?;
    let now = Utc::now().timestamp();
    let instance = VpsInstance {
        id: instance_id,
        node_id: node.id.clone(),
        name: display_name,
        jar_name,
        work_dir: canonical_dir,
        server_type: if server_type.is_empty() {
            "vanilla".to_string()
        } else {
            server_type
        },
        game_version: req.game_version.trim().to_string(),
        loader_version: req
            .loader_version
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        java_path: req.java_path.trim().to_string(),
        memory_mb: req.memory_mb,
        jvm_args: req.jvm_args,
        port: req.port,
        eula_accepted,
        created_at: now,
        updated_at: now,
    };

    store::insert_instance(data, &instance).await?;
    tracing::info!(
        target: "theseus::vps::instances",
        node_id = %node.id,
        instance_id = %instance.id,
        server_type = %instance.server_type,
        "Imported existing remote Minecraft server into node instance group"
    );
    Ok(instance)
}

const MAX_PROPERTIES_BYTES: usize = 512 * 1024;

/// Gracefully stops the instance (waiting up to 15s for exit) and starts it again.
pub(crate) async fn restart_instance(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
) -> Result<()> {
    tracing::info!(
        target: "theseus::vps::instances",
        instance_id = %instance.id,
        "Restarting remote VPS server instance"
    );
    stop_instance(data, node, instance).await?;
    for _ in 0..15 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if let Ok(m) = get_instance_metrics(data, node, instance).await
            && m.status != VpsInstanceStatus::Running
        {
            break;
        }
    }
    start_instance(data, node, instance).await
}

/// Reads `<work_dir>/server.properties` over SFTP.
pub(crate) async fn read_instance_properties(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
) -> Result<VpsPropertiesDocument> {
    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let canonical_dir =
        crate::api::vps::content::verify_registered_work_dir(&sftp, instance)
            .await?;
    let path = format!("{canonical_dir}/server.properties");

    let meta = match sftp.symlink_metadata(&path).await {
        Ok(meta) => meta,
        Err(russh_sftp::client::error::Error::Status(status))
            if status.status_code == StatusCode::NoSuchFile =>
        {
            return Ok(VpsPropertiesDocument {
                exists: false,
                content: String::new(),
            });
        }
        Err(e) => {
            return Err(ErrorKind::OtherError(format!(
                "Failed reading remote server.properties metadata: {e}"
            ))
            .as_error());
        }
    };
    if meta.is_symlink()
        || meta.file_type() == FileType::Symlink
        || !(meta.is_regular() || meta.file_type() == FileType::File)
    {
        return Err(ErrorKind::InputError(
            "Refusing to read symlinked or non-regular server.properties"
                .to_string(),
        )
        .as_error());
    }
    let size = meta.size.unwrap_or(0) as usize;
    if size > MAX_PROPERTIES_BYTES {
        return Err(ErrorKind::InputError(
            "server.properties exceeds 512 KiB limit".to_string(),
        )
        .as_error());
    }

    let file = sftp
        .open(&path)
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    let mut buf = Vec::with_capacity(size.min(MAX_PROPERTIES_BYTES));
    file.take((MAX_PROPERTIES_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    if buf.len() > MAX_PROPERTIES_BYTES {
        return Err(ErrorKind::InputError(
            "server.properties exceeds 512 KiB limit".to_string(),
        )
        .as_error());
    }

    Ok(VpsPropertiesDocument {
        exists: true,
        content: String::from_utf8_lossy(&buf).into_owned(),
    })
}

/// Atomically writes `<work_dir>/server.properties` over SFTP and syncs
/// `server-port` back into SQLite if changed.
pub(crate) async fn write_instance_properties(
    data: &Handle,
    node: &VpsNodeRecord,
    instance: &VpsInstance,
    content: &str,
) -> Result<VpsInstance> {
    if content.len() > MAX_PROPERTIES_BYTES {
        return Err(ErrorKind::InputError(
            "server.properties exceeds 512 KiB limit".to_string(),
        )
        .as_error());
    }

    let session = get_or_connect_session(data, node).await?;
    let sftp = session.open_sftp().await?;
    let canonical_dir =
        crate::api::vps::content::verify_registered_work_dir(&sftp, instance)
            .await?;
    let target_path = format!("{canonical_dir}/server.properties");
    let tmp_path =
        format!("{canonical_dir}/.server.properties.{}.tmp", Uuid::new_v4());

    match sftp.symlink_metadata(&target_path).await {
        Ok(meta) => {
            if meta.is_symlink() || meta.is_dir() {
                return Err(ErrorKind::InputError(
                    "Refusing to overwrite symlinked or directory server.properties"
                        .to_string(),
                )
                .as_error());
            }
        }
        Err(russh_sftp::client::error::Error::Status(status))
            if status.status_code == StatusCode::NoSuchFile => {}
        Err(e) => {
            return Err(ErrorKind::OtherError(format!(
                "Failed inspecting server.properties before write: {e}"
            ))
            .as_error());
        }
    }

    let mut file = sftp
        .open_with_flags(
            &tmp_path,
            OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
        )
        .await
        .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
    if let Err(e) = file.write_all(content.as_bytes()).await {
        drop(file);
        let _ = sftp.remove_file(&tmp_path).await;
        return Err(ErrorKind::OtherError(e.to_string()).as_error());
    }
    if let Err(e) = file.shutdown().await {
        drop(file);
        let _ = sftp.remove_file(&tmp_path).await;
        return Err(ErrorKind::OtherError(e.to_string()).as_error());
    }
    drop(file);

    let quoted_tmp = shell_quote(&tmp_path)?;
    let quoted_target = shell_quote(&target_path)?;
    let commit_script = format!(
        r#"
set -e
TMP={quoted_tmp}
TARGET={quoted_target}
if [ -L "$TARGET" ] || [ -d "$TARGET" ]; then
    rm -f -- "$TMP"
    echo "INVALID_TARGET_TYPE" >&2
    exit 44
fi
if ! mv -f -- "$TMP" "$TARGET"; then
    rm -f -- "$TMP"
    exit 45
fi
"#
    );
    let commit_out = session
        .commit_upload(sftp, &commit_script, INSTANCE_OP_TIMEOUT, &tmp_path)
        .await?;
    if commit_out.exit_code != 0 {
        if commit_out.exit_code == 44 {
            return Err(ErrorKind::InputError(
                "Refusing to overwrite symlinked or directory server.properties"
                    .to_string(),
            )
            .as_error());
        }
        return Err(ErrorKind::OtherError(format!(
            "Failed committing server.properties (exit {}): {}",
            commit_out.exit_code,
            commit_out.stderr.trim()
        ))
        .as_error());
    }

    let mut updated = instance.clone();
    if let Some(parsed_port) = parse_server_port_from_properties(content)
        && parsed_port != updated.port
    {
        updated.port = parsed_port;
        updated.updated_at = Utc::now().timestamp();
        let _ = store::update_instance_port(
            data,
            &updated.id,
            parsed_port,
            updated.updated_at,
        )
        .await?;
    }

    tracing::info!(
        target: "theseus::vps::instances",
        instance_id = %instance.id,
        bytes = content.len(),
        "Saved remote server.properties via SFTP"
    );
    Ok(updated)
}

fn parse_server_port_from_properties(content: &str) -> Option<u16> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with('!')
        {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=')
            && k.trim() == "server-port"
            && let Ok(port) = v.trim().parse::<u16>()
            && port >= 1
        {
            return Some(port);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repair_uses_only_failed_manifest_entries() {
        let files = ["a", "b", "c"].map(|s| PackDownload {
            path: s.into(),
            url: format!("https://example.com/{s}"),
            integrity: Integrity::default(),
        });
        let failed = missing_pack_files(&files, "101").unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].path, "b");
        assert!(missing_pack_files(&files, "111").unwrap().is_empty());
        assert_eq!(missing_pack_files(&files, "000").unwrap().len(), 3);
        for invalid in ["", "10", "1010", "1?0"] {
            assert!(missing_pack_files(&files, invalid).is_err());
        }
    }

    #[test]
    fn pack_script_preserves_hashes_and_quotes_file_arguments() {
        let mut file = PackDownload {
            path: "mods/Player's Map.jar".into(),
            url: "https://cdn.modrinth.com/test.jar?a=1&b=2".into(),
            integrity: Integrity {
                sha512: Some("A".repeat(128)),
                sha1: Some("b".repeat(40)),
                size: Some(128),
                ..Integrity::default()
            },
        };
        let build = |file: &PackDownload| {
            pack_download_script(
                "set -e\n".into(),
                std::slice::from_ref(file),
                "installer.jar",
                false,
            )
        };
        let script = build(&file).unwrap();
        assert!(script.contains("printf 'axolotl-file 0\\n'"));
        assert_eq!(download_progress_index("axolotl-file 0"), Some(0));
        assert_eq!(download_progress_index("axolotl-file false"), None);
        assert_eq!(download_progress_index("1"), None);
        assert!(script.contains(&format!(
            "fetch_pack_file 'mods/Player'\\''s Map.jar' '{}' '{}' '{}' '128'",
            file.url,
            "a".repeat(128),
            "b".repeat(40)
        )));
        file.path = "installer.jar".into();
        assert!(build(&file).is_err());
        file.path = "mods/mod.jar".into();
        file.url = "http://example.com/mod.jar".into();
        assert!(build(&file).is_err());
    }

    #[test]
    fn mixed_progress_and_status_output_preserves_verification_results() {
        let files =
            ["mods/a.jar", "mods/b.jar", "mods/c.jar"].map(|s| PackDownload {
                path: s.into(),
                url: format!("https://example.com/{s}"),
                integrity: Integrity::default(),
            });

        let mut status = String::new();
        let mut progress = Vec::new();
        for line in [
            "axolotl-file 0",
            "1",
            "axolotl-file 1",
            "0",
            "axolotl-file 99",
            "axolotl-file 2",
            "1",
        ] {
            consume_pack_download_line(line, &files, &mut status, |msg| {
                progress.push(msg);
            });
        }
        assert_eq!(
            progress,
            vec![
                "[1/3] VPS downloading mods/a.jar",
                "[2/3] VPS downloading mods/b.jar",
                "[3/3] VPS downloading mods/c.jar",
            ]
        );
        assert_eq!(status, "101");
        let missing = missing_pack_files(&files, &status).unwrap();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].path, "mods/b.jar");

        // Unexpected non-progress stdout noise mixed with valid lines must be rejected.
        let mut noisy_status = String::new();
        let mut noisy_progress = Vec::new();
        for line in [
            "axolotl-file 0",
            "1",
            "unexpected stdout banner",
            "axolotl-file 1",
            "1",
            "axolotl-file 2",
            "1",
        ] {
            consume_pack_download_line(
                line,
                &files,
                &mut noisy_status,
                |msg| noisy_progress.push(msg),
            );
        }
        assert_eq!(noisy_progress.len(), 3);
        assert_eq!(noisy_status, "1?11");
        assert!(missing_pack_files(&files, &noisy_status).is_err());

        // Malformed progress marker must poison status instead of being silently ignored.
        let mut bad_marker_status = String::new();
        for line in ["axolotl-file nope", "1", "1"] {
            consume_pack_download_line(
                line,
                &files,
                &mut bad_marker_status,
                |_| {},
            );
        }
        assert_eq!(bad_marker_status, "?11");
        assert!(missing_pack_files(&files, &bad_marker_status).is_err());
    }

    #[test]
    fn validate_https_url_rejects_non_https_and_credentials() {
        assert!(
            validate_https_url(
                "https://piston-data.mojang.com/v1/objects/server.jar"
            )
            .is_ok()
        );
        assert!(validate_https_url("http://example.com/server.jar").is_err());
        assert!(validate_https_url("file:///etc/passwd").is_err());
        assert!(
            validate_https_url("https://user:pass@example.com/server.jar")
                .is_err()
        );
        assert!(validate_https_url("https://").is_err());
        assert!(validate_https_url("").is_err());
    }

    #[test]
    fn expected_jar_checksum_requires_valid_sha1_or_sha256() {
        let sha1 = "A".repeat(40);
        assert_eq!(
            ExpectedJarChecksum::parse(Some(&sha1)).unwrap(),
            ExpectedJarChecksum::Sha1("a".repeat(40))
        );
        assert_eq!(
            ExpectedJarChecksum::parse(Some(&format!("sha1:{sha1}"))).unwrap(),
            ExpectedJarChecksum::Sha1("a".repeat(40))
        );

        let sha256 = "B".repeat(64);
        assert_eq!(
            ExpectedJarChecksum::parse(Some(&sha256)).unwrap(),
            ExpectedJarChecksum::Sha256("b".repeat(64))
        );
        assert_eq!(
            ExpectedJarChecksum::parse(Some(&format!("sha256:{sha256}")))
                .unwrap(),
            ExpectedJarChecksum::Sha256("b".repeat(64))
        );

        assert!(ExpectedJarChecksum::parse(None).is_err());
        assert!(ExpectedJarChecksum::parse(Some("")).is_err());
        assert!(ExpectedJarChecksum::parse(Some("   ")).is_err());
        assert!(ExpectedJarChecksum::parse(Some("deadbeef")).is_err());
        assert!(ExpectedJarChecksum::parse(Some(&"g".repeat(40))).is_err());
        assert!(ExpectedJarChecksum::parse(Some("sha1:1234")).is_err());
        assert!(ExpectedJarChecksum::parse(Some("sha256:1234")).is_err());
    }

    #[test]
    fn expected_jar_checksum_verifies_bytes() {
        let payload = b"minecraft-server-jar-bytes";
        let sha1 = sha1_smol::Sha1::from(payload).hexdigest();
        let sha256 = format!("{:x}", Sha256::digest(payload));

        let c1 = ExpectedJarChecksum::parse(Some(&sha1)).unwrap();
        assert!(c1.verify_bytes(payload).is_ok());
        assert!(c1.verify_bytes(b"tampered").is_err());

        let c2 = ExpectedJarChecksum::parse(Some(&sha256)).unwrap();
        assert!(c2.verify_bytes(payload).is_ok());
        assert!(c2.verify_bytes(b"tampered").is_err());
    }

    #[test]
    fn kill_instance_script_stops_backend_first_and_verifies_proc_identity() {
        let instance = VpsInstance {
            id: "paper-1234abcd".to_string(),
            node_id: "node-1".to_string(),
            name: "Paper".to_string(),
            jar_name: "server.jar".to_string(),
            work_dir: "/home/axolotl/axolotl-servers/paper-1234abcd"
                .to_string(),
            server_type: "paper".to_string(),
            game_version: "1.21.4".to_string(),
            loader_version: None,
            java_path: "/usr/bin/java".to_string(),
            memory_mb: 4096,
            jvm_args: vec![],
            port: 25565,
            eula_accepted: true,
            created_at: 0,
            updated_at: 0,
        };
        let script =
            build_kill_instance_script(VpsKeepaliveBackend::Tmux, &instance)
                .unwrap();

        let tmux_pos = script.find("tmux kill-session").unwrap();
        let kill9_pos = script.find("kill -9").unwrap();
        assert!(tmux_pos < kill9_pos);
        assert!(script.contains("readlink -f -- \"/proc/$CANDIDATE/cwd\""));
        assert!(script.contains("[ \"$BOOT_ID\" = \"$RECORDED_BOOT_ID\" ]"));
        assert!(
            script.contains("[ \"$START_TICKS\" = \"$RECORDED_START_TICKS\" ]")
        );
        assert!(
            script
                .find("INSTANCE_PROCESS_IDENTITY_UNAVAILABLE")
                .unwrap()
                < kill9_pos
        );
    }

    #[test]
    fn sanitize_jar_filename_rejects_unsafe_names() {
        assert_eq!(sanitize_jar_filename("server.jar").unwrap(), "server.jar");
        assert!(sanitize_jar_filename("../evil.jar").is_err());
        assert!(sanitize_jar_filename("-evil.jar").is_err());
        assert!(sanitize_jar_filename(".hidden.jar").is_err());
        assert!(sanitize_jar_filename("server.sh").is_err());
        assert_eq!(sanitize_launch_target("run.sh").unwrap(), "run.sh");
        assert!(sanitize_launch_target("evil.sh").is_err());
    }

    #[test]
    fn validate_destroyable_work_dir_blocks_system_and_home_paths() {
        assert!(validate_destroyable_work_dir("/").is_err());
        assert!(validate_destroyable_work_dir("/opt").is_err());
        assert!(validate_destroyable_work_dir("/home/ubuntu").is_err());
        assert!(validate_destroyable_work_dir("/etc/minecraft").is_err());
        assert!(validate_destroyable_work_dir("/var/games").is_err());
        assert!(validate_destroyable_work_dir("/home/u/../etc").is_err());
        assert_eq!(
            validate_destroyable_work_dir("/opt/mc-survival/").unwrap(),
            "/opt/mc-survival"
        );
        assert_eq!(
            validate_destroyable_work_dir("/home/ubuntu/servers/fabric-1")
                .unwrap(),
            "/home/ubuntu/servers/fabric-1"
        );
    }

    #[test]
    fn parse_discovered_instances_handles_motd_and_infers_metadata() {
        let output = r#"
Welcome to Ubuntu 24.04 LTS
AXL_DISC_BEGIN
DIR=/opt/mc-fabric
SOURCE=running_process
WRITABLE=1
RUNNING=1
JAVA=/home/mc/.axolotl/runtimes/temurin-21/bin/java
XMX_MB=4096
PORT=25570
EULA=1
HAS_RUN_SH=0
HAS_FABRIC_DIR=1
HAS_NEOFORGE_LIB=0
HAS_FORGE_LIB=0
HAS_PAPER_CFG=0
JARS=fabric-server-mc.1.21.4-loader.0.16.10-launcher.1.0.1.jar
VERSIONS_DIRS=1.21.4
LOG_VER=
AXL_DISC_END
AXL_DISC_BEGIN
DIR=/home/mc/vanilla-26
SOURCE=scan
WRITABLE=1
RUNNING=0
JAVA=
XMX_MB=
PORT=25565
EULA=1
HAS_RUN_SH=0
HAS_FABRIC_DIR=0
HAS_NEOFORGE_LIB=0
HAS_FORGE_LIB=0
HAS_PAPER_CFG=0
JARS=server.jar
VERSIONS_DIRS=
LOG_VER=26.1.2
AXL_DISC_END
AXL_DISC_DONE
"#;
        let managed = HashSet::from(["/home/mc/vanilla-26".to_string()]);
        let list = parse_discovered_instances(output, &managed);
        assert_eq!(list.len(), 2);

        assert_eq!(list[0].work_dir, "/opt/mc-fabric");
        assert_eq!(list[0].server_type, "fabric");
        assert_eq!(list[0].game_version.as_deref(), Some("1.21.4"));
        assert_eq!(list[0].port, 25570);
        assert!(list[0].running_externally);
        assert_eq!(list[0].detected_memory_mb, Some(4096));
        assert!(!list[0].already_managed);

        assert_eq!(list[1].work_dir, "/home/mc/vanilla-26");
        assert_eq!(list[1].server_type, "vanilla");
        assert_eq!(list[1].game_version.as_deref(), Some("26.1.2"));
        assert!(list[1].already_managed);
    }

    #[test]
    fn parse_discovered_instances_uses_mc_lib_and_jar_version_fallbacks() {
        let output = r#"
AXL_DISC_BEGIN
DIR=/opt/nf12111
SOURCE=running_process
WRITABLE=0
RUNNING=1
JAVA=/opt/azul/zulu25/bin/java
XMX_MB=5120
PORT=25565
EULA=1
HAS_RUN_SH=1
HAS_FABRIC_DIR=0
HAS_NEOFORGE_LIB=1
HAS_FORGE_LIB=0
HAS_PAPER_CFG=0
JARS=
VERSIONS_DIRS=
MC_LIB_VER=1.21.11
LOG_VER=
JAR_VER=
AXL_DISC_END
AXL_DISC_BEGIN
DIR=/opt/vanilla-b
SOURCE=scan
WRITABLE=0
RUNNING=0
JAVA=/opt/azul/zulu25/bin/java
XMX_MB=2048
PORT=25567
EULA=1
HAS_RUN_SH=0
HAS_FABRIC_DIR=0
HAS_NEOFORGE_LIB=0
HAS_FORGE_LIB=0
HAS_PAPER_CFG=0
JARS=server.jar
VERSIONS_DIRS=
MC_LIB_VER=
LOG_VER=
JAR_VER=1.21.11
AXL_DISC_END
AXL_DISC_DONE
"#;
        let list = parse_discovered_instances(output, &HashSet::new());
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].server_type, "neoforge");
        assert_eq!(list[0].game_version.as_deref(), Some("1.21.11"));
        assert_eq!(list[0].suggested_jar, "run.sh");
        assert!(list[0].running_externally);
        assert_eq!(
            list[0].detected_java_path.as_deref(),
            Some("/opt/azul/zulu25/bin/java")
        );
        assert_eq!(list[0].detected_memory_mb, Some(5120));

        assert_eq!(list[1].server_type, "vanilla");
        assert_eq!(list[1].game_version.as_deref(), Some("1.21.11"));
        assert!(!list[1].running_externally);
        assert_eq!(list[1].detected_memory_mb, Some(2048));
    }

    #[test]
    fn has_nested_managed_child_detects_nested_and_duplicate_dirs() {
        let mk = |id: &str, name: &str, dir: &str| VpsInstance {
            id: id.to_string(),
            node_id: "node-1".to_string(),
            name: name.to_string(),
            jar_name: "server.jar".to_string(),
            work_dir: dir.to_string(),
            server_type: "vanilla".to_string(),
            game_version: "1.21.4".to_string(),
            loader_version: None,
            java_path: "/usr/bin/java".to_string(),
            memory_mb: 2048,
            jvm_args: vec![],
            port: 25565,
            eula_accepted: true,
            created_at: 0,
            updated_at: 0,
        };
        let siblings = vec![
            mk("parent", "Parent", "/opt/mc"),
            mk("child", "Child", "/opt/mc/sub-server"),
            mk("other", "Other", "/opt/mc-other"),
        ];
        assert!(
            has_nested_managed_child("/opt/mc/sub-server", "parent", &siblings)
                .is_some()
        );
        assert!(
            has_nested_managed_child("/opt/mc/sub", "parent", &siblings)
                .is_none()
        );
        assert!(
            has_nested_managed_child("/opt/mc", "parent", &siblings).is_some()
        );
        assert!(
            has_nested_managed_child("/opt/mc/sub-server", "child", &siblings)
                .is_none()
        );
        assert!(
            has_nested_managed_child("/opt/mc-other", "other", &siblings)
                .is_none()
        );
    }

    #[test]
    fn validate_remote_abs_dir_and_destroyable_reject_trailing_whitespace() {
        assert!(validate_remote_abs_dir("/opt/mc ").is_err());
        assert!(validate_remote_abs_dir(" /opt/mc").is_err());
        assert!(validate_destroyable_work_dir("/opt/mc/server ").is_err());
        assert!(validate_destroyable_work_dir(" /opt/mc/server").is_err());
    }

    #[test]
    fn kill_instance_script_refuses_heuristic_or_ambiguous_external_match() {
        let instance = VpsInstance {
            id: "paper-1234abcd".to_string(),
            node_id: "node-1".to_string(),
            name: "Paper".to_string(),
            jar_name: "server.jar".to_string(),
            work_dir: "/opt/vanilla-b".to_string(),
            server_type: "vanilla".to_string(),
            game_version: "1.21.4".to_string(),
            loader_version: None,
            java_path: "/usr/bin/java".to_string(),
            memory_mb: 2048,
            jvm_args: vec![],
            port: 25565,
            eula_accepted: true,
            created_at: 0,
            updated_at: 0,
        };
        let script =
            build_kill_instance_script(VpsKeepaliveBackend::Tmux, &instance)
                .unwrap();
        assert!(script.contains("EXT_CONFIDENCE\" != \"exact\""));
        assert!(script.contains("EXTERNAL_PROCESS_AMBIGUOUS"));
    }
}
