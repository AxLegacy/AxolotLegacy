// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! Whitelist semantic Tauri IPC plugin for VPS remote server management.
//!
//! Security invariants:
//! - NEVER exposes an arbitrary remote shell execution command.
//! - NEVER returns plaintext passwords, private keys, or passphrases to WebView.

use crate::api::Result;
use theseus::vps::{
    self, VpsAuthInput, VpsConsoleChunk, VpsContentInstallRequest,
    VpsContentInstallResult, VpsDiscoveredInstance, VpsFileEntry,
    VpsHostKeyProbeResult, VpsInstance, VpsInstanceCreateRequest,
    VpsInstanceImportRequest, VpsInstanceMetrics, VpsInstanceUpdateRequest,
    VpsJavaInstallRequest, VpsJavaRuntime, VpsKeyInspection, VpsKeypairDraft,
    VpsModEntry, VpsNode, VpsNodeCreateRequest, VpsNodeMetrics,
    VpsNodeUpdateRequest, VpsPortCheckResult, VpsPropertiesDocument,
    VpsRootDemoteAuthMode, VpsRootDemotePreflight, VpsRootDemoteResult,
    VpsWorldEntry,
};

pub fn init<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("vps")
        .invoke_handler(tauri::generate_handler![
            vps_node_list,
            vps_node_get,
            vps_probe_host_key,
            vps_trust_host_key,
            vps_generate_keypair,
            vps_discard_keypair_draft,
            vps_inspect_private_key_file,
            vps_node_test_and_save,
            vps_node_update,
            vps_node_delete,
            vps_node_connect,
            vps_node_disconnect,
            vps_node_metrics_snapshot,
            vps_root_demote_preflight,
            vps_root_demote_execute,
            vps_java_list,
            vps_java_detect,
            vps_java_install,
            vps_instance_list,
            vps_instance_get,
            vps_instance_create,
            vps_instances_scan,
            vps_instance_import,
            vps_instance_update,
            vps_instance_delete,
            vps_instance_start,
            vps_instance_stop,
            vps_instance_kill,
            vps_instance_restart,
            vps_instance_read_properties,
            vps_instance_write_properties,
            vps_instance_metrics_snapshot,
            vps_instance_check_port,
            vps_console_read_tail,
            vps_console_poll_delta,
            vps_console_load_older,
            vps_console_send_command,
            vps_console_export_sanitized,
            vps_console_stream_start,
            vps_console_stream_stop,
            vps_mods_list,
            vps_mods_toggle,
            vps_mods_upload,
            vps_mods_delete,
            vps_content_install,
            vps_datapacks_list,
            vps_datapacks_toggle,
            vps_datapacks_upload,
            vps_datapacks_delete,
            vps_worlds_list,
            vps_worlds_activate,
            vps_worlds_delete,
            vps_files_list,
            vps_files_read_text,
            vps_files_write_text,
            vps_files_create,
            vps_files_rename,
            vps_files_delete,
            vps_files_download,
            vps_files_upload,
        ])
        .build()
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_node_list() -> Result<Vec<VpsNode>> {
    Ok(vps::list_nodes().await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_node_get(node_id: &str) -> Result<VpsNode> {
    Ok(vps::get_node(node_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_probe_host_key(
    host: &str,
    port: u16,
) -> Result<VpsHostKeyProbeResult> {
    Ok(vps::probe_host_key(host, port).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_trust_host_key(
    host: &str,
    port: u16,
    key_algorithm: &str,
    fingerprint_sha256: &str,
    allow_replace_mismatch: Option<bool>,
) -> Result<()> {
    Ok(vps::trust_host_key(
        host,
        port,
        key_algorithm,
        fingerprint_sha256,
        allow_replace_mismatch.unwrap_or(false),
    )
    .await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub fn vps_generate_keypair() -> Result<VpsKeypairDraft> {
    Ok(vps::generate_keypair()?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub fn vps_discard_keypair_draft(draft_key_id: &str) -> Result<()> {
    vps::discard_keypair_draft(draft_key_id);
    Ok(())
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_inspect_private_key_file(
    path: &str,
) -> Result<VpsKeyInspection> {
    Ok(vps::inspect_private_key_file(path).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_node_test_and_save(
    request: VpsNodeCreateRequest,
) -> Result<VpsNode> {
    Ok(vps::test_and_save_node(request).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_node_update(request: VpsNodeUpdateRequest) -> Result<VpsNode> {
    Ok(vps::update_node(request).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_node_delete(node_id: &str) -> Result<()> {
    Ok(vps::delete_node(node_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_node_connect(node_id: &str) -> Result<VpsNode> {
    Ok(vps::connect_node(node_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_node_disconnect(node_id: &str) -> Result<()> {
    Ok(vps::disconnect_node_session(node_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_node_metrics_snapshot(
    node_id: &str,
) -> Result<VpsNodeMetrics> {
    Ok(vps::get_node_metrics(node_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_root_demote_preflight(
    host: &str,
    port: u16,
    root_auth: VpsAuthInput,
    target_username: &str,
) -> Result<VpsRootDemotePreflight> {
    Ok(
        vps::root_demote_preflight(host, port, root_auth, target_username)
            .await?,
    )
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_root_demote_execute(
    node_name: &str,
    host: &str,
    port: u16,
    root_auth: VpsAuthInput,
    target_username: &str,
    auth_mode: Option<VpsRootDemoteAuthMode>,
) -> Result<VpsRootDemoteResult> {
    Ok(vps::root_demote_execute(
        node_name,
        host,
        port,
        root_auth,
        target_username,
        auth_mode.unwrap_or_default(),
    )
    .await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_java_list(node_id: &str) -> Result<Vec<VpsJavaRuntime>> {
    Ok(vps::list_java_runtimes(node_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_java_detect(node_id: &str) -> Result<Vec<VpsJavaRuntime>> {
    Ok(vps::detect_java_runtimes(node_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_java_install(
    request: VpsJavaInstallRequest,
) -> Result<VpsJavaRuntime> {
    Ok(vps::install_java_runtime(request).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instance_list(node_id: &str) -> Result<Vec<VpsInstance>> {
    Ok(vps::list_instances(node_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instance_get(instance_id: &str) -> Result<VpsInstance> {
    Ok(vps::get_instance(instance_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instance_create<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    request: VpsInstanceCreateRequest,
    webview: tauri::Webview<R>,
    on_missing: Option<tauri::ipc::JavaScriptChannelId>,
    on_progress: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<VpsInstance> {
    use tauri::Listener;
    let on_progress =
        on_progress.map(|id| id.channel_on::<_, String>(webview.clone()));
    let on_missing = on_missing
        .map(|id| id.channel_on::<_, (String, usize, usize, String)>(webview));
    Ok(vps::create_instance(
        request,
        move |missing, total, details| async move {
            let Some(channel) = on_missing else {
                return false;
            };
            let event = format!("vps-pack-repair-{}", uuid::Uuid::new_v4());
            let (tx, rx) = tokio::sync::oneshot::channel();
            let listener = app.once(event.clone(), move |reply| {
                let _ = tx.send(reply.payload() == "true");
            });
            let accepted =
                if channel.send((event, missing, total, details)).is_ok() {
                    matches!(
                        tokio::time::timeout(
                            std::time::Duration::from_secs(600),
                            rx
                        )
                        .await,
                        Ok(Ok(true))
                    )
                } else {
                    false
                };
            app.unlisten(listener);
            accepted
        },
        move |line| {
            if let Some(channel) = &on_progress {
                let _ = channel.send(line);
            }
        },
    )
    .await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instances_scan(
    node_id: &str,
    custom_paths: Option<Vec<String>>,
) -> Result<Vec<VpsDiscoveredInstance>> {
    Ok(vps::scan_instances(node_id, custom_paths.unwrap_or_default()).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instance_import(
    request: VpsInstanceImportRequest,
) -> Result<VpsInstance> {
    Ok(vps::import_instance(request).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instance_update(
    request: VpsInstanceUpdateRequest,
) -> Result<VpsInstance> {
    Ok(vps::update_instance(request).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instance_delete(
    instance_id: &str,
    delete_remote_files: Option<bool>,
) -> Result<()> {
    Ok(
        vps::delete_instance(instance_id, delete_remote_files.unwrap_or(false))
            .await?,
    )
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instance_start(instance_id: &str) -> Result<()> {
    Ok(vps::start_instance(instance_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instance_stop(instance_id: &str) -> Result<()> {
    Ok(vps::stop_instance(instance_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instance_kill(instance_id: &str) -> Result<()> {
    Ok(vps::kill_instance(instance_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instance_metrics_snapshot(
    instance_id: &str,
) -> Result<VpsInstanceMetrics> {
    Ok(vps::get_instance_metrics(instance_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instance_check_port(
    instance_id: &str,
) -> Result<VpsPortCheckResult> {
    Ok(vps::check_instance_port(instance_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_console_read_tail(
    instance_id: &str,
    tail_lines: Option<usize>,
) -> Result<VpsConsoleChunk> {
    Ok(vps::console_read_tail(instance_id, tail_lines.unwrap_or(500)).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_console_poll_delta(
    instance_id: &str,
    from_offset: u64,
) -> Result<VpsConsoleChunk> {
    Ok(vps::console_poll_delta(instance_id, from_offset).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_console_load_older(
    instance_id: &str,
    before_offset: u64,
) -> Result<VpsConsoleChunk> {
    Ok(vps::console_load_older(instance_id, before_offset).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_console_send_command(
    instance_id: &str,
    command: &str,
) -> Result<()> {
    Ok(vps::console_send_command(instance_id, command).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_console_export_sanitized(instance_id: &str) -> Result<String> {
    Ok(vps::console_export_sanitized(instance_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_mods_list(instance_id: &str) -> Result<Vec<VpsModEntry>> {
    Ok(vps::list_mods(instance_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_mods_toggle(
    instance_id: &str,
    filename: &str,
    enable: bool,
) -> Result<VpsModEntry> {
    Ok(vps::toggle_mod(instance_id, filename, enable).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_mods_upload(
    instance_id: &str,
    local_paths: Vec<String>,
) -> Result<Vec<VpsModEntry>> {
    Ok(vps::upload_mods(instance_id, local_paths).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_mods_delete(instance_id: &str, filename: &str) -> Result<()> {
    Ok(vps::delete_mod(instance_id, filename).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_content_install(
    request: VpsContentInstallRequest,
) -> Result<VpsContentInstallResult> {
    Ok(vps::install_community_content(request).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_datapacks_list(instance_id: &str) -> Result<Vec<VpsModEntry>> {
    Ok(vps::list_datapacks(instance_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_datapacks_toggle(
    instance_id: &str,
    filename: &str,
    enable: bool,
) -> Result<VpsModEntry> {
    Ok(vps::toggle_datapack(instance_id, filename, enable).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_datapacks_upload(
    instance_id: &str,
    local_paths: Vec<String>,
) -> Result<Vec<VpsModEntry>> {
    Ok(vps::upload_datapacks(instance_id, local_paths).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_datapacks_delete(
    instance_id: &str,
    filename: &str,
) -> Result<()> {
    Ok(vps::delete_datapack(instance_id, filename).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_worlds_list(instance_id: &str) -> Result<Vec<VpsWorldEntry>> {
    Ok(vps::list_worlds(instance_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_worlds_activate(
    instance_id: &str,
    world_name: &str,
) -> Result<VpsInstance> {
    Ok(vps::activate_world(instance_id, world_name).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_worlds_delete(
    instance_id: &str,
    world_name: &str,
) -> Result<()> {
    Ok(vps::delete_world(instance_id, world_name).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_files_list(
    instance_id: &str,
    relative_path: &str,
) -> Result<Vec<VpsFileEntry>> {
    Ok(vps::list_instance_files(instance_id, relative_path).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_files_read_text(
    instance_id: &str,
    relative_path: &str,
) -> Result<String> {
    Ok(vps::read_instance_text_file(instance_id, relative_path).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_files_write_text(
    instance_id: &str,
    relative_path: &str,
    content: &str,
) -> Result<()> {
    Ok(
        vps::write_instance_text_file(instance_id, relative_path, content)
            .await?,
    )
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_files_create(
    instance_id: &str,
    relative_path: &str,
    is_directory: bool,
) -> Result<()> {
    Ok(
        vps::create_instance_file(instance_id, relative_path, is_directory)
            .await?,
    )
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_files_rename(
    instance_id: &str,
    old_relative_path: &str,
    new_relative_path: &str,
) -> Result<()> {
    Ok(vps::rename_instance_file(
        instance_id,
        old_relative_path,
        new_relative_path,
    )
    .await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_files_delete(
    instance_id: &str,
    relative_path: &str,
    recursive: bool,
) -> Result<()> {
    Ok(
        vps::delete_instance_file(instance_id, relative_path, recursive)
            .await?,
    )
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_files_download(
    instance_id: &str,
    relative_path: &str,
    local_destination: &str,
) -> Result<()> {
    Ok(vps::download_instance_file(
        instance_id,
        relative_path,
        local_destination,
    )
    .await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_files_upload(
    instance_id: &str,
    relative_dir: &str,
    local_paths: Vec<String>,
) -> Result<Vec<VpsFileEntry>> {
    Ok(
        vps::upload_instance_files(instance_id, relative_dir, local_paths)
            .await?,
    )
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instance_restart(instance_id: &str) -> Result<()> {
    Ok(vps::restart_instance(instance_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instance_read_properties(
    instance_id: &str,
) -> Result<VpsPropertiesDocument> {
    Ok(vps::read_instance_properties(instance_id).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_instance_write_properties(
    instance_id: &str,
    content: &str,
) -> Result<VpsInstance> {
    Ok(vps::write_instance_properties(instance_id, content).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_console_stream_start(
    instance_id: &str,
    lease: &str,
) -> Result<()> {
    Ok(vps::console_stream_start(instance_id, lease).await?)
}

#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn vps_console_stream_stop(
    instance_id: &str,
    lease: &str,
) -> Result<()> {
    Ok(vps::console_stream_stop(instance_id, lease).await?)
}
