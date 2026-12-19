// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! Domain types and frontend-safe DTOs for VPS remote server management.
//!
//! Security invariant: NO struct implementing `Serialize` in this module may
//! ever contain a plaintext password, private key, or passphrase.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VpsAuthKind {
    Password,
    ImportedKey,
    GeneratedKey,
    SshAgent,
}

impl VpsAuthKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::ImportedKey => "imported_key",
            Self::GeneratedKey => "generated_key",
            Self::SshAgent => "ssh_agent",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "password" => Some(Self::Password),
            "imported_key" => Some(Self::ImportedKey),
            "generated_key" => Some(Self::GeneratedKey),
            "ssh_agent" => Some(Self::SshAgent),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VpsKeepaliveBackend {
    Tmux,
    SystemdUser,
    Screen,
    None,
}

impl VpsKeepaliveBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tmux => "tmux",
            Self::SystemdUser => "systemd_user",
            Self::Screen => "screen",
            Self::None => "none",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "tmux" => Self::Tmux,
            "systemd_user" => Self::SystemdUser,
            "screen" => Self::Screen,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VpsConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
}

/// Frontend-safe representation of a managed VPS node.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsNode {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_kind: VpsAuthKind,
    pub has_passphrase: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_key_openssh: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub libc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os_pretty_name: Option<String>,
    pub keepalive_backend: VpsKeepaliveBackend,
    pub connection_state: VpsConnectionState,
    pub instance_count: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Internal DB row including opaque OS keyring reference (never serialized to IPC).
#[derive(Debug, Clone)]
pub(crate) struct VpsNodeRecord {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_kind: VpsAuthKind,
    pub credential_ref: Option<String>,
    pub has_passphrase: bool,
    pub public_key_openssh: Option<String>,
    pub arch: Option<String>,
    pub libc: Option<String>,
    pub os_pretty_name: Option<String>,
    pub keepalive_backend: VpsKeepaliveBackend,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VpsHostKeyStatus {
    Trusted,
    NewHost,
    Mismatch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsHostKeyProbeResult {
    pub host: String,
    pub port: u16,
    pub key_algorithm: String,
    pub fingerprint_sha256: String,
    pub status: VpsHostKeyStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_fingerprint_sha256: Option<String>,
}

/// Returned when generating an Ed25519 keypair locally.
/// The private key stays in backend-only memory until attached to a node.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsKeypairDraft {
    pub draft_key_id: String,
    pub public_key_openssh: String,
    pub fingerprint_sha256: String,
    pub deploy_command: String,
}

/// Result of inspecting a user-selected private key file on disk.
/// Never returns the private key bytes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsKeyInspection {
    pub key_algorithm: String,
    pub encrypted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_key_openssh: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint_sha256: Option<String>,
}

/// Auth input supplied when creating/testing a node or running root demotion.
/// Deserialized only on IPC ingress; never serialized back out.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VpsAuthInput {
    Password {
        password: String,
    },
    ImportedKey {
        private_key_path: String,
        #[serde(default)]
        passphrase: Option<String>,
    },
    GeneratedKey {
        draft_key_id: String,
    },
    SshAgent,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsNodeCreateRequest {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: VpsAuthInput,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsNodeUpdateRequest {
    pub node_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub auth: Option<VpsAuthInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsHostProbeInfo {
    pub arch: String,
    pub libc: String,
    pub os_pretty_name: String,
    pub keepalive_backend: VpsKeepaliveBackend,
    pub is_root: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsNodeMetrics {
    pub node_id: String,
    pub collected_at: i64,
    pub cpu_total_percent: f32,
    pub cpu_max_core_percent: f32,
    pub cpu_core_count: u32,
    pub mem_total_bytes: u64,
    pub mem_used_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub disk_mount: String,
    pub disk_total_bytes: u64,
    pub disk_available_bytes: u64,
    pub disk_low_warning: bool,
    pub net_rx_bytes_per_sec: u64,
    pub net_tx_bytes_per_sec: u64,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum VpsRootDemoteAuthMode {
    #[default]
    Ed25519Key,
    RandomPassword,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsRootDemotePreflight {
    pub host: String,
    pub port: u16,
    pub target_username: String,
    pub user_already_exists: bool,
    pub selinux_enforcing: bool,
    #[serde(default)]
    pub sshd_config_verified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password_auth_enabled: Option<bool>,
    pub has_allow_users_restriction: bool,
    pub has_allow_groups_restriction: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_users_line: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_groups_line: Option<String>,
    pub can_proceed_without_sshd_edit: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsRootDemoteResult {
    pub node: VpsNode,
    pub target_username: String,
    pub auth_mode: VpsRootDemoteAuthMode,
    pub selinux_relabeled: bool,
    pub root_session_wiped: bool,
}

// --- Phase 2: Java Runtimes, Server Instances & Console ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VpsJavaVendor {
    Temurin,
    Zulu,
    Dragonwell,
    Corretto,
    Graalvm,
    Semeru,
}

impl VpsJavaVendor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Temurin => "temurin",
            Self::Zulu => "zulu",
            Self::Dragonwell => "dragonwell",
            Self::Corretto => "corretto",
            Self::Graalvm => "graalvm",
            Self::Semeru => "semeru",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsJavaRuntime {
    pub id: String,
    pub node_id: String,
    pub java_path: String,
    pub version: String,
    pub major_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    pub managed_by_axolotl: bool,
    pub last_checked_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsJavaInstallRequest {
    pub node_id: String,
    pub vendor: VpsJavaVendor,
    pub major_version: u32,
    #[serde(default)]
    pub mirror_url: Option<String>,
    #[serde(default)]
    pub prefer_local_upload: bool,
    #[serde(default)]
    pub ignore_space_check_failure: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VpsInstanceStatus {
    Stopped,
    Running,
    Crashed,
    OomKilled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsInstance {
    pub id: String,
    pub node_id: String,
    pub name: String,
    pub jar_name: String,
    pub work_dir: String,
    pub server_type: String,
    pub game_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loader_version: Option<String>,
    pub java_path: String,
    pub memory_mb: u32,
    pub jvm_args: Vec<String>,
    pub port: u16,
    pub eula_accepted: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsInstanceCreateRequest {
    pub modpack_path: Option<String>,
    #[serde(default)]
    pub local_pack_download: bool,
    pub node_id: String,
    /// Optional custom alias; defaults to `jar_name` when omitted or blank.
    #[serde(default)]
    pub name: Option<String>,
    pub server_type: String,
    pub game_version: String,
    #[serde(default)]
    pub loader_version: Option<String>,
    pub download_url: String,
    pub jar_name: String,
    #[serde(default)]
    pub expected_sha1: Option<String>,
    #[serde(default)]
    pub is_installer: bool,
    pub java_path: String,
    pub memory_mb: u32,
    #[serde(default)]
    pub jvm_args: Vec<String>,
    pub port: u16,
    pub eula_accepted: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsInstanceUpdateRequest {
    pub instance_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub java_path: Option<String>,
    #[serde(default)]
    pub memory_mb: Option<u32>,
    #[serde(default)]
    pub jvm_args: Option<Vec<String>>,
    #[serde(default)]
    pub port: Option<u16>,
}

/// Candidate Minecraft server instance discovered on a remote VPS host.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsDiscoveredInstance {
    pub work_dir: String,
    pub suggested_name: String,
    pub server_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_version: Option<String>,
    pub jar_candidates: Vec<String>,
    pub suggested_jar: String,
    pub port: u16,
    pub eula_accepted: bool,
    pub writable: bool,
    pub already_managed: bool,
    pub running_externally: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detected_java_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detected_memory_mb: Option<u32>,
    /// `"running_process"` | `"axolotl_dir"` | `"scan"` | `"manual"`
    pub source_hint: String,
}

/// Request to adopt an existing remote Minecraft server directory into a VPS node.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsInstanceImportRequest {
    pub node_id: String,
    pub work_dir: String,
    #[serde(default)]
    pub name: Option<String>,
    pub server_type: String,
    pub game_version: String,
    #[serde(default)]
    pub loader_version: Option<String>,
    pub jar_name: String,
    pub java_path: String,
    pub memory_mb: u32,
    #[serde(default)]
    pub jvm_args: Vec<String>,
    pub port: u16,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsInstanceMetrics {
    pub instance_id: String,
    pub status: VpsInstanceStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub rss_bytes: u64,
    pub allocated_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub players_online: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub players_max: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ping_ms: Option<i64>,
    #[serde(default = "default_true")]
    pub writable: bool,
    #[serde(default)]
    pub externally_managed: bool,
    #[serde(default = "default_true")]
    pub controllable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_unit: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsPortCheckResult {
    pub host: String,
    pub port: u16,
    pub reachable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub players_online: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub players_max: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsConsoleChunk {
    pub lines: Vec<String>,
    pub start_offset: u64,
    pub end_offset: u64,
    pub has_more_history: bool,
    pub reset: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsModEntry {
    pub filename: String,
    pub enabled: bool,
    pub size_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsConsoleLogEvent {
    pub instance_id: String,
    pub lines: Vec<String>,
    pub reset: bool,
    pub ended: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_offset: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_offset: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_more_history: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsPropertiesDocument {
    pub exists: bool,
    pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VpsContentKind {
    Mod,
    Datapack,
    World,
}

fn default_activate_world() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsContentInstallRequest {
    pub instance_id: String,
    pub kind: VpsContentKind,
    pub download_url: String,
    pub file_name: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub sha512: Option<String>,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default = "default_activate_world")]
    pub activate_world: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsContentInstallResult {
    pub kind: VpsContentKind,
    pub file_name: String,
    pub remote_path: String,
    pub size_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world_name: Option<String>,
    pub activated_world: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsContentInstallProgressEvent {
    pub instance_id: String,
    pub kind: VpsContentKind,
    pub file_name: String,
    pub stage: String,
    pub downloaded_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsWorldEntry {
    pub name: String,
    pub active: bool,
    pub datapack_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VpsFileEntryType {
    File,
    Directory,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VpsFileEntry {
    pub name: String,
    #[serde(rename = "type")]
    pub entry_type: VpsFileEntryType,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<i64>,
}
