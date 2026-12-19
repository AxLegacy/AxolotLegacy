// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! Root login detection and guided auto-demotion to a dedicated non-sudo
//! Linux user (default `axolotl-manage`).
//!
//! Supports two demoted authentication modes:
//! - `Ed25519Key`: generates a fresh Ed25519 keypair, installs `~/.ssh/authorized_keys`,
//!   runs `usermod -p '*'` + `restorecon -R` (works even when `PasswordAuthentication no`).
//! - `RandomPassword`: generates a 16-char cryptographically random complex password,
//!   sets it via `chpasswd` over stdin, and stores it exclusively in OS Keyring.
//!
//! Security invariants:
//! - NEVER modifies `/etc/ssh/sshd_config`. Only runs read-only `sshd -T` to
//!   surface `AllowUsers` / `AllowGroups` / `PasswordAuthentication` policy.
//! - Immediately disconnects the temporary root session and zeroizes all root
//!   credential material after provisioning, before verifying the new login.

use std::time::Duration;

use chrono::Utc;
use ring::rand::{SecureRandom, SystemRandom};
use russh::keys::ssh_key::LineEnding;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::api::vps::metrics::probe_host_environment;
use crate::api::vps::secrets::{
    VpsSecretMaterial, finish_credential_operation, persist_new_credentials,
    remove_draft_keypair, verify_keyring_writable,
};
use crate::api::vps::shell::{shell_quote, validate_host, validate_username};
use crate::api::vps::ssh::{
    connect_ephemeral, generate_raw_ed25519_key, get_connection_state,
    materialize_auth_input,
};
use crate::api::vps::types::{
    VpsAuthInput, VpsAuthKind, VpsNode, VpsNodeRecord, VpsRootDemoteAuthMode,
    VpsRootDemotePreflight, VpsRootDemoteResult,
};
use crate::state::store::{Handle, vps as store};
use crate::{ErrorKind, Result};

const DEMOTE_CMD_TIMEOUT: Duration = Duration::from_secs(20);

const UPPER: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
const LOWER: &[u8] = b"abcdefghijkmnopqrstuvwxyz";
const DIGITS: &[u8] = b"23456789";
const SYMBOLS: &[u8] = b"!@#$%^&*()-_=+[]{}";
const ALL_CHARS: &[u8] =
    b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789!@#$%^&*()-_=+[]{}";

/// Generates a 16-character cryptographically random complex password containing
/// at least one uppercase letter, lowercase letter, digit, and symbol.
pub(crate) fn generate_complex_password_16() -> Result<Zeroizing<String>> {
    let rng = SystemRandom::new();
    let mut rand_bytes = Zeroizing::new([0_u8; 64]);
    rng.fill(&mut *rand_bytes).map_err(|_| {
        ErrorKind::OtherError(
            "Failed to obtain OS randomness for password generation"
                .to_string(),
        )
        .as_error()
    })?;

    let mut chars = Vec::with_capacity(16);
    chars.push(UPPER[(rand_bytes[0] as usize) % UPPER.len()]);
    chars.push(LOWER[(rand_bytes[1] as usize) % LOWER.len()]);
    chars.push(DIGITS[(rand_bytes[2] as usize) % DIGITS.len()]);
    chars.push(SYMBOLS[(rand_bytes[3] as usize) % SYMBOLS.len()]);
    for &b in &rand_bytes[4..16] {
        chars.push(ALL_CHARS[(b as usize) % ALL_CHARS.len()]);
    }

    // Fisher-Yates shuffle using remaining OS random bytes.
    for i in (1..chars.len()).rev() {
        let j = (rand_bytes[16 + i] as usize) % (i + 1);
        chars.swap(i, j);
    }

    let password = String::from_utf8(chars).map_err(|_| {
        ErrorKind::OtherError("Invalid UTF-8 in generated password".to_string())
            .as_error()
    })?;
    Ok(Zeroizing::new(password))
}

/// Runs a read-only preflight check over a temporary root session (verifying root
/// credentials in the process):
/// - checks if `target_username` already exists
/// - checks SELinux status
/// - inspects `sshd -T` for `allowusers` / `allowgroups` / `passwordauthentication`
///   without ever modifying `sshd_config`
pub(crate) async fn preflight_root_demotion(
    data: &Handle,
    host: &str,
    port: u16,
    root_auth: &VpsAuthInput,
    target_username: &str,
) -> Result<VpsRootDemotePreflight> {
    let host = validate_host(host)?;
    let target_username = validate_username(target_username)?;
    if target_username == "root" {
        return Err(ErrorKind::InputError(
            "Demotion target username cannot be 'root'".to_string(),
        )
        .as_error());
    }

    // Step 0 (#16): Fail fast BEFORE creating any remote Linux user if the OS
    // keyring cannot store credentials.
    verify_keyring_writable()?;

    let (auth_kind, secret, _, _) = materialize_auth_input(root_auth).await?;
    let session = connect_ephemeral(
        data,
        &host,
        port,
        "root",
        auth_kind,
        secret.as_ref(),
    )
    .await?;

    let quoted_user = shell_quote(&target_username)?;
    let script = format!(
        r#"
if id -u {quoted_user} >/dev/null 2>&1; then echo "USER_EXISTS=1"; else echo "USER_EXISTS=0"; fi
if command -v getenforce >/dev/null 2>&1 && [ "$(getenforce 2>/dev/null)" = "Enforcing" ]; then echo "SELINUX=1"; else echo "SELINUX=0"; fi
SSHD_BIN=$(command -v sshd || echo /usr/sbin/sshd)
if [ -x "$SSHD_BIN" ]; then
    SSHD_OUT=$("$SSHD_BIN" -T 2>/dev/null)
    SSHD_RC=$?
    if [ "$SSHD_RC" -eq 0 ] && [ -n "$SSHD_OUT" ]; then
        echo "SSHD_T_OK=1"
        printf '%s\n' "$SSHD_OUT" | awk '/^(allowusers|allowgroups|passwordauthentication) /{{print "SSHD_" toupper($1) "=" substr($0, length($1)+2)}}'
    else
        echo "SSHD_T_OK=0"
    fi
else
    echo "SSHD_T_OK=0"
fi
"#
    );

    let output = session.exec_bounded(&script, DEMOTE_CMD_TIMEOUT).await;
    // Always disconnect temporary root session immediately.
    session.disconnect().await;
    drop(secret);

    let output = output?;
    Ok(parse_root_demote_preflight(
        host,
        port,
        target_username,
        &output.stdout,
    ))
}

fn parse_root_demote_preflight(
    host: String,
    port: u16,
    target_username: String,
    stdout: &str,
) -> VpsRootDemotePreflight {
    let mut user_already_exists = false;
    let mut selinux_enforcing = false;
    let mut sshd_t_ok = false;
    let mut password_auth_enabled: Option<bool> = None;
    let mut allow_users_lines: Vec<String> = Vec::new();
    let mut allow_groups_lines: Vec<String> = Vec::new();

    for line in stdout.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(v) = line.strip_prefix("USER_EXISTS=") {
            user_already_exists = v.trim() == "1";
        } else if let Some(v) = line.strip_prefix("SELINUX=") {
            selinux_enforcing = v.trim() == "1";
        } else if let Some(v) = line.strip_prefix("SSHD_T_OK=") {
            sshd_t_ok = v.trim() == "1";
        } else if let Some(v) =
            line.strip_prefix("SSHD_PASSWORDAUTHENTICATION=")
        {
            let val = v.trim();
            if val.eq_ignore_ascii_case("yes") {
                password_auth_enabled = Some(true);
            } else if val.eq_ignore_ascii_case("no") {
                password_auth_enabled = Some(false);
            }
        } else if let Some(v) = line.strip_prefix("SSHD_ALLOWUSERS=") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                allow_users_lines.push(trimmed.to_string());
            }
        } else if let Some(v) = line.strip_prefix("SSHD_ALLOWGROUPS=") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                allow_groups_lines.push(trimmed.to_string());
            }
        }
    }

    let sshd_config_verified = sshd_t_ok && password_auth_enabled.is_some();
    if !sshd_t_ok {
        password_auth_enabled = None;
    }

    let allow_users_line = if allow_users_lines.is_empty() {
        None
    } else {
        Some(allow_users_lines.join("\n"))
    };
    let allow_groups_line = if allow_groups_lines.is_empty() {
        None
    } else {
        Some(allow_groups_lines.join("\n"))
    };

    let has_allow_users_restriction = !allow_users_lines.is_empty()
        && !allow_users_lines
            .iter()
            .any(|line| line.split_whitespace().any(|u| u == target_username));
    let has_allow_groups_restriction = !allow_groups_lines.is_empty();

    VpsRootDemotePreflight {
        host,
        port,
        target_username,
        user_already_exists,
        selinux_enforcing,
        sshd_config_verified,
        password_auth_enabled,
        has_allow_users_restriction,
        has_allow_groups_restriction,
        allow_users_line,
        allow_groups_line,
        can_proceed_without_sshd_edit: !has_allow_users_restriction
            && !has_allow_groups_restriction,
    }
}

/// Executes the guided Root -> non-sudo user demotion end to end:
/// 1. Generates fresh credentials locally (either Ed25519 keypair or 16-char complex password)
/// 2. Connects temporarily as `root`
/// 3. Creates `target_username` (without sudo) and configures auth
/// 4. Disconnects root and zeroizes root credentials immediately
/// 5. Connects as `target_username` with the new credentials to verify access
/// 6. Persists the demoted node + new credentials (OS Keyring) and returns the saved `VpsNode`
pub(crate) async fn execute_root_demotion(
    data: &Handle,
    node_name: &str,
    host: &str,
    port: u16,
    root_auth: &VpsAuthInput,
    target_username: &str,
    auth_mode: VpsRootDemoteAuthMode,
) -> Result<VpsRootDemoteResult> {
    let host = validate_host(host)?;
    let target_username = validate_username(target_username)?;
    if target_username == "root" {
        return Err(ErrorKind::InputError(
            "Demotion target username cannot be 'root'".to_string(),
        )
        .as_error());
    }

    // Step 0 (#16): Fail fast BEFORE creating any remote Linux user if the OS
    // keyring cannot store credentials.
    verify_keyring_writable()?;

    // Step 1: Generate fresh credentials locally according to selected mode.
    let (new_auth_kind, new_secret, new_public_openssh, provision_auth_snippet) =
        match auth_mode {
            VpsRootDemoteAuthMode::Ed25519Key => {
                let new_private_key = generate_raw_ed25519_key()?;
                let pubkey =
                    new_private_key.public_key().to_openssh().map_err(|e| {
                        ErrorKind::OtherError(format!(
                            "Failed to encode OpenSSH public key: {e}"
                        ))
                        .as_error()
                    })?;
                let pem = Zeroizing::new(
                    new_private_key
                        .to_openssh(LineEnding::LF)
                        .map_err(|e| {
                            ErrorKind::OtherError(format!(
                                "Failed to serialize Ed25519 private key: {e}"
                            ))
                            .as_error()
                        })?
                        .to_string(),
                );
                let quoted_pubkey = shell_quote(&pubkey)?;
                let snippet = format!(
                    r#"
# Unlock password field with '*' so distros that lock new accounts with '!'
# (including Alpine/BusyBox adduser -D) still permit SSH public-key authentication
# without enabling password login.
if command -v usermod >/dev/null 2>&1; then
    usermod -p '*' "$TARGET_USER" 2>/dev/null || true
elif command -v chpasswd >/dev/null 2>&1; then
    printf '%s:*\n' "$TARGET_USER" | chpasswd -e 2>/dev/null || true
fi

USER_HOME=$(su -s /bin/sh -c 'set -eu
    umask 077
    mkdir -p "$HOME/.ssh"
    chmod 700 "$HOME/.ssh"
    printf "%s\n" "$1" >> "$HOME/.ssh/authorized_keys"
    chmod 600 "$HOME/.ssh/authorized_keys"
    printf "%s\n" "$HOME"
' "$TARGET_USER" sh {quoted_pubkey})
if [ -n "$USER_HOME" ] && [ -d "$USER_HOME/.ssh" ] &&
   command -v restorecon >/dev/null 2>&1 &&
   restorecon -R "$USER_HOME/.ssh" 2>/dev/null; then
    echo "SELINUX_RELABELED=1"
fi
"#
                );
                (
                    VpsAuthKind::GeneratedKey,
                    VpsSecretMaterial {
                        password: None,
                        private_key_pem: Some(pem),
                        passphrase: None,
                    },
                    Some(pubkey),
                    snippet,
                )
            }
            VpsRootDemoteAuthMode::RandomPassword => {
                let password = generate_complex_password_16()?;
                let snippet = r#"
if ! command -v chpasswd >/dev/null 2>&1; then
    echo "NO_CHPASSWD_TOOL" >&2
    exit 14
fi
echo "SELINUX_RELABELED=0"
"#
                .to_string();
                (
                    VpsAuthKind::Password,
                    VpsSecretMaterial {
                        password: Some(password),
                        private_key_pem: None,
                        passphrase: None,
                    },
                    None,
                    snippet,
                )
            }
        };

    // Step 2 & 3: Ephemeral root session creates restricted user & deploys auth.
    let selinux_relabeled = {
        let quoted_user = shell_quote(&target_username)?;
        let (root_auth_kind, root_secret, _, _) =
            materialize_auth_input(root_auth).await?;
        let root_session = connect_ephemeral(
            data,
            &host,
            port,
            "root",
            root_auth_kind,
            root_secret.as_ref(),
        )
        .await?;

        let provision_script =
            build_provision_script(&quoted_user, &provision_auth_snippet);

        let provision_res: Result<bool> = async {
            let output = root_session
                .exec_bounded(&provision_script, DEMOTE_CMD_TIMEOUT)
                .await?;
            if output.exit_code != 0 {
                return Err(ErrorKind::OtherError(format!(
                    "Failed to create restricted user '{target_username}' (exit {}): {}",
                    output.exit_code,
                    output.stderr.trim()
                ))
                .as_error());
            }

            if auth_mode == VpsRootDemoteAuthMode::RandomPassword {
                let password = new_secret.password.as_ref().ok_or_else(|| {
                    ErrorKind::OtherError(
                        "Missing generated password for random-password demotion"
                            .to_string(),
                    )
                    .as_error()
                })?;
                let payload = Zeroizing::new(format!(
                    "{target_username}:{}\n",
                    password.as_str()
                ));
                let chpasswd_output = root_session
                    .exec_with_stdin(
                        "PATH=/usr/sbin:/sbin:$PATH chpasswd",
                        payload.as_bytes(),
                        DEMOTE_CMD_TIMEOUT,
                    )
                    .await
                    .map_err(|e| {
                        ErrorKind::OtherError(format!(
                            "Failed to set password for '{target_username}' via chpasswd: {e}"
                        ))
                        .as_error()
                    })?;
                drop(payload);

                if chpasswd_output.exit_code != 0 {
                    let raw_stderr = chpasswd_output.stderr.trim();
                    let safe_stderr = if raw_stderr.contains(password.as_str()) {
                        "[redacted]"
                    } else {
                        raw_stderr
                    };
                    return Err(ErrorKind::OtherError(format!(
                        "Failed to set password for '{target_username}' via chpasswd (exit {}): {}",
                        chpasswd_output.exit_code, safe_stderr
                    ))
                    .as_error());
                }
            }

            Ok(output.stdout.contains("SELINUX_RELABELED=1"))
        }
        .await;

        // Immediately close root session and drop/zeroize root credentials!
        root_session.disconnect().await;
        drop(root_secret);

        provision_res?
    };

    // Step 5: Verify login with the new restricted user + new credentials.
    // Never delete the newly created remote user on verification failure (#16);
    // report completed steps clearly so the administrator can recover safely.
    let verify_session = connect_ephemeral(
        data,
        &host,
        port,
        &target_username,
        new_auth_kind,
        Some(&new_secret),
    )
    .await
    .map_err(|e| {
        ErrorKind::OtherError(format!(
            "[Completed: created remote user '{target_username}' and configured auth; Pending: SSH verification & local save] Verification login failed (the remote account was NOT deleted — check sshd AllowUsers/AllowGroups/PasswordAuthentication, or add '{target_username}' manually after fixing sshd): {e}"
        ))
        .as_error()
    })?;

    let host_info_res = probe_host_environment(&verify_session).await;
    verify_session.disconnect().await;
    let host_info = host_info_res.map_err(|e| {
        ErrorKind::OtherError(format!(
            "[Completed: created & verified remote user '{target_username}'; Pending: host probe & local save] Host probe failed (the remote account was preserved): {e}"
        ))
        .as_error()
    })?;

    // Step 6: Persist new credentials to OS Keyring and node metadata to SQLite.
    let node_id = Uuid::new_v4().to_string();
    let cred_ref = Uuid::new_v4().to_string();
    persist_new_credentials(data, &cred_ref, &new_secret)
        .await
        .map_err(|e| {
            ErrorKind::OtherError(format!(
                "[Completed: created & verified remote user '{target_username}'; Failed: OS keyring save] Could not store credentials in system keyring (the remote account was preserved and no plaintext credentials were written to disk): {e}"
            ))
            .as_error()
        })?;
    drop(new_secret);

    let now = Utc::now().timestamp();
    let trimmed_name = node_name.trim();
    let final_name = if trimmed_name.is_empty() {
        format!("{target_username}@{host}")
    } else {
        trimmed_name.to_string()
    };

    let record = VpsNodeRecord {
        id: node_id,
        name: final_name,
        host,
        port,
        username: target_username.clone(),
        auth_kind: new_auth_kind,
        credential_ref: Some(cred_ref.clone()),
        has_passphrase: false,
        public_key_openssh: new_public_openssh,
        arch: Some(host_info.arch),
        libc: Some(host_info.libc),
        os_pretty_name: Some(host_info.os_pretty_name),
        keepalive_backend: host_info.keepalive_backend,
        created_at: now,
        updated_at: now,
    };
    let saved = store::insert_node(data, &record).await.map_err(|e| {
        ErrorKind::OtherError(format!(
            "[Completed: created & verified remote user '{target_username}'; Failed: local database save] Failed to record demoted node (the remote account was preserved): {e}"
        ))
        .as_error()
    });
    finish_credential_operation(data, &cred_ref).await;
    saved?;

    // Clear any generated root draft keypair now that demotion succeeded (#20).
    if let VpsAuthInput::GeneratedKey { draft_key_id } = root_auth {
        remove_draft_keypair(draft_key_id);
    }

    tracing::info!(
        target: "theseus::vps::demote",
        node_id = %record.id,
        target_username = %target_username,
        auth_mode = ?auth_mode,
        selinux_relabeled,
        "Root auto-demotion completed; root session disconnected and zeroized"
    );

    let node = VpsNode {
        id: record.id.clone(),
        name: record.name,
        host: record.host,
        port: record.port,
        username: record.username,
        auth_kind: record.auth_kind,
        has_passphrase: record.has_passphrase,
        public_key_openssh: record.public_key_openssh,
        arch: record.arch,
        libc: record.libc,
        os_pretty_name: record.os_pretty_name,
        keepalive_backend: record.keepalive_backend,
        connection_state: get_connection_state(&record.id),
        instance_count: 0,
        created_at: record.created_at,
        updated_at: record.updated_at,
    };

    Ok(VpsRootDemoteResult {
        node,
        target_username,
        auth_mode,
        selinux_relabeled,
        root_session_wiped: true,
    })
}

fn build_provision_script(
    quoted_user: &str,
    provision_auth_snippet: &str,
) -> String {
    format!(
        r#"
set -e
PATH="/usr/sbin:/sbin:$PATH"
export PATH
TARGET_USER={quoted_user}

if id -u "$TARGET_USER" >/dev/null 2>&1; then
    echo "TARGET_USER_EXISTS" >&2
    exit 15
fi

if command -v useradd >/dev/null 2>&1; then
    LOGIN_SHELL=/bin/sh
    if [ -x /bin/bash ]; then LOGIN_SHELL=/bin/bash; fi
    useradd -m -s "$LOGIN_SHELL" "$TARGET_USER"
elif command -v adduser >/dev/null 2>&1; then
    adduser -D -s /bin/sh "$TARGET_USER"
else
    echo "NO_USERADD_TOOL" >&2
    exit 12
fi

USER_UID=$(id -u "$TARGET_USER")
USER_GIDS=$(id -G "$TARGET_USER")
USER_GROUPS=$(id -Gn "$TARGET_USER")
HAS_SUDO_PRIVS=0
if command -v sudo >/dev/null 2>&1; then
    # Running `sudo -l -U <user>` as root exits 0 even when the target user is
    # NOT allowed to run sudo (stdout prints "is not allowed to run sudo").
    # Inspect stdout under the C locale for actual granted command rules instead.
    SUDO_LIST=$(LC_ALL=C LANG=C LANGUAGE=C sudo -n -l -U "$TARGET_USER" 2>/dev/null || true)
    if printf '%s\n' "$SUDO_LIST" | grep -Fq "may run the following commands"; then
        HAS_SUDO_PRIVS=1
    fi
fi
if [ "$USER_UID" = 0 ] ||
   printf '%s\n' "$USER_GIDS" | grep -Eq '(^| )0( |$)' ||
   printf '%s\n' "$USER_GROUPS" | grep -Eq '(^| )(root|sudo|wheel|admin|docker|lxd|incus-admin)( |$)' ||
   [ "$HAS_SUDO_PRIVS" = 1 ]; then
    if command -v userdel >/dev/null 2>&1; then
        userdel -r "$TARGET_USER" 2>/dev/null || userdel "$TARGET_USER" 2>/dev/null || true
    elif command -v deluser >/dev/null 2>&1; then
        deluser --remove-home "$TARGET_USER" 2>/dev/null || deluser "$TARGET_USER" 2>/dev/null || true
    fi
    echo "TARGET_USER_PRIVILEGED" >&2
    exit 16
fi
{provision_auth_snippet}
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provision_script_checks_sudo_output_instead_of_exit_code() {
        let script = build_provision_script("'mc-user'", "echo OK");
        assert!(script.contains(
            "LC_ALL=C LANG=C LANGUAGE=C sudo -n -l -U \"$TARGET_USER\""
        ));
        assert!(script.contains("may run the following commands"));
        assert!(
            !script.contains("sudo -n -l -U \"$TARGET_USER\" >/dev/null 2>&1")
        );
        assert!(script.contains("userdel -r \"$TARGET_USER\""));
    }

    #[test]
    fn preflight_marks_unverified_when_sshd_t_fails_and_merges_multiline_rules()
    {
        let unverified = parse_root_demote_preflight(
            "vps.example.com".into(),
            22,
            "axolotl-manage".into(),
            "USER_EXISTS=0\nSELINUX=0\nSSHD_T_OK=0\n",
        );
        assert!(!unverified.sshd_config_verified);
        assert_eq!(unverified.password_auth_enabled, None);

        let verified = parse_root_demote_preflight(
            "vps.example.com".into(),
            22,
            "axolotl-manage".into(),
            "USER_EXISTS=1\nSELINUX=1\nSSHD_T_OK=1\nSSHD_PASSWORDAUTHENTICATION=no\nSSHD_ALLOWUSERS=root alice\nSSHD_ALLOWUSERS=bob\nSSHD_ALLOWGROUPS=wheel\nSSHD_ALLOWGROUPS=ops\n",
        );
        assert!(verified.sshd_config_verified);
        assert_eq!(verified.password_auth_enabled, Some(false));
        assert!(verified.user_already_exists);
        assert!(verified.selinux_enforcing);
        assert_eq!(
            verified.allow_users_line.as_deref(),
            Some("root alice\nbob")
        );
        assert_eq!(verified.allow_groups_line.as_deref(), Some("wheel\nops"));
    }
}
