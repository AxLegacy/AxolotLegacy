// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! OS Keyring credential storage and ephemeral in-memory key drafts for VPS nodes.
//!
//! Security invariant:
//! - Private keys, passwords, and passphrases are NEVER written to JSON, SQLite,
//!   or temporary files.
//! - Long secrets (e.g. RSA-4096 PEM keys exceeding Windows Credential Manager's
//!   1280 UTF-16 code unit limit) are split into bounded chunks across OS keyring
//!   entries and reassembled into `Zeroizing<String>`.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::state::store::{Handle, secrets as os_secrets, vps as store};
use crate::{ErrorKind, Result};

/// Conservative chunk size in characters so every chunk fits well inside
/// Windows Credential Manager's 1280 UTF-16 code-unit limit (and Linux/macOS
/// 8192-byte limit).
const CHUNK_CHARS: usize = 900;
const MAX_CHUNKS: usize = 64;
const DRAFT_KEY_TTL: Duration = Duration::from_secs(30 * 60);

#[derive(Serialize, Deserialize)]
struct StoredVpsSecretPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    private_key_pem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    passphrase: Option<String>,
}

/// Decrypted VPS credential material held strictly in zeroizing memory.
pub(crate) struct VpsSecretMaterial {
    pub password: Option<Zeroizing<String>>,
    pub private_key_pem: Option<Zeroizing<String>>,
    pub passphrase: Option<Zeroizing<String>>,
}

struct DraftKeyEntry {
    private_key_pem: Zeroizing<String>,
    public_key_openssh: String,
    created_at: Instant,
}

static DRAFT_KEYS: LazyLock<DashMap<String, DraftKeyEntry>> =
    LazyLock::new(DashMap::new);

fn meta_key(cred_ref: &str) -> String {
    os_secrets::key(&["vps", cred_ref, "meta"])
}

fn chunk_key(cred_ref: &str, index: usize) -> String {
    let idx = index.to_string();
    os_secrets::key(&["vps", cred_ref, "chunk", &idx])
}

/// Stores a newly generated Ed25519 keypair in volatile process memory until
/// the user finishes creating the VPS node. Returns the opaque `draft_key_id`.
pub(crate) fn store_draft_keypair(
    private_key_pem: Zeroizing<String>,
    public_key_openssh: String,
) -> String {
    prune_expired_drafts();
    let draft_id = Uuid::new_v4().to_string();
    DRAFT_KEYS.insert(
        draft_id.clone(),
        DraftKeyEntry {
            private_key_pem,
            public_key_openssh,
            created_at: Instant::now(),
        },
    );
    draft_id
}

/// Reads a draft keypair without consuming it (so test-before-save can retry).
pub(crate) fn get_draft_keypair(
    draft_id: &str,
) -> Result<(Zeroizing<String>, String)> {
    prune_expired_drafts();
    let entry = DRAFT_KEYS.get(draft_id).ok_or_else(|| {
        ErrorKind::InputError(
            "Generated keypair draft expired or not found; please generate a new keypair"
                .to_string(),
        )
        .as_error()
    })?;
    Ok((
        Zeroizing::new((*entry.private_key_pem).clone()),
        entry.public_key_openssh.clone(),
    ))
}

/// Removes and zeroizes a draft keypair once persisted to OS Keyring.
pub(crate) fn remove_draft_keypair(draft_id: &str) {
    DRAFT_KEYS.remove(draft_id);
}

fn prune_expired_drafts() {
    let now = Instant::now();
    DRAFT_KEYS.retain(|_, entry| {
        now.duration_since(entry.created_at) < DRAFT_KEY_TTL
    });
}

/// Verifies the OS native keyring is writable and readable before performing
/// irreversible remote side effects such as root user demotion (#16).
pub(crate) fn verify_keyring_writable() -> Result<()> {
    let probe_key =
        os_secrets::key(&["vps", "__probe__", &Uuid::new_v4().to_string()]);
    os_secrets::write_entry(&probe_key, Some("ok")).map_err(|e| {
        ErrorKind::OtherError(format!(
            "System keyring is unavailable or cannot store credentials: {e}"
        ))
        .as_error()
    })?;
    let read_res = os_secrets::read_entry(&probe_key);
    let _ = os_secrets::write_entry(&probe_key, None);
    match read_res {
        Ok(Some(val)) if val == "ok" => Ok(()),
        Ok(_) => Err(ErrorKind::OtherError(
            "System keyring write verification failed (probe value did not round-trip)"
                .to_string(),
        )
        .as_error()),
        Err(e) => Err(ErrorKind::OtherError(format!(
            "System keyring read verification failed: {e}"
        ))
        .as_error()),
    }
}

/// Persists VPS credential material into the OS native keyring (chunked if needed).
/// Fails closed if the OS keyring is unavailable — NEVER falls back to SQLite/files.
pub(crate) fn write_vps_secret(
    cred_ref: &str,
    material: &VpsSecretMaterial,
) -> Result<()> {
    let payload = StoredVpsSecretPayload {
        password: material.password.as_ref().map(|s| (**s).clone()),
        private_key_pem: material
            .private_key_pem
            .as_ref()
            .map(|s| (**s).clone()),
        passphrase: material.passphrase.as_ref().map(|s| (**s).clone()),
    };
    let serialized = Zeroizing::new(serde_json::to_string(&payload)?);

    // Split by Unicode scalar values so UTF-16 code-unit counts stay under Windows limits.
    let chars: Vec<char> = serialized.chars().collect();
    let chunks: Vec<String> = if chars.is_empty() {
        vec![String::new()]
    } else {
        chars
            .chunks(CHUNK_CHARS)
            .map(|slice| slice.iter().collect())
            .collect()
    };

    if chunks.len() > MAX_CHUNKS {
        return Err(ErrorKind::InputError(
            "Credential material exceeds maximum supported size".to_string(),
        )
        .as_error());
    }

    // Clear any stale tail chunks if overwriting an existing credential_ref.
    let previous_count = read_chunk_count(cred_ref).ok().flatten().unwrap_or(0);

    // Record the chunk count first so a partially written entry remains cleanable.
    os_secrets::write_entry(
        &meta_key(cred_ref),
        Some(&chunks.len().to_string()),
    )?;
    for (idx, chunk) in chunks.iter().enumerate() {
        os_secrets::write_entry(&chunk_key(cred_ref, idx), Some(chunk))?;
    }

    for stale in chunks.len()..previous_count {
        let _ = os_secrets::write_entry(&chunk_key(cred_ref, stale), None);
    }

    Ok(())
}

/// Reads VPS credential material from the OS native keyring into zeroizing memory.
pub(crate) fn read_vps_secret(
    cred_ref: &str,
) -> Result<Option<VpsSecretMaterial>> {
    let Some(count) = read_chunk_count(cred_ref)? else {
        return Ok(None);
    };
    if count == 0 || count > MAX_CHUNKS {
        return Err(ErrorKind::OtherError(
            "Corrupted VPS credential metadata in system keyring".to_string(),
        )
        .as_error());
    }

    let mut combined = Zeroizing::new(String::new());
    for idx in 0..count {
        let Some(chunk) = os_secrets::read_entry(&chunk_key(cred_ref, idx))?
        else {
            return Err(ErrorKind::OtherError(
                "Incomplete VPS credential in system keyring".to_string(),
            )
            .as_error());
        };
        combined.push_str(&chunk);
    }

    let payload: StoredVpsSecretPayload = serde_json::from_str(&combined)?;
    Ok(Some(VpsSecretMaterial {
        password: payload.password.map(Zeroizing::new),
        private_key_pem: payload.private_key_pem.map(Zeroizing::new),
        passphrase: payload.passphrase.map(Zeroizing::new),
    }))
}

/// Deletes all OS keyring entries belonging to `cred_ref`.
fn delete_vps_secret(cred_ref: &str) -> Result<()> {
    let count = os_secrets::read_entry(&meta_key(cred_ref))?
        .and_then(|raw| raw.trim().parse::<usize>().ok())
        .filter(|count| (1..=MAX_CHUNKS).contains(count))
        .unwrap_or(MAX_CHUNKS);
    for idx in 0..count {
        os_secrets::write_entry(&chunk_key(cred_ref, idx), None)?;
    }
    os_secrets::write_entry(&meta_key(cred_ref), None)
}

pub(crate) async fn persist_new_credentials(
    data: &Handle,
    reference: &str,
    material: &VpsSecretMaterial,
) -> Result<()> {
    store::track_pending_credential(data, reference).await?;
    let result = write_vps_secret(reference, material);
    if result.is_err() {
        finish_credential_operation(data, reference).await;
    }
    result
}

pub(crate) async fn finish_credential_operation(
    data: &Handle,
    reference: &str,
) {
    let completed = async {
        if !store::credential_is_referenced(data, reference).await? {
            delete_vps_secret(reference)?;
        }
        store::forget_pending_credential(data, reference).await
    }
    .await;
    if completed.is_err() {
        tracing::warn!("VPS credential cleanup deferred to the next startup");
    }
}

pub(crate) async fn recover_pending_credentials(data: &Handle) -> Result<()> {
    for reference in store::pending_credentials(data).await? {
        finish_credential_operation(data, &reference).await;
    }
    Ok(())
}

fn read_chunk_count(cred_ref: &str) -> Result<Option<usize>> {
    let Some(raw) = os_secrets::read_entry(&meta_key(cred_ref))? else {
        return Ok(None);
    };
    let count = raw.trim().parse::<usize>().map_err(|_| {
        ErrorKind::OtherError(
            "Invalid VPS credential chunk count in system keyring".to_string(),
        )
        .as_error()
    })?;
    Ok(Some(count))
}
