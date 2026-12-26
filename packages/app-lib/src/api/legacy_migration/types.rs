// SPDX-FileCopyrightText: 2026 AxLegacy Community
// SPDX-License-Identifier: GPL-3.0-only

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LegacySourceDetection {
    /// Path pre-selected in the Windows installer (peeked without clearing).
    pub pending_from_installer: Option<String>,
    /// Upstream launcher installation directory discovered from the OS
    /// (e.g. Windows Registry Uninstall / manufacturer keys), if present.
    #[serde(default)]
    pub detected_install_dir: Option<String>,
    /// Auto-detected upstream data directory on this machine.
    pub auto_detected_path: Option<String>,
    /// Final recommended source path for pre-filling the wizard.
    pub recommended_path: Option<String>,
    /// True when triggered by the installer so OOBE auto-expands the wizard.
    pub auto_expand: bool,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum MigrationDomain {
    CoreSettings,
    Appearance,
    ThemePacks,
    AiProviders,
    Translation,
    Skins,
    Favorites,
    SyncConfig,
    JavaRuntimes,
    PlaytimeRecords,
    Instances,
    LocalServers,
    BackupSettings,
}

impl MigrationDomain {
    /// Canonical dependency-ordered execution sequence.
    pub const ALL_ORDERED: [Self; 13] = [
        Self::CoreSettings,
        Self::ThemePacks,
        Self::Appearance,
        Self::AiProviders,
        Self::Translation,
        Self::Skins,
        Self::Favorites,
        Self::JavaRuntimes,
        Self::Instances,
        Self::SyncConfig,
        Self::PlaytimeRecords,
        Self::LocalServers,
        Self::BackupSettings,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceStorageFormat {
    DocumentStore,
    LegacySqlite,
    Hybrid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationNoticeCode {
    SourceProcessRunning,
    SourceDatabaseInUseOrCorrupt,
    PartialFileAccessDenied,
    InsufficientDiskSpace,
    MacosKeychainPromptExpected,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MigrationNotice {
    pub code: MigrationNoticeCode,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainInspection {
    pub domain: MigrationDomain,
    pub available: bool,
    pub item_count: usize,
    pub estimated_bytes: u64,
    pub default_selected: bool,
    pub detail_counts: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceToneInspection {
    /// True when the source uses upstream default tone (no active theme pack,
    /// no custom theme colors, and accent color is missing/empty/"pink").
    pub is_upstream_default_tone: bool,
    pub source_accent_color: Option<String>,
    pub active_theme_pack_id: Option<String>,
    pub custom_background_exists: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentToneChoice {
    UseLegacyDefault,
    KeepSourceTone,
}

impl Default for AccentToneChoice {
    fn default() -> Self {
        Self::UseLegacyDefault
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiMigrationAction {
    DirectBuiltin,
    DirectCustom,
    ConvertToCustom,
    ConvertToCustomNeedsEndpoint,
    SkipUnsupportedAuth,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AiProviderMigrationPreview {
    pub source_provider_id: String,
    pub display_name: String,
    pub action: AiMigrationAction,
    pub resolved_protocol: String,
    pub resolved_endpoint: String,
    /// Whether this provider uses an API key (actual Keyring read is deferred to `run`).
    pub expects_api_key: bool,
    pub model_count: usize,
    pub enabled_in_source: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DangerZoneEntry {
    pub key: String,
    pub preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyMigrationInspection {
    pub settings_dir: String,
    pub content_dir: String,
    pub format: SourceStorageFormat,
    pub domains: Vec<DomainInspection>,
    pub appearance_tone: AppearanceToneInspection,
    pub ai_providers: Vec<AiProviderMigrationPreview>,
    pub danger_zone_keys: Vec<DangerZoneEntry>,
    pub estimated_copy_bytes: u64,
    pub target_available_bytes: Option<u64>,
    pub target_config_dir: String,
    pub source_process_running: bool,
    pub warnings: Vec<MigrationNotice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    MergeKeepExisting,
    Overwrite,
}

impl Default for ConflictPolicy {
    fn default() -> Self {
        Self::MergeKeepExisting
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyMigrationRequest {
    pub source_dir: String,
    pub selected_domains: Vec<MigrationDomain>,
    #[serde(default)]
    pub conflict_policy: ConflictPolicy,
    #[serde(default)]
    pub accent_tone_choice: AccentToneChoice,
    #[serde(default)]
    pub include_danger_zone_settings: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyMigrationProgressEvent {
    pub current_domain: MigrationDomain,
    pub completed_domains: usize,
    pub total_domains: usize,
    pub domain_fraction: f32,
    pub message_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DomainOutcomeStatus {
    Succeeded,
    Partial,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainOutcome {
    pub domain: MigrationDomain,
    pub status: DomainOutcomeStatus,
    pub imported_count: usize,
    pub skipped_count: usize,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConvertedAiProviderOutcome {
    pub source_provider_id: String,
    pub target_provider_id: String,
    pub custom_name: String,
    pub endpoint: String,
    pub needs_endpoint: bool,
    pub api_key_migrated: bool,
    pub translation_rebound: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyMigrationReport {
    pub source_dir: String,
    pub outcomes: Vec<DomainOutcome>,
    pub converted_ai_providers: Vec<ConvertedAiProviderOutcome>,
    pub follow_up_notices: Vec<String>,
}

/// Safety multiplier (1.1x) applied to required disk space before copying.
pub fn required_disk_bytes_with_margin(copy_bytes: u64) -> u64 {
    copy_bytes.saturating_add(copy_bytes / 10)
}
