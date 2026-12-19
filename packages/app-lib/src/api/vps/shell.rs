// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! Shell escaping, strict identifier validation, deploy command generation,
//! and sensitive output redaction for VPS operations.

use std::sync::LazyLock;

use regex::Regex;

use crate::{ErrorKind, Result};

static RE_USERNAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z_][a-z0-9_-]{0,31}$").expect("valid username regex")
});

static RE_INSTANCE_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z0-9][a-z0-9_-]{0,63}$").expect("valid instance id regex")
});

static RE_IPV4: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<pre>^|[^0-9A-Za-z_.]|\x1b\[[0-9;]*m)(?P<ip>(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d))\b",
    )
    .expect("valid ipv4 regex")
});

static RE_PRIVATE_KEY_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----")
        .expect("valid private key regex")
});

/// Strictly escapes a string as a single POSIX shell argument using single quotes.
/// Rejects NUL bytes which cannot exist in POSIX arguments.
pub fn shell_quote(value: &str) -> Result<String> {
    if value.contains('\0') {
        return Err(ErrorKind::InputError(
            "Shell argument must not contain NUL bytes".to_string(),
        )
        .as_error());
    }
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    Ok(out)
}

/// Validates an SSH hostname or IP address (no whitespace, control chars, or shell metacharacters).
pub fn validate_host(host: &str) -> Result<String> {
    let trimmed = host.trim();
    if trimmed.is_empty() || trimmed.len() > 255 {
        return Err(ErrorKind::InputError(
            "Host must be between 1 and 255 characters".to_string(),
        )
        .as_error());
    }
    if trimmed.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(
                c,
                ';' | '&'
                    | '|'
                    | '$'
                    | '`'
                    | '\''
                    | '"'
                    | '\\'
                    | '<'
                    | '>'
                    | '/'
            )
    }) {
        return Err(ErrorKind::InputError(
            "Host contains invalid characters".to_string(),
        )
        .as_error());
    }
    Ok(trimmed.to_string())
}

/// Validates a Linux POSIX username (lowercase letters, digits, `_`, `-`).
pub fn validate_username(username: &str) -> Result<String> {
    let trimmed = username.trim();
    if !RE_USERNAME.is_match(trimmed) {
        return Err(ErrorKind::InputError(
            "Username must match POSIX format: lowercase letters, digits, '_' or '-', starting with a letter or '_' (max 32 chars)"
                .to_string(),
        )
        .as_error());
    }
    Ok(trimmed.to_string())
}

/// Validates a remote server instance identifier.
pub fn validate_instance_id(id: &str) -> Result<String> {
    let trimmed = id.trim();
    if !RE_INSTANCE_ID.is_match(trimmed) {
        return Err(ErrorKind::InputError(
            "Instance ID must contain only lowercase letters, digits, '-' or '_'"
                .to_string(),
        )
        .as_error());
    }
    Ok(trimmed.to_string())
}

/// Validates a mod filename for SFTP operations (prevents path traversal).
pub fn validate_mod_filename(name: &str) -> Result<String> {
    if name.is_empty()
        || name.len() > 255
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.chars().any(|c| c.is_control())
    {
        return Err(ErrorKind::InputError("Invalid mod filename".to_string())
            .as_error());
    }
    let lower = name.to_ascii_lowercase();
    if !lower.ends_with(".jar") && !lower.ends_with(".jar.disabled") {
        return Err(ErrorKind::InputError(
            "Only .jar and .jar.disabled mod files are permitted".to_string(),
        )
        .as_error());
    }
    Ok(name.to_string())
}

/// Builds the one-line manual deployment command for an OpenSSH public key.
/// Includes `mkdir -p ~/.ssh`, authorized_keys append, `chmod 700`/`chmod 600`,
/// and `chown` ownership fix.
pub fn build_deploy_pubkey_command(public_key_openssh: &str) -> Result<String> {
    let trimmed = public_key_openssh.trim();
    if trimmed.contains(['\r', '\n', '\0']) || trimmed.is_empty() {
        return Err(ErrorKind::InputError(
            "Public key must be a single non-empty line".to_string(),
        )
        .as_error());
    }
    let quoted_key = shell_quote(trimmed)?;
    Ok(format!(
        "mkdir -p \"$HOME/.ssh\" && chmod 700 \"$HOME/.ssh\" && printf '%s\\n' {quoted_key} >> \"$HOME/.ssh/authorized_keys\" && chmod 600 \"$HOME/.ssh/authorized_keys\" && chown -R \"$(id -un):$(id -gn)\" \"$HOME/.ssh\""
    ))
}

/// Redacts public IPv4 addresses, PEM/OpenSSH private key blocks, and known
/// host/username tokens from logs or exported text.
pub fn redact_sensitive_text(
    input: &str,
    known_hosts: &[&str],
    known_usernames: &[&str],
) -> String {
    let mut output = RE_PRIVATE_KEY_BLOCK
        .replace_all(input, "[REDACTED_PRIVATE_KEY]")
        .into_owned();

    for host in known_hosts {
        if !host.is_empty() && *host != "127.0.0.1" && *host != "localhost" {
            output = output.replace(host, "[REDACTED_HOST]");
            let lower = host.to_ascii_lowercase();
            if lower != *host {
                output = output.replace(&lower, "[REDACTED_HOST]");
            }
        }
    }

    output = RE_IPV4
        .replace_all(&output, |caps: &regex::Captures<'_>| {
            let pre = &caps["pre"];
            let ip = &caps["ip"];
            if is_private_or_loopback_ipv4(ip) {
                format!("{pre}{ip}")
            } else {
                format!("{pre}[REDACTED_IP]")
            }
        })
        .into_owned();

    for user in known_usernames {
        if !user.is_empty() && *user != "root" {
            let home = format!("/home/{user}");
            output = output.replace(&home, "/home/[REDACTED_USER]");
        }
    }

    output
}

fn is_private_or_loopback_ipv4(ip: &str) -> bool {
    let parts: Vec<u8> = ip.split('.').filter_map(|p| p.parse().ok()).collect();
    if parts.len() != 4 {
        return false;
    }
    matches!(
        (parts[0], parts[1]),
        (127, _) | (10, _) | (192, 168) | (172, 16..=31) | (0, 0)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_ansi_colored_public_ipv4_and_preserves_private_ips() {
        let line = "\x1b[36m203.0.113.42\x1b[0m joined from 198.51.100.7, local 192.168.1.5";
        let redacted = redact_sensitive_text(line, &[], &[]);
        assert_eq!(
            redacted,
            "\x1b[36m[REDACTED_IP]\x1b[0m joined from [REDACTED_IP], local 192.168.1.5"
        );
    }
}
