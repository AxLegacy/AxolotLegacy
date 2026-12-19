// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! VPS remote server management API (Phase 1: Node management, SSH multiplexing,
//! OS Keyring credential storage, Host Key TOFU verification, Root auto-demotion,
//! and host hardware performance monitoring).

pub mod console;
pub mod content;
pub mod demote;
pub mod instances;
pub mod java;
pub mod metrics;
pub mod mods;
pub mod secrets;
pub mod shell;
pub mod ssh;
pub mod types;

use chrono::Utc;
use uuid::Uuid;

use crate::api::vps::metrics::{collect_node_metrics, probe_host_environment};
use crate::api::vps::secrets::{
    finish_credential_operation, persist_new_credentials, read_vps_secret,
    remove_draft_keypair,
};
use crate::api::vps::shell::{validate_host, validate_username};
use crate::api::vps::ssh::{
    connect_ephemeral, disconnect_node, get_connection_state,
    get_or_connect_session, materialize_auth_input,
};
use crate::state::store::{Handle, vps as store};
use crate::{ErrorKind, Result, State};

pub use types::*;

async fn record_to_dto(data: &Handle, record: VpsNodeRecord) -> VpsNode {
    let instance_count = store::count_instances_for_node(data, &record.id)
        .await
        .unwrap_or(0);
    let connection_state = get_connection_state(&record.id);
    VpsNode {
        id: record.id,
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
        connection_state,
        instance_count,
        created_at: record.created_at,
        updated_at: record.updated_at,
    }
}

pub async fn list_nodes() -> Result<Vec<VpsNode>> {
    let state = State::get().await?;
    let records = store::list_nodes(&state.data).await?;
    let mut nodes = Vec::with_capacity(records.len());
    for record in records {
        nodes.push(record_to_dto(&state.data, record).await);
    }
    Ok(nodes)
}

pub async fn get_node(node_id: &str) -> Result<VpsNode> {
    let state = State::get().await?;
    let record =
        store::get_node(&state.data, node_id)
            .await?
            .ok_or_else(|| {
                ErrorKind::InputError(format!("VPS node '{node_id}' not found"))
                    .as_error()
            })?;
    Ok(record_to_dto(&state.data, record).await)
}

pub async fn probe_host_key(
    host: &str,
    port: u16,
) -> Result<VpsHostKeyProbeResult> {
    let state = State::get().await?;
    ssh::probe_host_key(&state.data, host, port).await
}

pub async fn trust_host_key(
    host: &str,
    port: u16,
    key_algorithm: &str,
    fingerprint_sha256: &str,
    allow_replace_mismatch: bool,
) -> Result<()> {
    let host = validate_host(host)?;
    let algo = key_algorithm.trim();
    let fp = fingerprint_sha256.trim();
    if algo.is_empty() || !fp.starts_with("SHA256:") {
        return Err(ErrorKind::InputError(
            "Invalid host key algorithm or SHA256 fingerprint".to_string(),
        )
        .as_error());
    }

    let state = State::get().await?;
    if !store::upsert_trusted_host_key(
        &state.data,
        &host,
        port,
        algo,
        fp,
        allow_replace_mismatch,
    )
    .await?
    {
        return Err(ErrorKind::InputError(
            "Host key fingerprint mismatch detected; explicit user confirmation is required to replace a trusted key"
                .to_string(),
        )
        .as_error());
    }

    Ok(())
}

pub fn generate_keypair() -> Result<VpsKeypairDraft> {
    ssh::generate_ed25519_keypair()
}

pub fn discard_keypair_draft(draft_id: &str) {
    remove_draft_keypair(draft_id);
}

pub async fn inspect_private_key_file(path: &str) -> Result<VpsKeyInspection> {
    ssh::inspect_private_key_file(path).await
}

pub async fn test_and_save_node(req: VpsNodeCreateRequest) -> Result<VpsNode> {
    let host = validate_host(&req.host)?;
    let username = validate_username(&req.username)?;
    let name = req.name.trim();
    if name.is_empty() {
        return Err(ErrorKind::InputError(
            "Node name cannot be empty".to_string(),
        )
        .as_error());
    }

    let state = State::get().await?;
    let (auth_kind, secret, public_key_openssh, has_passphrase) =
        materialize_auth_input(&req.auth).await?;

    // Verify SSH authentication + strict TOFU before persisting anything.
    let session = connect_ephemeral(
        &state.data,
        &host,
        req.port,
        &username,
        auth_kind,
        secret.as_ref(),
    )
    .await?;
    let host_info_res = probe_host_environment(&session).await;
    session.disconnect().await;
    let host_info = host_info_res?;

    let credential_ref = if auth_kind == VpsAuthKind::SshAgent {
        None
    } else {
        let cred_id = Uuid::new_v4().to_string();
        if let Some(material) = secret.as_ref() {
            persist_new_credentials(&state.data, &cred_id, material).await?;
        }
        Some(cred_id)
    };

    let now = Utc::now().timestamp();
    let record = VpsNodeRecord {
        id: Uuid::new_v4().to_string(),
        name: name.to_string(),
        host,
        port: req.port,
        username,
        auth_kind,
        credential_ref,
        has_passphrase,
        public_key_openssh,
        arch: Some(host_info.arch),
        libc: Some(host_info.libc),
        os_pretty_name: Some(host_info.os_pretty_name),
        keepalive_backend: host_info.keepalive_backend,
        created_at: now,
        updated_at: now,
    };

    let saved = store::insert_node(&state.data, &record).await;
    if let Some(reference) = record.credential_ref.as_deref() {
        finish_credential_operation(&state.data, reference).await;
    }
    saved?;
    if let VpsAuthInput::GeneratedKey { draft_key_id } = &req.auth {
        remove_draft_keypair(draft_key_id);
    }
    Ok(record_to_dto(&state.data, record).await)
}

pub async fn update_node(req: VpsNodeUpdateRequest) -> Result<VpsNode> {
    let state = State::get().await?;
    let mut record = store::get_node(&state.data, &req.node_id)
        .await?
        .ok_or_else(|| {
            ErrorKind::InputError(format!(
                "VPS node '{}' not found",
                req.node_id
            ))
            .as_error()
        })?;

    let next_name = match req.name.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(ErrorKind::InputError(
                    "Node name cannot be empty".to_string(),
                )
                .as_error());
            }
            trimmed.to_string()
        }
        None => record.name.clone(),
    };

    let next_host = match req.host.as_deref() {
        Some(raw) => validate_host(raw)?,
        None => record.host.clone(),
    };

    let next_port = match req.port {
        Some(0) => {
            return Err(ErrorKind::InputError(
                "SSH port must be between 1 and 65535".to_string(),
            )
            .as_error());
        }
        Some(port) => port,
        None => record.port,
    };

    let next_username = match req.username.as_deref() {
        Some(raw) => validate_username(raw)?,
        None => record.username.clone(),
    };

    let connection_changed = next_host != record.host
        || next_port != record.port
        || next_username != record.username
        || req.auth.is_some();

    let mut new_cred_ref: Option<String> = None;
    let mut replaced_cred_ref: Option<String> = None;

    if connection_changed {
        let (auth_kind, secret, public_key_openssh, has_passphrase) =
            if let Some(auth) = &req.auth {
                materialize_auth_input(auth).await?
            } else {
                let existing_secret = if record.auth_kind
                    == VpsAuthKind::SshAgent
                {
                    None
                } else {
                    let cred_ref =
                        record.credential_ref.as_deref().ok_or_else(|| {
                            ErrorKind::OtherError(
                                "Stored SSH credential reference is missing; please re-enter credentials"
                                    .to_string(),
                            )
                            .as_error()
                        })?;
                    let material =
                        read_vps_secret(cred_ref)?.ok_or_else(|| {
                            ErrorKind::OtherError(
                                "Stored SSH credentials were not found in system keyring; please re-enter credentials"
                                    .to_string(),
                            )
                            .as_error()
                        })?;
                    Some(material)
                };
                (
                    record.auth_kind,
                    existing_secret,
                    record.public_key_openssh.clone(),
                    record.has_passphrase,
                )
            };

        // Verify SSH authentication + strict TOFU before persisting changes.
        let session = connect_ephemeral(
            &state.data,
            &next_host,
            next_port,
            &next_username,
            auth_kind,
            secret.as_ref(),
        )
        .await?;
        let host_info_res = probe_host_environment(&session).await;
        session.disconnect().await;
        let host_info = host_info_res?;

        if req.auth.is_some() {
            replaced_cred_ref = record.credential_ref.clone();
            if auth_kind == VpsAuthKind::SshAgent {
                record.credential_ref = None;
            } else {
                let cred_id = Uuid::new_v4().to_string();
                if let Some(material) = secret.as_ref() {
                    persist_new_credentials(&state.data, &cred_id, material)
                        .await?;
                }
                new_cred_ref = Some(cred_id.clone());
                record.credential_ref = Some(cred_id);
            }
            record.auth_kind = auth_kind;
            record.has_passphrase = has_passphrase;
            record.public_key_openssh = public_key_openssh;
        }

        record.host = next_host;
        record.port = next_port;
        record.username = next_username;
        record.arch = Some(host_info.arch);
        record.libc = Some(host_info.libc);
        record.os_pretty_name = Some(host_info.os_pretty_name);
        record.keepalive_backend = host_info.keepalive_backend;
    }

    record.name = next_name;
    record.updated_at = Utc::now().timestamp();

    if let Some(old_ref) = replaced_cred_ref.as_deref() {
        let _ = store::track_pending_credential(&state.data, old_ref).await;
    }

    let updated_res = store::update_node_existing(&state.data, &record).await;
    if let Some(reference) = new_cred_ref.as_deref() {
        finish_credential_operation(&state.data, reference).await;
    }
    if let Some(old_ref) = replaced_cred_ref.as_deref() {
        finish_credential_operation(&state.data, old_ref).await;
    }
    let updated = updated_res?;
    if !updated {
        return Err(ErrorKind::InputError(format!(
            "VPS node '{}' no longer exists",
            record.id
        ))
        .as_error());
    }

    if let Some(VpsAuthInput::GeneratedKey { draft_key_id }) = &req.auth {
        remove_draft_keypair(draft_key_id);
    }

    if connection_changed {
        let instances = store::list_instances_for_node(&state.data, &record.id)
            .await
            .unwrap_or_default();
        for inst in &instances {
            console::force_stop_console_stream(&inst.id);
        }
        ssh::purge_node_session(&record.id).await;
    }

    Ok(record_to_dto(&state.data, record).await)
}

pub async fn delete_node(node_id: &str) -> Result<()> {
    let state = State::get().await?;
    let existing = store::get_node(&state.data, node_id).await?;
    let instances = store::list_instances_for_node(&state.data, node_id)
        .await
        .unwrap_or_default();
    if let Some(record) = existing {
        store::delete_node(&state.data, node_id).await?;
        for inst in &instances {
            console::force_stop_console_stream(&inst.id);
        }
        ssh::purge_node_session(node_id).await;
        if let Some(cred_ref) = record.credential_ref.as_deref() {
            finish_credential_operation(&state.data, cred_ref).await;
        }
    } else {
        ssh::purge_node_session(node_id).await;
    }
    Ok(())
}

pub async fn connect_node(node_id: &str) -> Result<VpsNode> {
    let state = State::get().await?;
    let mut record =
        store::get_node(&state.data, node_id)
            .await?
            .ok_or_else(|| {
                ErrorKind::InputError(format!("VPS node '{node_id}' not found"))
                    .as_error()
            })?;
    let session = get_or_connect_session(&state.data, &record).await?;
    if let Ok(info) = probe_host_environment(&session).await {
        let now = Utc::now().timestamp();
        let updated = store::update_node_probe_info(
            &state.data,
            &record.id,
            Some(&info.arch),
            Some(&info.libc),
            Some(&info.os_pretty_name),
            info.keepalive_backend,
            now,
        )
        .await
        .unwrap_or(false);
        if updated {
            record.arch = Some(info.arch);
            record.libc = Some(info.libc);
            record.os_pretty_name = Some(info.os_pretty_name);
            record.keepalive_backend = info.keepalive_backend;
            record.updated_at = now;
        }
    }
    Ok(record_to_dto(&state.data, record).await)
}

pub async fn disconnect_node_session(node_id: &str) -> Result<()> {
    disconnect_node(node_id).await;
    Ok(())
}

pub async fn get_node_metrics(node_id: &str) -> Result<VpsNodeMetrics> {
    let state = State::get().await?;
    let record =
        store::get_node(&state.data, node_id)
            .await?
            .ok_or_else(|| {
                ErrorKind::InputError(format!("VPS node '{node_id}' not found"))
                    .as_error()
            })?;
    let session = get_or_connect_session(&state.data, &record).await?;
    collect_node_metrics(node_id, &session).await
}

pub async fn root_demote_preflight(
    host: &str,
    port: u16,
    root_auth: VpsAuthInput,
    target_username: &str,
) -> Result<VpsRootDemotePreflight> {
    let state = State::get().await?;
    demote::preflight_root_demotion(
        &state.data,
        host,
        port,
        &root_auth,
        target_username,
    )
    .await
}

pub async fn root_demote_execute(
    node_name: &str,
    host: &str,
    port: u16,
    root_auth: VpsAuthInput,
    target_username: &str,
    auth_mode: VpsRootDemoteAuthMode,
) -> Result<VpsRootDemoteResult> {
    let state = State::get().await?;
    demote::execute_root_demotion(
        &state.data,
        node_name,
        host,
        port,
        &root_auth,
        target_username,
        auth_mode,
    )
    .await
}

// --- Phase 2: Java Runtimes ---

pub async fn list_java_runtimes(node_id: &str) -> Result<Vec<VpsJavaRuntime>> {
    let state = State::get().await?;
    store::list_node_runtimes(&state.data, node_id).await
}

pub async fn detect_java_runtimes(
    node_id: &str,
) -> Result<Vec<VpsJavaRuntime>> {
    let state = State::get().await?;
    let node =
        store::get_node(&state.data, node_id)
            .await?
            .ok_or_else(|| {
                ErrorKind::InputError(format!("VPS node '{node_id}' not found"))
                    .as_error()
            })?;
    java::detect_java_runtimes(&state.data, &node).await
}

pub async fn install_java_runtime(
    req: VpsJavaInstallRequest,
) -> Result<VpsJavaRuntime> {
    let state = State::get().await?;
    let node = store::get_node(&state.data, &req.node_id)
        .await?
        .ok_or_else(|| {
            ErrorKind::InputError(format!(
                "VPS node '{}' not found",
                req.node_id
            ))
            .as_error()
        })?;
    java::install_isolated_java(&state.data, &node, &req).await
}

// --- Phase 2: Remote Server Instances ---

async fn load_instance_and_node(
    data: &Handle,
    instance_id: &str,
) -> Result<(VpsInstance, VpsNodeRecord)> {
    let instance =
        store::get_instance(data, instance_id)
            .await?
            .ok_or_else(|| {
                ErrorKind::InputError(format!(
                    "VPS instance '{instance_id}' not found"
                ))
                .as_error()
            })?;
    let node =
        store::get_node(data, &instance.node_id)
            .await?
            .ok_or_else(|| {
                ErrorKind::InputError(format!(
                    "VPS node '{}' not found",
                    instance.node_id
                ))
                .as_error()
            })?;
    Ok((instance, node))
}

pub async fn list_instances(node_id: &str) -> Result<Vec<VpsInstance>> {
    let state = State::get().await?;
    store::list_instances_for_node(&state.data, node_id).await
}

pub async fn get_instance(instance_id: &str) -> Result<VpsInstance> {
    let state = State::get().await?;
    store::get_instance(&state.data, instance_id)
        .await?
        .ok_or_else(|| {
            ErrorKind::InputError(format!(
                "VPS instance '{instance_id}' not found"
            ))
            .as_error()
        })
}

pub async fn create_instance<F: Future<Output = bool> + Send>(
    req: VpsInstanceCreateRequest,
    confirm_repair: impl FnOnce(usize, usize, String) -> F + Send,
    on_progress: impl Fn(String) + Send + Sync,
) -> Result<VpsInstance> {
    let state = State::get().await?;
    let node = store::get_node(&state.data, &req.node_id)
        .await?
        .ok_or_else(|| {
            ErrorKind::InputError(format!(
                "VPS node '{}' not found",
                req.node_id
            ))
            .as_error()
        })?;
    instances::create_instance(
        &state.data,
        &node,
        req,
        confirm_repair,
        &on_progress,
    )
    .await
}

pub async fn scan_instances(
    node_id: &str,
    custom_paths: Vec<String>,
) -> Result<Vec<VpsDiscoveredInstance>> {
    let state = State::get().await?;
    let node =
        store::get_node(&state.data, node_id)
            .await?
            .ok_or_else(|| {
                ErrorKind::InputError(format!("VPS node '{node_id}' not found"))
                    .as_error()
            })?;
    instances::scan_remote_instances(&state.data, &node, custom_paths).await
}

pub async fn import_instance(
    req: VpsInstanceImportRequest,
) -> Result<VpsInstance> {
    let state = State::get().await?;
    let node = store::get_node(&state.data, &req.node_id)
        .await?
        .ok_or_else(|| {
            ErrorKind::InputError(format!(
                "VPS node '{}' not found",
                req.node_id
            ))
            .as_error()
        })?;
    instances::import_existing_instance(&state.data, &node, req).await
}

pub async fn update_instance(
    req: VpsInstanceUpdateRequest,
) -> Result<VpsInstance> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, &req.instance_id).await?;
    instances::update_instance(&state.data, &node, instance, req).await
}

pub async fn delete_instance(
    instance_id: &str,
    delete_remote_files: bool,
) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    console::force_stop_console_stream(&instance.id);
    instances::delete_instance(
        &state.data,
        &node,
        &instance,
        delete_remote_files,
    )
    .await
}

pub async fn start_instance(instance_id: &str) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    instances::start_instance(&state.data, &node, &instance).await
}

pub async fn stop_instance(instance_id: &str) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    instances::stop_instance(&state.data, &node, &instance).await
}

pub async fn kill_instance(instance_id: &str) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    instances::kill_instance(&state.data, &node, &instance).await
}

pub async fn restart_instance(instance_id: &str) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    instances::restart_instance(&state.data, &node, &instance).await
}

pub async fn read_instance_properties(
    instance_id: &str,
) -> Result<VpsPropertiesDocument> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    instances::read_instance_properties(&state.data, &node, &instance).await
}

pub async fn write_instance_properties(
    instance_id: &str,
    content: &str,
) -> Result<VpsInstance> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    instances::write_instance_properties(&state.data, &node, &instance, content)
        .await
}

pub async fn get_instance_metrics(
    instance_id: &str,
) -> Result<VpsInstanceMetrics> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    instances::get_instance_metrics(&state.data, &node, &instance).await
}

pub async fn check_instance_port(
    instance_id: &str,
) -> Result<VpsPortCheckResult> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    instances::check_instance_port(&node, &instance).await
}

// --- Phase 2: Remote Console & Logs ---

pub async fn console_read_tail(
    instance_id: &str,
    tail_lines: usize,
) -> Result<VpsConsoleChunk> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    console::read_console_tail(&state.data, &node, &instance, tail_lines).await
}

pub async fn console_poll_delta(
    instance_id: &str,
    from_offset: u64,
) -> Result<VpsConsoleChunk> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    console::poll_console_delta(&state.data, &node, &instance, from_offset)
        .await
}

pub async fn console_load_older(
    instance_id: &str,
    before_offset: u64,
) -> Result<VpsConsoleChunk> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    console::read_console_older(&state.data, &node, &instance, before_offset)
        .await
}

pub async fn console_send_command(
    instance_id: &str,
    command: &str,
) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    console::send_console_command(&state.data, &node, &instance, command).await
}

pub async fn console_stream_start(
    instance_id: &str,
    lease: &str,
) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    console::start_console_stream(
        &state.data,
        &node,
        &instance,
        parse_console_lease(lease)?,
        state.directories.launcher_logs_dir(),
    )
}

pub async fn console_stream_stop(instance_id: &str, lease: &str) -> Result<()> {
    console::stop_console_stream(instance_id, parse_console_lease(lease)?);
    Ok(())
}

fn parse_console_lease(lease: &str) -> Result<Uuid> {
    Uuid::parse_str(lease).map_err(|_| {
        ErrorKind::InputError("Invalid VPS console subscription".into())
            .as_error()
    })
}

pub async fn console_export_sanitized(instance_id: &str) -> Result<String> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    console::export_sanitized_console_log(&state.data, &node, &instance).await
}

// --- Phase 3: SFTP Mod Management ---

pub async fn list_mods(instance_id: &str) -> Result<Vec<VpsModEntry>> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    mods::list_mods(&state.data, &node, &instance).await
}

pub async fn toggle_mod(
    instance_id: &str,
    filename: &str,
    enable: bool,
) -> Result<VpsModEntry> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    mods::toggle_mod(&state.data, &node, &instance, filename, enable).await
}

pub async fn upload_mods(
    instance_id: &str,
    local_paths: Vec<String>,
) -> Result<Vec<VpsModEntry>> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    mods::upload_mods(&state.data, &node, &instance, &local_paths).await
}

pub async fn delete_mod(instance_id: &str, filename: &str) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    mods::delete_mod(&state.data, &node, &instance, filename).await
}

pub async fn install_community_content(
    request: VpsContentInstallRequest,
) -> Result<VpsContentInstallResult> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, &request.instance_id).await?;
    content::install_community_content(&state.data, &node, &instance, &request)
        .await
}

pub async fn list_datapacks(instance_id: &str) -> Result<Vec<VpsModEntry>> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::list_datapacks(&state.data, &node, &instance).await
}

pub async fn toggle_datapack(
    instance_id: &str,
    filename: &str,
    enable: bool,
) -> Result<VpsModEntry> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::toggle_datapack(&state.data, &node, &instance, filename, enable)
        .await
}

pub async fn upload_datapacks(
    instance_id: &str,
    local_paths: Vec<String>,
) -> Result<Vec<VpsModEntry>> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::upload_datapacks(&state.data, &node, &instance, &local_paths).await
}

pub async fn delete_datapack(instance_id: &str, filename: &str) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::delete_datapack(&state.data, &node, &instance, filename).await
}

pub async fn list_worlds(instance_id: &str) -> Result<Vec<VpsWorldEntry>> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::list_worlds(&state.data, &node, &instance).await
}

pub async fn activate_world(
    instance_id: &str,
    world_name: &str,
) -> Result<VpsInstance> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::activate_world(&state.data, &node, &instance, world_name).await
}

pub async fn delete_world(instance_id: &str, world_name: &str) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::delete_world(&state.data, &node, &instance, world_name).await
}

pub async fn list_instance_files(
    instance_id: &str,
    relative_path: &str,
) -> Result<Vec<VpsFileEntry>> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::list_instance_files(&state.data, &node, &instance, relative_path)
        .await
}

pub async fn read_instance_text_file(
    instance_id: &str,
    relative_path: &str,
) -> Result<String> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::read_instance_text_file(
        &state.data,
        &node,
        &instance,
        relative_path,
    )
    .await
}

pub async fn write_instance_text_file(
    instance_id: &str,
    relative_path: &str,
    content_text: &str,
) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::write_instance_text_file(
        &state.data,
        &node,
        &instance,
        relative_path,
        content_text,
    )
    .await
}

pub async fn create_instance_file(
    instance_id: &str,
    relative_path: &str,
    is_directory: bool,
) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::create_instance_file(
        &state.data,
        &node,
        &instance,
        relative_path,
        is_directory,
    )
    .await
}

pub async fn rename_instance_file(
    instance_id: &str,
    old_relative_path: &str,
    new_relative_path: &str,
) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::rename_instance_file(
        &state.data,
        &node,
        &instance,
        old_relative_path,
        new_relative_path,
    )
    .await
}

pub async fn delete_instance_file(
    instance_id: &str,
    relative_path: &str,
    recursive: bool,
) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::delete_instance_file(
        &state.data,
        &node,
        &instance,
        relative_path,
        recursive,
    )
    .await
}

pub async fn download_instance_file(
    instance_id: &str,
    relative_path: &str,
    local_destination: &str,
) -> Result<()> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::download_instance_file(
        &state.data,
        &node,
        &instance,
        relative_path,
        local_destination,
    )
    .await
}

pub async fn upload_instance_files(
    instance_id: &str,
    relative_dir: &str,
    local_paths: Vec<String>,
) -> Result<Vec<VpsFileEntry>> {
    let state = State::get().await?;
    let (instance, node) =
        load_instance_and_node(&state.data, instance_id).await?;
    content::upload_instance_files(
        &state.data,
        &node,
        &instance,
        relative_dir,
        &local_paths,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::metrics::parse_node_metrics_output;
    use super::shell::{
        build_deploy_pubkey_command, redact_sensitive_text, shell_quote,
        validate_host, validate_mod_filename, validate_username,
    };
    use super::types::{
        VpsAuthKind, VpsConnectionState, VpsKeepaliveBackend, VpsNode,
    };

    #[test]
    fn shell_quote_escapes_single_quotes_and_rejects_nul() {
        assert_eq!(shell_quote("axl-mc").unwrap(), "'axl-mc'");
        assert_eq!(shell_quote("a'b;rm -rf /").unwrap(), "'a'\\''b;rm -rf /'");
        assert!(shell_quote("bad\0arg").is_err());
    }

    #[test]
    fn validators_block_injection_and_path_traversal() {
        assert!(validate_host("example.com").is_ok());
        assert!(validate_host("1.2.3.4").is_ok());
        assert!(validate_host("host;whoami").is_err());
        assert!(validate_username("axl-mc").is_ok());
        assert!(validate_username("root;id").is_err());
        assert!(validate_mod_filename("sodium-0.6.jar").is_ok());
        assert!(validate_mod_filename("sodium-0.6.jar.disabled").is_ok());
        assert!(validate_mod_filename("../evil.jar").is_err());
        assert!(validate_mod_filename("sub/mod.jar").is_err());
        assert!(validate_mod_filename("script.sh").is_err());
    }

    #[test]
    fn deploy_command_includes_permission_hardening() {
        let cmd =
            build_deploy_pubkey_command("ssh-ed25519 AAAAC3Nza test").unwrap();
        assert!(cmd.contains("mkdir -p"));
        assert!(cmd.contains("chmod 700"));
        assert!(cmd.contains("chmod 600"));
        assert!(cmd.contains("chown -R"));
    }

    #[test]
    fn redaction_strips_public_ips_and_private_keys() {
        let sample = "Connected to 203.0.113.42 (local 192.168.1.5) /home/axl-mc/app\n-----BEGIN OPENSSH PRIVATE KEY-----\nsecret\n-----END OPENSSH PRIVATE KEY-----";
        let redacted =
            redact_sensitive_text(sample, &["vps.example.com"], &["axl-mc"]);
        assert!(!redacted.contains("203.0.113.42"));
        assert!(redacted.contains("192.168.1.5"));
        assert!(!redacted.contains("secret"));
        assert!(!redacted.contains("/home/axl-mc"));
    }

    #[test]
    fn node_dto_never_serializes_credentials() {
        let node = VpsNode {
            id: "node-1".to_string(),
            name: "Prod".to_string(),
            host: "203.0.113.10".to_string(),
            port: 22,
            username: "axl-mc".to_string(),
            auth_kind: VpsAuthKind::GeneratedKey,
            has_passphrase: false,
            public_key_openssh: Some("ssh-ed25519 AAAA".to_string()),
            arch: Some("x86_64".to_string()),
            libc: Some("glibc".to_string()),
            os_pretty_name: Some("Ubuntu 24.04".to_string()),
            keepalive_backend: VpsKeepaliveBackend::Tmux,
            connection_state: VpsConnectionState::Connected,
            instance_count: 1,
            created_at: 1,
            updated_at: 2,
        };
        let json = serde_json::to_string(&node).unwrap();
        assert!(!json.contains("credentialRef"));
        assert!(!json.contains("password"));
        assert!(!json.contains("privateKey"));
    }

    #[test]
    fn parses_linux_proc_metrics_with_peak_single_core_and_disk_warning() {
        let raw = r#"
===STAT1===
cpu  100 0 50 850 0 0 0 0 0 0
cpu0 50 0 25 425 0 0 0 0 0 0
cpu1 50 0 25 425 0 0 0 0 0 0
===NET1===
  eth0: 1000 10 0 0 0 0 0 0 2000 10 0 0 0 0 0 0
===STAT2===
cpu  150 0 75 975 0 0 0 0 0 0
cpu0 100 0 50 450 0 0 0 0 0 0
cpu1 50 0 25 525 0 0 0 0 0 0
===NET2===
  eth0: 3000 20 0 0 0 0 0 0 5000 20 0 0 0 0 0 0
===MEM===
MemTotal:       16000000 kB
MemAvailable:    8000000 kB
SwapTotal:       2000000 kB
SwapFree:        1500000 kB
===DISK===
/dev/vda1 40000000 39000000 1000000 98% /
"#;
        let metrics = parse_node_metrics_output("node-1", raw).unwrap();
        assert_eq!(metrics.cpu_core_count, 2);
        assert!(metrics.cpu_max_core_percent > metrics.cpu_total_percent);
        assert!(metrics.disk_low_warning);
        assert_eq!(metrics.net_rx_bytes_per_sec, 8000);
        assert_eq!(metrics.net_tx_bytes_per_sec, 12000);
    }
}
