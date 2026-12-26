// SPDX-FileCopyrightText: 2026 AxLegacy Community
// SPDX-License-Identifier: GPL-3.0-only

//! Strictly read-only inspection & parsing of an upstream Axolotl Launcher v1
//! data directory (supporting both DocumentStore JSON layout and legacy
//! SQLite `app.db` layout without ever modifying source files or reading the
//! OS Keyring).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tempfile::TempDir;

use super::ai_fallback::classify_provider_preview;
use super::detect::{
    UPSTREAM_PORTABLE_DIR_NAME, available_disk_bytes,
    derive_sibling_roaming_dir, is_plausible_upstream_dir,
    is_upstream_install_dir, is_upstream_process_running,
    standard_upstream_settings_dir, upstream_pending_resource_dir_hint,
};
use super::types::{
    AppearanceToneInspection, DangerZoneEntry, DomainInspection,
    LegacyMigrationInspection, MigrationDomain, MigrationNotice,
    MigrationNoticeCode, SourceStorageFormat,
};
use crate::state::documents::ai::{AiDocument, ProviderConfig, ProviderModel};
use crate::state::documents::java::{
    ExternalJavaApproval, JavaDefault, JavaDocument, JavaRuntime,
};
use crate::state::documents::settings::DANGER_ZONE;
use crate::state::documents::translation::TranslationDocument;
use crate::state::favorite_groups::FavoriteGroupsFile;
use crate::state::instance_groups::InstanceGroupsFile;
use crate::state::user_state::favorites::Favorite;
use crate::{ErrorKind, Result};

/// Maximum JSON file size we read from an external source directory (16 MiB).
const MAX_SOURCE_JSON_BYTES: u64 = 16 << 20;

/// Parsed snapshot of a read-only upstream data directory.
#[derive(Debug)]
pub(crate) struct SourceSnapshot {
    pub settings_dir: PathBuf,
    pub content_dir: PathBuf,
    pub format: SourceStorageFormat,
    /// Domain JSON maps (`appearance`, `download`, `game`, `network`, `privacy`, `backup`).
    pub settings_domains: BTreeMap<String, Map<String, Value>>,
    /// Proxy & CurseForge API key columns (if stored in SQLite).
    pub proxy_mode: Option<String>,
    pub proxy_url: Option<String>,
    pub proxy_username: Option<String>,
    pub proxy_password: Option<String>,
    pub curseforge_api_key: Option<String>,
    pub ai: Option<AiDocument>,
    pub translation: Option<TranslationDocument>,
    pub java: Option<JavaDocument>,
    pub instance_groups: Option<InstanceGroupsFile>,
    pub favorite_groups: Option<FavoriteGroupsFile>,
    pub favorites: Vec<Favorite>,
    pub skins_media: Option<Map<String, Value>>,
    pub sqlite_skins: Vec<LegacySqliteSkin>,
    pub sqlite_offline_skins: Vec<LegacySqliteOfflineSkin>,
    pub playtime_rows: Vec<LegacyPlaytimeRow>,
    pub sync_root_present: bool,
    pub theme_pack_ids: Vec<String>,
    pub instance_folders: Vec<PathBuf>,
    pub server_folders: Vec<PathBuf>,
    pub external_minecraft_roots: Vec<String>,
    pub warnings: Vec<MigrationNotice>,
}

#[derive(Debug, Clone)]
pub(crate) struct LegacySqliteSkin {
    pub player_uuid: String,
    pub texture_key: String,
    pub variant: String,
    pub cape_id: Option<String>,
    pub display_order: i64,
    pub texture_bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct LegacySqliteOfflineSkin {
    pub player_uuid: String,
    pub texture_key: String,
    pub variant: String,
}

#[derive(Debug, Clone)]
pub(crate) struct LegacyPlaytimeRow {
    pub played_on: String,
    pub instance_id: String,
    pub instance_name: String,
    pub played_seconds: i64,
    pub session_count: i64,
}

/// Validates that `source_dir` exists, is a directory, and does not overlap
/// with the running launcher's own `settings_dir` or `config_dir`.
pub(crate) async fn validate_source_dir(
    source_dir: &Path,
    target_settings_dir: &Path,
    target_config_dir: &Path,
) -> Result<PathBuf> {
    let meta = tokio::fs::metadata(source_dir).await.map_err(|_| {
        ErrorKind::InputError(format!(
            "Source directory does not exist: {}",
            source_dir.display()
        ))
    })?;
    if !meta.is_dir() {
        return Err(ErrorKind::InputError(format!(
            "Source path is not a directory: {}",
            source_dir.display()
        ))
        .into());
    }

    let source_canon = canonicalize_async(source_dir).await?;
    for target in [target_settings_dir, target_config_dir] {
        if tokio::fs::try_exists(target).await.unwrap_or(false) {
            if let Ok(target_canon) = canonicalize_async(target).await {
                if paths_overlap(&source_canon, &target_canon) {
                    return Err(ErrorKind::InputError(
                        "Source directory cannot be the same as or overlap with the current Axolotl Legacy data directory".into(),
                    )
                    .into());
                }
            }
        }
    }

    Ok(source_canon)
}

async fn canonicalize_async(path: &Path) -> Result<PathBuf> {
    let resolved = tokio::fs::canonicalize(path).await?;
    // Strip Windows verbatim prefix `\\?\` when possible for consistent display & prefix matching.
    #[cfg(target_os = "windows")]
    {
        let text = resolved.to_string_lossy();
        if let Some(stripped) = text.strip_prefix(r"\\?\") {
            if !stripped.starts_with("UNC\\") {
                return Ok(PathBuf::from(stripped));
            }
        }
    }
    Ok(resolved)
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('\\', "/");
        #[cfg(target_os = "windows")]
        let s = s.to_ascii_lowercase();
        s.trim_end_matches('/').to_string()
    };
    let na = norm(a);
    let nb = norm(b);
    na == nb
        || na.strip_prefix(&nb).is_some_and(|r| r.starts_with('/'))
        || nb.strip_prefix(&na).is_some_and(|r| r.starts_with('/'))
}

/// Resolves a user-selected or registry-discovered upstream directory into
/// `(settings_dir, explicit_content_override)`.
///
/// Handles all real-world upstream layouts transparently:
/// - Portable install dir containing `.Axolotl/` -> uses `<dir>/.Axolotl`
/// - Standard install dir containing `Axolotl Launcher.exe` -> resolves the
///   associated settings directory (platform Roaming settings dir, sibling
///   `AppData\Roaming` dir, or `PendingResourceDirectory`)
/// - Custom content directory (`profiles/`, `servers/`, `meta/` without
///   settings files) -> if the standard upstream settings dir's `bootstrap.json`
///   points `custom_dir` at this directory, pairs them so both settings and
///   instances/servers migrate together.
async fn resolve_source_directories(
    input_dir: &Path,
) -> (PathBuf, Option<PathBuf>) {
    // 1. Portable folder inside an installation directory (`<install>/.Axolotl`).
    let portable = input_dir.join(UPSTREAM_PORTABLE_DIR_NAME);
    if tokio::fs::metadata(&portable)
        .await
        .is_ok_and(|m| m.is_dir())
        && is_plausible_upstream_dir(&portable).await
    {
        let canon = canonicalize_async(&portable).await.unwrap_or(portable);
        return (canon, None);
    }

    let has_settings_markers =
        tokio::fs::try_exists(&input_dir.join("data").join("settings"))
            .await
            .unwrap_or(false)
            || tokio::fs::try_exists(&input_dir.join("settings"))
                .await
                .unwrap_or(false)
            || tokio::fs::try_exists(&input_dir.join("data").join("system.db"))
                .await
                .unwrap_or(false)
            || tokio::fs::try_exists(&input_dir.join("app.db"))
                .await
                .unwrap_or(false);

    if has_settings_markers {
        return (input_dir.to_path_buf(), None);
    }

    // 2. Non-portable installation directory (`Axolotl Launcher.exe` present, no
    //    settings/data markers directly inside).
    if is_upstream_install_dir(input_dir).await {
        if let Some(std_settings) = standard_upstream_settings_dir().await {
            let canon = canonicalize_async(&std_settings)
                .await
                .unwrap_or(std_settings);
            return (canon, None);
        }
        if let Some(sibling) = derive_sibling_roaming_dir(input_dir) {
            if tokio::fs::metadata(&sibling)
                .await
                .is_ok_and(|m| m.is_dir())
                && is_plausible_upstream_dir(&sibling).await
            {
                let canon =
                    canonicalize_async(&sibling).await.unwrap_or(sibling);
                return (canon, None);
            }
        }
        if let Some(pending) = upstream_pending_resource_dir_hint() {
            if tokio::fs::metadata(&pending)
                .await
                .is_ok_and(|m| m.is_dir())
                && is_plausible_upstream_dir(&pending).await
            {
                let canon =
                    canonicalize_async(&pending).await.unwrap_or(pending);
                return (canon, None);
            }
        }
        return (input_dir.to_path_buf(), None);
    }

    // 3. Custom content directory (e.g. a non-C drive folder containing
    //    `profiles/` or `servers/` while settings live in standard settings dir).
    let has_content_markers =
        tokio::fs::try_exists(&input_dir.join("profiles"))
            .await
            .unwrap_or(false)
            || tokio::fs::try_exists(&input_dir.join("servers"))
                .await
                .unwrap_or(false);

    if has_content_markers {
        if let Some(std_settings) = standard_upstream_settings_dir().await {
            if let Some(configured) =
                read_bootstrap_custom_dir(&std_settings).await
            {
                let configured_canon =
                    canonicalize_async(&configured).await.unwrap_or(configured);
                let input_canon = canonicalize_async(input_dir)
                    .await
                    .unwrap_or_else(|_| input_dir.to_path_buf());
                if same_normalized_path(&configured_canon, &input_canon) {
                    let std_canon = canonicalize_async(&std_settings)
                        .await
                        .unwrap_or(std_settings);
                    return (std_canon, Some(input_canon));
                }
            }
        }
    }

    (input_dir.to_path_buf(), None)
}

async fn read_bootstrap_custom_dir(settings_dir: &Path) -> Option<PathBuf> {
    for rel in ["data/settings/bootstrap.json", "settings/bootstrap.json"] {
        if let Some(map) = read_document_data_map(&settings_dir.join(rel)).await
        {
            if let Some(dir) = map
                .get("custom_dir")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(PathBuf::from(dir));
            }
        }
    }
    None
}

fn same_normalized_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('\\', "/");
        #[cfg(target_os = "windows")]
        let s = s.to_ascii_lowercase();
        s.trim_end_matches('/').to_string()
    };
    norm(a) == norm(b)
}

/// Reads a settings JSON document from `<settings_dir>/data/settings/<name>.json`
/// first, falling back to `<settings_dir>/settings/<name>.json` (older v1 layout).
async fn read_settings_domain_map(
    settings_dir: &Path,
    domain: &str,
) -> Option<Map<String, Value>> {
    let filename = format!("{domain}.json");
    if let Some(map) = read_document_data_map(
        &settings_dir.join("data").join("settings").join(&filename),
    )
    .await
    {
        return Some(map);
    }
    read_document_data_map(&settings_dir.join("settings").join(&filename)).await
}

async fn read_settings_typed_document<T: serde::de::DeserializeOwned>(
    settings_dir: &Path,
    filename: &str,
) -> Option<T> {
    if let Some(doc) = read_typed_document::<T>(
        &settings_dir.join("data").join("settings").join(filename),
    )
    .await
    {
        return Some(doc);
    }
    read_typed_document::<T>(&settings_dir.join("settings").join(filename))
        .await
}

/// Loads a read-only [`SourceSnapshot`] from `source_input_dir`.
///
/// Never modifies any file inside the source directories and never reads the OS Keyring.
pub(crate) async fn load_source_snapshot(
    source_input_dir: &Path,
) -> Result<SourceSnapshot> {
    let (resolved_settings_dir, explicit_content_dir) =
        resolve_source_directories(source_input_dir).await;
    let source_settings_dir = resolved_settings_dir.as_path();

    let mut warnings = Vec::new();
    let settings_json_dir = source_settings_dir.join("data").join("settings");
    let legacy_settings_json_dir = source_settings_dir.join("settings");
    let has_doc_dir = tokio::fs::try_exists(&settings_json_dir)
        .await
        .unwrap_or(false)
        || tokio::fs::try_exists(&legacy_settings_json_dir)
            .await
            .unwrap_or(false);
    let system_db_path = source_settings_dir.join("data").join("system.db");
    let legacy_app_db_path = source_settings_dir.join("app.db");
    let has_system_db = tokio::fs::try_exists(&system_db_path)
        .await
        .unwrap_or(false);
    let has_app_db = tokio::fs::try_exists(&legacy_app_db_path)
        .await
        .unwrap_or(false);

    let format = match (has_doc_dir, has_app_db) {
        (true, false) => SourceStorageFormat::DocumentStore,
        (false, true) => SourceStorageFormat::LegacySqlite,
        (true, true) => SourceStorageFormat::Hybrid,
        (false, false) => SourceStorageFormat::DocumentStore,
    };

    // Keep temporary SQLite snapshot copies alive for the duration of this load.
    let temp_dir = TempDir::new().map_err(|error| {
        ErrorKind::FSError(format!(
            "Failed to create temporary directory for read-only database inspection: {error}"
        ))
    })?;

    let mut settings_domains: BTreeMap<String, Map<String, Value>> =
        BTreeMap::new();
    for domain in [
        "appearance",
        "download",
        "game",
        "network",
        "privacy",
        "backup",
        "bootstrap",
    ] {
        if let Some(map) =
            read_settings_domain_map(source_settings_dir, domain).await
        {
            settings_domains.insert(domain.to_string(), map);
        }
    }

    // Open copied SQLite DBs read-only (preferring system.db for core columns, falling back to app.db).
    let primary_db_pool = if has_system_db {
        open_copied_sqlite_readonly(
            &system_db_path,
            temp_dir.path(),
            "system",
            &mut warnings,
        )
        .await
    } else if has_app_db {
        open_copied_sqlite_readonly(
            &legacy_app_db_path,
            temp_dir.path(),
            "app",
            &mut warnings,
        )
        .await
    } else {
        None
    };

    let fallback_app_pool = if has_system_db && has_app_db {
        open_copied_sqlite_readonly(
            &legacy_app_db_path,
            temp_dir.path(),
            "app-fallback",
            &mut warnings,
        )
        .await
    } else {
        None
    };

    // Resolve content_dir (explicit override -> bootstrap.json custom_dir -> SQLite settings.custom_dir -> settings_dir).
    let mut custom_dir = explicit_content_dir.or_else(|| {
        settings_domains
            .get("bootstrap")
            .and_then(|map| map.get("custom_dir"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    });

    if custom_dir.is_none() {
        if let Some(pool) =
            primary_db_pool.as_ref().or(fallback_app_pool.as_ref())
        {
            custom_dir = read_sqlite_single_string(
                pool,
                "SELECT custom_dir FROM settings WHERE id = 0",
            )
            .await
            .map(PathBuf::from);
        }
    }

    // Never keep bootstrap in migrated domains.
    settings_domains.remove("bootstrap");

    let content_dir = match custom_dir {
        Some(dir) if tokio::fs::try_exists(&dir).await.unwrap_or(false) => {
            canonicalize_async(&dir).await.unwrap_or(dir)
        }
        _ => source_settings_dir.to_path_buf(),
    };

    // Read modern document-store proxy.json & content_providers.json first, then
    // backfill missing core settings from legacy SQLite `settings` row.
    let mut proxy_mode = None;
    let mut proxy_url = None;
    let mut proxy_username = None;
    let mut proxy_password = None;
    let mut curseforge_api_key = None;

    if let Some(proxy_map) =
        read_settings_domain_map(source_settings_dir, "proxy").await
    {
        proxy_mode = proxy_map
            .get("mode")
            .and_then(Value::as_str)
            .map(str::to_string);
        proxy_url = proxy_map
            .get("url")
            .and_then(Value::as_str)
            .map(str::to_string);
        proxy_username = proxy_map
            .get("username")
            .and_then(Value::as_str)
            .map(str::to_string);
        proxy_password = proxy_map
            .get("password")
            .and_then(Value::as_str)
            .map(str::to_string);
    }

    if let Some(cp_map) =
        read_settings_domain_map(source_settings_dir, "content_providers").await
    {
        curseforge_api_key = cp_map
            .get("curseforge_api_key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
    }

    for pool in [primary_db_pool.as_ref(), fallback_app_pool.as_ref()]
        .into_iter()
        .flatten()
    {
        if proxy_mode.is_none() {
            if let Ok(row) = sqlx::query(
                "SELECT proxy_mode, proxy_url, proxy_username, proxy_password FROM settings WHERE id = 0",
            )
            .fetch_optional(pool)
            .await
            {
                if let Some(row) = row {
                    proxy_mode = row.try_get::<String, _>("proxy_mode").ok();
                    proxy_url = row.try_get::<String, _>("proxy_url").ok();
                    proxy_username =
                        row.try_get::<String, _>("proxy_username").ok();
                    proxy_password =
                        row.try_get::<String, _>("proxy_password").ok();
                }
            }
        }
        if curseforge_api_key.is_none() {
            curseforge_api_key = read_sqlite_single_string(
                pool,
                "SELECT curseforge_api_key FROM settings WHERE id = 0",
            )
            .await;
        }
        if !has_doc_dir {
            backfill_settings_domains_from_sqlite(pool, &mut settings_domains)
                .await;
        }
    }

    // Strip telemetry keys from privacy domain.
    if let Some(privacy) = settings_domains.get_mut("privacy") {
        privacy.remove("telemetry");
        privacy.remove("telemetry_consent_version");
    }

    // AI document (JSON first, SQLite fallback).
    let mut ai = read_settings_typed_document::<AiDocument>(
        source_settings_dir,
        "ai.json",
    )
    .await;
    if ai.is_none() {
        for pool in [primary_db_pool.as_ref(), fallback_app_pool.as_ref()]
            .into_iter()
            .flatten()
        {
            if let Some(doc) = read_ai_from_sqlite(pool).await {
                ai = Some(doc);
                break;
            }
        }
    }

    // Translation document (JSON first, SQLite fallback).
    let mut translation = read_settings_typed_document::<TranslationDocument>(
        source_settings_dir,
        "translation.json",
    )
    .await;
    if translation.is_none() {
        for pool in [primary_db_pool.as_ref(), fallback_app_pool.as_ref()]
            .into_iter()
            .flatten()
        {
            if let Some(doc) = read_translation_from_sqlite(pool).await {
                translation = Some(doc);
                break;
            }
        }
    }

    // Java document (JSON first, SQLite fallback).
    let mut java = read_settings_typed_document::<JavaDocument>(
        source_settings_dir,
        "java.json",
    )
    .await;
    if java.is_none() {
        for pool in [primary_db_pool.as_ref(), fallback_app_pool.as_ref()]
            .into_iter()
            .flatten()
        {
            if let Some(doc) = read_java_from_sqlite(pool).await {
                java = Some(doc);
                break;
            }
        }
    }

    // Instance groups & favorite groups (check both data/groups/ and root legacy locations).
    let instance_groups = read_plain_json::<InstanceGroupsFile>(
        &source_settings_dir
            .join("data")
            .join("groups")
            .join("instance_groups.json"),
    )
    .await
    .or(read_plain_json::<InstanceGroupsFile>(
        &source_settings_dir.join("instance_groups.json"),
    )
    .await);

    let favorite_groups = read_plain_json::<FavoriteGroupsFile>(
        &source_settings_dir
            .join("data")
            .join("groups")
            .join("favorite_groups.json"),
    )
    .await
    .or(read_plain_json::<FavoriteGroupsFile>(
        &source_settings_dir.join("favorite_groups.json"),
    )
    .await);

    // Favorites (user_state document first, SQLite fallback).
    let mut favorites = read_favorites_from_document(source_settings_dir).await;
    if favorites.is_empty() {
        for pool in [primary_db_pool.as_ref(), fallback_app_pool.as_ref()]
            .into_iter()
            .flatten()
        {
            let rows = read_favorites_from_sqlite(pool).await;
            if !rows.is_empty() {
                favorites = rows;
                break;
            }
        }
    }

    // Skins & media (media.json first, SQLite fallback).
    let skins_media = read_document_data_map(
        &source_settings_dir
            .join("data")
            .join("media")
            .join("media.json"),
    )
    .await;
    let mut sqlite_skins = Vec::new();
    let mut sqlite_offline_skins = Vec::new();
    if skins_media.is_none() {
        for pool in [primary_db_pool.as_ref(), fallback_app_pool.as_ref()]
            .into_iter()
            .flatten()
        {
            let (skins, offline) = read_skins_from_sqlite(pool).await;
            if !skins.is_empty() || !offline.is_empty() {
                sqlite_skins = skins;
                sqlite_offline_skins = offline;
                break;
            }
        }
    }

    // Daily playtime records (data/records.db first, app.db fallback).
    let records_db_path = source_settings_dir.join("data").join("records.db");
    let mut playtime_rows = Vec::new();
    if tokio::fs::try_exists(&records_db_path)
        .await
        .unwrap_or(false)
    {
        if let Some(pool) = open_copied_sqlite_readonly(
            &records_db_path,
            temp_dir.path(),
            "records",
            &mut warnings,
        )
        .await
        {
            playtime_rows = read_playtime_from_sqlite(&pool).await;
            pool.close().await;
        }
    }
    if playtime_rows.is_empty() {
        for pool in [primary_db_pool.as_ref(), fallback_app_pool.as_ref()]
            .into_iter()
            .flatten()
        {
            let rows = read_playtime_from_sqlite(pool).await;
            if !rows.is_empty() {
                playtime_rows = rows;
                break;
            }
        }
    }

    // External `.minecraft` roots (Direct Link) from settings JSON or SQLite.
    let external_minecraft_roots = read_external_minecraft_roots(
        source_settings_dir,
        primary_db_pool.as_ref(),
    )
    .await;

    // Close temporary pools before TempDir drops.
    if let Some(pool) = primary_db_pool {
        pool.close().await;
    }
    if let Some(pool) = fallback_app_pool {
        pool.close().await;
    }

    // Sync state root presence.
    let sync_root_present = tokio::fs::try_exists(
        &source_settings_dir
            .join("data")
            .join("sync")
            .join("state")
            .join("head.json"),
    )
    .await
    .unwrap_or(false);

    // Installed theme pack IDs.
    let theme_pack_ids = list_subdirs_with_file(
        &source_settings_dir.join("themes"),
        "manifest.json",
    )
    .await
    .into_iter()
    .filter_map(|dir| dir.file_name().map(|n| n.to_string_lossy().to_string()))
    .collect();

    // Instances under `<content_dir>/profiles/*`.
    let instance_folders =
        list_direct_subdirs(&content_dir.join("profiles")).await;

    // Local servers under `<content_dir>/servers/*` with `axolotl-server.json`.
    let server_folders = list_subdirs_with_file(
        &content_dir.join("servers"),
        "axolotl-server.json",
    )
    .await;

    Ok(SourceSnapshot {
        settings_dir: source_settings_dir.to_path_buf(),
        content_dir,
        format,
        settings_domains,
        proxy_mode,
        proxy_url,
        proxy_username,
        proxy_password,
        curseforge_api_key,
        ai,
        translation,
        java,
        instance_groups,
        favorite_groups,
        favorites,
        skins_media,
        sqlite_skins,
        sqlite_offline_skins,
        playtime_rows,
        sync_root_present,
        theme_pack_ids,
        instance_folders,
        server_folders,
        external_minecraft_roots,
        warnings,
    })
}

/// Builds a full [`LegacyMigrationInspection`] from a [`SourceSnapshot`].
///
/// Strictly Keyring-free! Never triggers macOS Keychain or Linux Secret Service prompts.
pub(crate) async fn build_inspection(
    snapshot: &SourceSnapshot,
    target_config_dir: &Path,
) -> LegacyMigrationInspection {
    let mut warnings = snapshot.warnings.clone();
    let source_process_running = is_upstream_process_running();
    if source_process_running {
        warnings.push(MigrationNotice {
            code: MigrationNoticeCode::SourceProcessRunning,
            message: "Upstream Axolotl Launcher appears to be running. Please close it before starting migration to ensure consistent data.".into(),
        });
    }

    // Appearance tone analysis.
    let appearance_map = snapshot.settings_domains.get("appearance");
    let source_accent_color = appearance_map
        .and_then(|m| m.get("accent_color"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let active_theme_pack_id = appearance_map
        .and_then(|m| m.get("theme_source"))
        .and_then(Value::as_str)
        .and_then(|s| s.strip_prefix("pack:"))
        .map(str::to_string);
    let has_custom_theme_colors = appearance_map
        .and_then(|m| m.get("custom_theme_colors"))
        .is_some_and(|v| match v {
            Value::Null => false,
            Value::Object(obj) => !obj.is_empty(),
            Value::String(s) => !s.trim().is_empty(),
            _ => true,
        });
    let is_upstream_default_tone = active_theme_pack_id.is_none()
        && !has_custom_theme_colors
        && source_accent_color
            .as_deref()
            .is_none_or(|c| c.eq_ignore_ascii_case("pink"));

    let custom_bg_path = appearance_map
        .and_then(|m| m.get("custom_background_path"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let custom_background_bytes = match custom_bg_path.as_ref() {
        Some(path) => tokio::fs::metadata(path)
            .await
            .map(|m| m.len())
            .unwrap_or(0),
        None => 0,
    };
    let custom_background_exists = custom_background_bytes > 0;

    let appearance_tone = AppearanceToneInspection {
        is_upstream_default_tone,
        source_accent_color,
        active_theme_pack_id,
        custom_background_exists,
    };

    // AI provider previews (Keyring-free).
    let mut ai_providers = Vec::new();
    if let Some(ai) = &snapshot.ai {
        let mut model_counts: HashMap<&str, usize> = HashMap::new();
        for model in &ai.models {
            *model_counts.entry(model.provider_id.as_str()).or_default() += 1;
        }
        for (provider_id, cfg) in &ai.providers {
            let count =
                model_counts.get(provider_id.as_str()).copied().unwrap_or(0);
            ai_providers.push(classify_provider_preview(
                provider_id,
                cfg,
                count,
            ));
        }
    }

    // DANGER_ZONE settings detection.
    let mut danger_zone_keys = Vec::new();
    for map in snapshot.settings_domains.values() {
        for &key in DANGER_ZONE {
            if let Some(value) = map.get(key) {
                if !is_empty_danger_value(value) {
                    danger_zone_keys.push(DangerZoneEntry {
                        key: key.to_string(),
                        preview: summarize_danger_value(value),
                    });
                }
            }
        }
    }

    // Compute per-domain sizes and counts.
    let theme_bytes =
        dir_size_no_symlinks(&snapshot.settings_dir.join("themes"))
            .await
            .saturating_add(
                dir_size_no_symlinks(
                    &snapshot.settings_dir.join("theme-pack-data"),
                )
                .await,
            );
    let skins_bytes =
        dir_size_no_symlinks(&snapshot.settings_dir.join("data/media/skins"))
            .await
            .saturating_add(
                snapshot
                    .sqlite_skins
                    .iter()
                    .map(|s| s.texture_bytes.len() as u64)
                    .sum::<u64>(),
            );
    let jre_bytes = estimate_internal_jre_bytes(snapshot).await;
    let instances_bytes =
        dir_size_no_symlinks(&snapshot.content_dir.join("profiles")).await;
    let servers_bytes =
        dir_size_no_symlinks(&snapshot.content_dir.join("servers")).await;
    let sync_bytes =
        dir_size_no_symlinks(&snapshot.settings_dir.join("data/sync")).await;

    let mut domains = Vec::new();

    // 1. CoreSettings
    let core_keys: usize = ["download", "game", "network", "privacy"]
        .iter()
        .filter_map(|d| snapshot.settings_domains.get(*d))
        .map(Map::len)
        .sum::<usize>()
        + usize::from(
            snapshot
                .curseforge_api_key
                .as_deref()
                .is_some_and(|k| !k.trim().is_empty()),
        )
        + usize::from(
            snapshot
                .proxy_mode
                .as_deref()
                .is_some_and(|m| m != "system" && !m.is_empty()),
        );
    domains.push(DomainInspection {
        domain: MigrationDomain::CoreSettings,
        available: core_keys > 0,
        item_count: core_keys,
        estimated_bytes: 0,
        default_selected: core_keys > 0,
        detail_counts: BTreeMap::from([("keys".into(), core_keys)]),
    });

    // 2. Appearance
    let appearance_count = appearance_map.map(Map::len).unwrap_or(0);
    domains.push(DomainInspection {
        domain: MigrationDomain::Appearance,
        available: appearance_count > 0,
        item_count: appearance_count,
        estimated_bytes: custom_background_bytes,
        default_selected: appearance_count > 0,
        detail_counts: BTreeMap::from([
            ("keys".into(), appearance_count),
            ("backgrounds".into(), usize::from(custom_background_exists)),
        ]),
    });

    // 3. ThemePacks
    let theme_count = snapshot.theme_pack_ids.len();
    domains.push(DomainInspection {
        domain: MigrationDomain::ThemePacks,
        available: theme_count > 0,
        item_count: theme_count,
        estimated_bytes: theme_bytes,
        default_selected: theme_count > 0,
        detail_counts: BTreeMap::from([("packs".into(), theme_count)]),
    });

    // 4. AiProviders
    let ai_count = ai_providers.len();
    domains.push(DomainInspection {
        domain: MigrationDomain::AiProviders,
        available: ai_count > 0,
        item_count: ai_count,
        estimated_bytes: 0,
        default_selected: ai_count > 0,
        detail_counts: BTreeMap::from([("providers".into(), ai_count)]),
    });

    // 5. Translation
    let has_translation = snapshot.translation.is_some();
    domains.push(DomainInspection {
        domain: MigrationDomain::Translation,
        available: has_translation,
        item_count: usize::from(has_translation),
        estimated_bytes: 0,
        default_selected: has_translation,
        detail_counts: BTreeMap::new(),
    });

    // 6. Skins
    let skin_count = count_skins(snapshot);
    domains.push(DomainInspection {
        domain: MigrationDomain::Skins,
        available: skin_count > 0,
        item_count: skin_count,
        estimated_bytes: skins_bytes,
        default_selected: skin_count > 0,
        detail_counts: BTreeMap::from([("skins".into(), skin_count)]),
    });

    // 7. Favorites
    let fav_count = snapshot.favorites.len();
    let fav_group_count = snapshot
        .favorite_groups
        .as_ref()
        .map(|g| g.groups.len())
        .unwrap_or(0);
    domains.push(DomainInspection {
        domain: MigrationDomain::Favorites,
        available: fav_count > 0 || fav_group_count > 0,
        item_count: fav_count + fav_group_count,
        estimated_bytes: 0,
        default_selected: fav_count > 0 || fav_group_count > 0,
        detail_counts: BTreeMap::from([
            ("favorites".into(), fav_count),
            ("groups".into(), fav_group_count),
        ]),
    });

    // 8. SyncConfig
    domains.push(DomainInspection {
        domain: MigrationDomain::SyncConfig,
        available: snapshot.sync_root_present,
        item_count: usize::from(snapshot.sync_root_present),
        estimated_bytes: sync_bytes,
        default_selected: snapshot.sync_root_present,
        detail_counts: BTreeMap::new(),
    });

    // 9. JavaRuntimes
    let java_count = snapshot
        .java
        .as_ref()
        .map(|j| j.runtimes.len())
        .unwrap_or(0);
    domains.push(DomainInspection {
        domain: MigrationDomain::JavaRuntimes,
        available: java_count > 0,
        item_count: java_count,
        estimated_bytes: jre_bytes,
        default_selected: java_count > 0,
        detail_counts: BTreeMap::from([("runtimes".into(), java_count)]),
    });

    // 10. PlaytimeRecords
    let playtime_count = snapshot.playtime_rows.len();
    domains.push(DomainInspection {
        domain: MigrationDomain::PlaytimeRecords,
        available: playtime_count > 0,
        item_count: playtime_count,
        estimated_bytes: 0,
        default_selected: playtime_count > 0,
        detail_counts: BTreeMap::from([("records".into(), playtime_count)]),
    });

    // 11. Instances
    let inst_count = snapshot.instance_folders.len();
    let inst_group_count = snapshot
        .instance_groups
        .as_ref()
        .map(|g| g.groups.len().saturating_sub(1))
        .unwrap_or(0);
    let ext_roots_count = snapshot.external_minecraft_roots.len();
    domains.push(DomainInspection {
        domain: MigrationDomain::Instances,
        available: inst_count > 0 || ext_roots_count > 0,
        item_count: inst_count + ext_roots_count,
        estimated_bytes: instances_bytes,
        default_selected: inst_count > 0 || ext_roots_count > 0,
        detail_counts: BTreeMap::from([
            ("instances".into(), inst_count),
            ("groups".into(), inst_group_count),
            ("externalRoots".into(), ext_roots_count),
        ]),
    });

    // 12. LocalServers
    let server_count = snapshot.server_folders.len();
    domains.push(DomainInspection {
        domain: MigrationDomain::LocalServers,
        available: server_count > 0,
        item_count: server_count,
        estimated_bytes: servers_bytes,
        default_selected: server_count > 0,
        detail_counts: BTreeMap::from([("servers".into(), server_count)]),
    });

    // 13. BackupSettings
    let has_backup = snapshot
        .settings_domains
        .get("backup")
        .and_then(|m| m.get("backup_repository_path"))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    domains.push(DomainInspection {
        domain: MigrationDomain::BackupSettings,
        available: has_backup,
        item_count: usize::from(has_backup),
        estimated_bytes: 0,
        default_selected: has_backup,
        detail_counts: BTreeMap::new(),
    });

    let estimated_copy_bytes = domains
        .iter()
        .filter(|d| d.default_selected)
        .map(|d| d.estimated_bytes)
        .fold(0u64, u64::saturating_add);

    let target_available_bytes = available_disk_bytes(target_config_dir);

    LegacyMigrationInspection {
        settings_dir: snapshot.settings_dir.to_string_lossy().to_string(),
        content_dir: snapshot.content_dir.to_string_lossy().to_string(),
        format: snapshot.format,
        domains,
        appearance_tone,
        ai_providers,
        danger_zone_keys,
        estimated_copy_bytes,
        target_available_bytes,
        target_config_dir: target_config_dir.to_string_lossy().to_string(),
        source_process_running,
        warnings,
    }
}

fn count_skins(snapshot: &SourceSnapshot) -> usize {
    if let Some(media) = &snapshot.skins_media {
        let saved: usize = media
            .get("saved_skins")
            .and_then(Value::as_object)
            .map(|players| {
                players
                    .values()
                    .filter_map(Value::as_object)
                    .map(Map::len)
                    .sum()
            })
            .unwrap_or(0);
        let offline = media
            .get("offline_skins")
            .and_then(Value::as_object)
            .map(Map::len)
            .unwrap_or(0);
        saved + offline
    } else {
        snapshot.sqlite_skins.len() + snapshot.sqlite_offline_skins.len()
    }
}

async fn estimate_internal_jre_bytes(snapshot: &SourceSnapshot) -> u64 {
    let java_versions_dir =
        snapshot.content_dir.join("meta").join("java_versions");
    dir_size_no_symlinks(&java_versions_dir).await
}

fn is_empty_danger_value(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(arr) => arr.is_empty(),
        Value::Object(obj) => obj.values().all(is_empty_danger_value),
        _ => false,
    }
}

fn summarize_danger_value(value: &Value) -> String {
    let raw = match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    const MAX_LEN: usize = 96;
    if raw.chars().count() > MAX_LEN {
        let prefix: String = raw.chars().take(MAX_LEN).collect();
        format!("{prefix}…")
    } else {
        raw
    }
}

async fn open_copied_sqlite_readonly(
    source_db: &Path,
    temp_root: &Path,
    label: &str,
    warnings: &mut Vec<MigrationNotice>,
) -> Option<SqlitePool> {
    let dest = temp_root.join(format!("{label}.db"));
    if let Err(error) = tokio::fs::copy(source_db, &dest).await {
        warnings.push(MigrationNotice {
            code: MigrationNoticeCode::PartialFileAccessDenied,
            message: format!(
                "Could not copy source database {} for read-only inspection: {error}",
                source_db.display()
            ),
        });
        return None;
    }
    for suffix in ["-wal", "-shm"] {
        let sidecar =
            PathBuf::from(format!("{}{}", source_db.display(), suffix));
        if tokio::fs::try_exists(&sidecar).await.unwrap_or(false) {
            let dest_sidecar =
                PathBuf::from(format!("{}{}", dest.display(), suffix));
            let _ = tokio::fs::copy(&sidecar, &dest_sidecar).await;
        }
    }

    let options = SqliteConnectOptions::new()
        .filename(&dest)
        .read_only(true)
        .create_if_missing(false);
    let pool = match SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
    {
        Ok(pool) => pool,
        Err(error) => {
            warnings.push(classify_sqlite_error(source_db, &error));
            return None;
        }
    };

    // Quick integrity probe so corrupt snapshots from active upstream writes
    // are caught immediately with a friendly notice.
    if let Err(error) = sqlx::query("SELECT name FROM sqlite_master LIMIT 1")
        .fetch_optional(&pool)
        .await
    {
        warnings.push(classify_sqlite_error(source_db, &error));
        pool.close().await;
        return None;
    }

    Some(pool)
}

fn classify_sqlite_error(path: &Path, error: &sqlx::Error) -> MigrationNotice {
    let text = error.to_string().to_ascii_lowercase();
    if text.contains("corrupt")
        || text.contains("malformed")
        || text.contains("not a database")
        || text.contains("busy")
        || text.contains("locked")
        || text.contains("code: 11")
        || text.contains("code: 26")
        || text.contains("code: 5")
    {
        MigrationNotice {
            code: MigrationNoticeCode::SourceDatabaseInUseOrCorrupt,
            message: format!(
                "Failed to read a consistent snapshot of {}. Please fully close the upstream Axolotl Launcher and try again.",
                path.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "database".into())
            ),
        }
    } else {
        MigrationNotice {
            code: MigrationNoticeCode::PartialFileAccessDenied,
            message: format!("Could not open {}: {error}", path.display()),
        }
    }
}

async fn read_bounded_json_value(path: &Path) -> Option<Value> {
    let meta = tokio::fs::metadata(path).await.ok()?;
    if !meta.is_file() || meta.len() > MAX_SOURCE_JSON_BYTES {
        return None;
    }
    let bytes = tokio::fs::read(path).await.ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Reads an envelope-formatted Axolotl JSON document (`{ "data": { ... } }`)
/// or plain JSON object, returning its inner map.
async fn read_document_data_map(path: &Path) -> Option<Map<String, Value>> {
    let value = read_bounded_json_value(path).await?;
    let obj = value.as_object()?;
    if let Some(data) = obj.get("data").and_then(Value::as_object) {
        Some(data.clone())
    } else {
        Some(obj.clone())
    }
}

async fn read_typed_document<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> Option<T> {
    let value = read_bounded_json_value(path).await?;
    if let Some(data) = value.get("data") {
        serde_json::from_value(data.clone()).ok()
    } else {
        serde_json::from_value(value).ok()
    }
}

async fn read_plain_json<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> Option<T> {
    let value = read_bounded_json_value(path).await?;
    serde_json::from_value(value).ok()
}

async fn read_sqlite_single_string(
    pool: &SqlitePool,
    query: &'static str,
) -> Option<String> {
    sqlx::query_scalar::<_, Option<String>>(query)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

async fn backfill_settings_domains_from_sqlite(
    pool: &SqlitePool,
    domains: &mut BTreeMap<String, Map<String, Value>>,
) {
    let Ok(Some(row)) = sqlx::query("SELECT * FROM settings WHERE id = 0")
        .fetch_optional(pool)
        .await
    else {
        return;
    };

    let mut appearance = Map::new();
    for col in [
        "theme",
        "accent_color",
        "locale",
        "default_page",
        "custom_background_path",
        "ui_font",
        "mono_font",
    ] {
        if let Ok(Some(val)) = row.try_get::<Option<String>, _>(col) {
            appearance.insert(col.into(), Value::String(val));
        }
    }
    if let Ok(val) = row.try_get::<i64, _>("custom_background_blur") {
        appearance.insert("custom_background_blur".into(), val.into());
    }
    if let Ok(val) = row.try_get::<i64, _>("custom_background_opacity") {
        appearance.insert("custom_background_opacity".into(), val.into());
    }
    if !appearance.is_empty() {
        domains.entry("appearance".into()).or_insert(appearance);
    }

    let mut download = Map::new();
    for col in ["max_concurrent_downloads", "max_concurrent_writes"] {
        if let Ok(val) = row.try_get::<i64, _>(col) {
            download.insert(col.into(), val.into());
        }
    }
    for col in [
        "modrinth_source",
        "curseforge_source",
        "minecraft_file_source",
        "minecraft_metadata_source",
        "jdk_download_source",
    ] {
        if let Ok(Some(val)) = row.try_get::<Option<String>, _>(col) {
            download.insert(col.into(), Value::String(val));
        }
    }
    if !download.is_empty() {
        domains.entry("download".into()).or_insert(download);
    }

    let mut game = Map::new();
    if let Ok(val) = row.try_get::<i64, _>("max_memory") {
        game.insert("memory".into(), serde_json::json!({ "maximum": val }));
    }
    if let Ok(Some(val)) = row.try_get::<Option<String>, _>("extra_launch_args")
    {
        if let Ok(parsed) = serde_json::from_str::<Value>(&val) {
            game.insert("extra_launch_args".into(), parsed);
        }
    }
    if let Ok(Some(val)) = row.try_get::<Option<String>, _>("custom_env_vars") {
        if let Ok(parsed) = serde_json::from_str::<Value>(&val) {
            game.insert("custom_env_vars".into(), parsed);
        }
    }
    if !game.is_empty() {
        domains.entry("game".into()).or_insert(game);
    }

    if let Ok(Some(val)) =
        row.try_get::<Option<String>, _>("backup_repository_path")
    {
        if !val.trim().is_empty() {
            let mut backup = Map::new();
            backup.insert("backup_repository_path".into(), Value::String(val));
            domains.entry("backup".into()).or_insert(backup);
        }
    }
}

async fn read_ai_from_sqlite(pool: &SqlitePool) -> Option<AiDocument> {
    let enabled = sqlx::query_scalar::<_, i64>(
        "SELECT enabled FROM ai_settings WHERE id = 0",
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .map(|v| v != 0)
    .unwrap_or(true);

    let rows = sqlx::query(
        "SELECT provider_id, custom_name, protocol, enabled, endpoint, settings FROM ai_provider_configs",
    )
    .fetch_all(pool)
    .await
    .ok()?;

    let mut providers = BTreeMap::new();
    for row in rows {
        let Ok(provider_id) = row.try_get::<String, _>("provider_id") else {
            continue;
        };
        let custom_name = row
            .try_get::<Option<String>, _>("custom_name")
            .ok()
            .flatten();
        let protocol = row
            .try_get::<String, _>("protocol")
            .unwrap_or_else(|_| "openai".to_string());
        let provider_enabled = row
            .try_get::<i64, _>("enabled")
            .map(|v| v != 0)
            .unwrap_or(false);
        let endpoint = row.try_get::<String, _>("endpoint").unwrap_or_default();
        let settings_raw =
            row.try_get::<String, _>("settings").unwrap_or_default();
        let settings = serde_json::from_str(&settings_raw).unwrap_or_default();
        providers.insert(
            provider_id,
            ProviderConfig {
                custom_name,
                protocol,
                enabled: provider_enabled,
                endpoint,
                settings,
            },
        );
    }

    let model_rows = sqlx::query(
        "SELECT provider_id, model_id, display_name, enabled, source FROM ai_provider_models",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let mut models = Vec::new();
    for row in model_rows {
        if let (Ok(provider_id), Ok(model_id)) = (
            row.try_get::<String, _>("provider_id"),
            row.try_get::<String, _>("model_id"),
        ) {
            models.push(ProviderModel {
                provider_id,
                model_id,
                display_name: row
                    .try_get::<String, _>("display_name")
                    .unwrap_or_default(),
                enabled: row
                    .try_get::<i64, _>("enabled")
                    .map(|v| v != 0)
                    .unwrap_or(true),
                source: row
                    .try_get::<String, _>("source")
                    .unwrap_or_else(|_| "custom".to_string()),
            });
        }
    }

    if providers.is_empty() && models.is_empty() {
        return None;
    }

    Some(AiDocument {
        enabled,
        legacy_openai_credential_cleanup: false,
        providers,
        models,
    })
}

async fn read_translation_from_sqlite(
    pool: &SqlitePool,
) -> Option<TranslationDocument> {
    let row = sqlx::query(
        "SELECT translation_provider, translation_target_language, translation_mode, \
         translation_auto_translate, translation_style, translation_ai_provider_id, \
         translation_ai_model_id, translation_ai_system_prompt, \
         translation_deepl_api_endpoint, translation_deepl_api_key \
         FROM settings WHERE id = 0",
    )
    .fetch_optional(pool)
    .await
    .ok()??;

    Some(TranslationDocument {
        provider: row
            .try_get::<String, _>("translation_provider")
            .unwrap_or_else(|_| "bili-index-translate".into()),
        target_language: row
            .try_get::<String, _>("translation_target_language")
            .unwrap_or_default(),
        mode: row
            .try_get::<String, _>("translation_mode")
            .unwrap_or_else(|_| "bilingual".into()),
        auto_translate: row
            .try_get::<i64, _>("translation_auto_translate")
            .map(|v| v != 0)
            .unwrap_or(false),
        style: row
            .try_get::<String, _>("translation_style")
            .unwrap_or_else(|_| "weakened".into()),
        ai_provider_id: row
            .try_get::<String, _>("translation_ai_provider_id")
            .unwrap_or_default(),
        ai_model_id: row
            .try_get::<String, _>("translation_ai_model_id")
            .unwrap_or_default(),
        ai_system_prompt: row
            .try_get::<String, _>("translation_ai_system_prompt")
            .unwrap_or_default(),
        deepl_api_endpoint: row
            .try_get::<String, _>("translation_deepl_api_endpoint")
            .unwrap_or_else(|_| {
                "https://api-free.deepl.com/v2/translate".into()
            }),
        deepl_api_key: row
            .try_get::<Option<String>, _>("translation_deepl_api_key")
            .ok()
            .flatten(),
    })
}

async fn read_java_from_sqlite(pool: &SqlitePool) -> Option<JavaDocument> {
    let rows = sqlx::query(
        "SELECT major_version, full_version, architecture, path FROM java_versions",
    )
    .fetch_all(pool)
    .await
    .ok()?;

    let mut runtimes = Vec::new();
    for row in rows {
        if let (Ok(major), Ok(path)) = (
            row.try_get::<i64, _>("major_version"),
            row.try_get::<String, _>("path"),
        ) {
            if major > 0 && !path.trim().is_empty() {
                runtimes.push(JavaRuntime {
                    path,
                    major_version: major as u32,
                    full_version: row
                        .try_get::<String, _>("full_version")
                        .unwrap_or_default(),
                    architecture: row
                        .try_get::<String, _>("architecture")
                        .unwrap_or_default(),
                    distribution: None,
                });
            }
        }
    }

    let default_rows =
        sqlx::query("SELECT major_version, path FROM java_default_versions")
            .fetch_all(pool)
            .await
            .unwrap_or_default();

    let mut defaults = Vec::new();
    for row in default_rows {
        if let (Ok(major), Ok(path)) = (
            row.try_get::<i64, _>("major_version"),
            row.try_get::<String, _>("path"),
        ) {
            if major > 0 && !path.trim().is_empty() {
                defaults.push(JavaDefault {
                    major_version: major as u32,
                    path,
                });
            }
        }
    }

    if runtimes.is_empty() && defaults.is_empty() {
        return None;
    }

    Some(JavaDocument {
        runtimes,
        defaults,
        external_approvals: Vec::<ExternalJavaApproval>::new(),
    })
}

async fn read_favorites_from_document(
    source_settings_dir: &Path,
) -> Vec<Favorite> {
    let path = source_settings_dir
        .join("data")
        .join("user_state")
        .join("resource_favorites.json");
    let Some(data) = read_document_data_map(&path).await else {
        return Vec::new();
    };
    data.get("entries")
        .and_then(Value::as_object)
        .map(|entries| {
            entries
                .values()
                .filter_map(|v| {
                    serde_json::from_value::<Favorite>(v.clone()).ok()
                })
                .collect()
        })
        .unwrap_or_default()
}

async fn read_favorites_from_sqlite(pool: &SqlitePool) -> Vec<Favorite> {
    let Ok(rows) = sqlx::query(
        "SELECT source, project_id, content_type, saved_at FROM resource_favorites",
    )
    .fetch_all(pool)
    .await
    else {
        return Vec::new();
    };
    rows.into_iter()
        .filter_map(|row| {
            Some(Favorite {
                source: row.try_get("source").ok()?,
                project_id: row.try_get("project_id").ok()?,
                content_type: row.try_get("content_type").ok()?,
                saved_at: row.try_get("saved_at").ok().unwrap_or(0),
            })
        })
        .collect()
}

async fn read_skins_from_sqlite(
    pool: &SqlitePool,
) -> (Vec<LegacySqliteSkin>, Vec<LegacySqliteOfflineSkin>) {
    let mut skins = Vec::new();
    if let Ok(rows) = sqlx::query(
        "SELECT s.player_uuid, s.texture_key, s.variant, s.cape_id, s.display_order, t.texture \
         FROM custom_minecraft_skins s \
         JOIN custom_minecraft_skin_textures t ON s.texture_key = t.texture_key",
    )
    .fetch_all(pool)
    .await
    {
        for row in rows {
            if let (Ok(player_uuid), Ok(texture_key), Ok(variant), Ok(texture_bytes)) = (
                row.try_get::<String, _>("player_uuid"),
                row.try_get::<String, _>("texture_key"),
                row.try_get::<String, _>("variant"),
                row.try_get::<Vec<u8>, _>("texture"),
            ) {
                skins.push(LegacySqliteSkin {
                    player_uuid,
                    texture_key,
                    variant,
                    cape_id: row.try_get::<Option<String>, _>("cape_id").ok().flatten(),
                    display_order: row.try_get::<i64, _>("display_order").unwrap_or(0),
                    texture_bytes,
                });
            }
        }
    }

    let mut offline = Vec::new();
    if let Ok(rows) = sqlx::query(
        "SELECT player_uuid, texture_key, variant FROM offline_minecraft_skins",
    )
    .fetch_all(pool)
    .await
    {
        for row in rows {
            if let (Ok(player_uuid), Ok(texture_key), Ok(variant)) = (
                row.try_get::<String, _>("player_uuid"),
                row.try_get::<String, _>("texture_key"),
                row.try_get::<String, _>("variant"),
            ) {
                offline.push(LegacySqliteOfflineSkin {
                    player_uuid,
                    texture_key,
                    variant,
                });
            }
        }
    }

    (skins, offline)
}

async fn read_playtime_from_sqlite(
    pool: &SqlitePool,
) -> Vec<LegacyPlaytimeRow> {
    let Ok(rows) = sqlx::query(
        "SELECT played_on, instance_id, instance_name, played_seconds, session_count \
         FROM instance_daily_playtime",
    )
    .fetch_all(pool)
    .await
    else {
        return Vec::new();
    };
    rows.into_iter()
        .filter_map(|row| {
            Some(LegacyPlaytimeRow {
                played_on: row.try_get("played_on").ok()?,
                instance_id: row.try_get("instance_id").ok()?,
                instance_name: row.try_get("instance_name").unwrap_or_default(),
                played_seconds: row.try_get("played_seconds").unwrap_or(0),
                session_count: row.try_get("session_count").unwrap_or(0),
            })
        })
        .collect()
}

async fn read_external_minecraft_roots(
    source_settings_dir: &Path,
    pool: Option<&SqlitePool>,
) -> Vec<String> {
    // Check standalone JSON or SQLite if present.
    let json_path = source_settings_dir
        .join("data")
        .join("settings")
        .join("external_minecraft_roots.json");
    if let Some(val) = read_bounded_json_value(&json_path).await {
        if let Some(arr) = val.as_array() {
            return arr
                .iter()
                .filter_map(|item| {
                    item.as_str()
                        .or_else(|| item.get("path").and_then(Value::as_str))
                        .map(str::to_string)
                })
                .collect();
        }
    }
    if let Some(pool) = pool {
        if let Ok(rows) = sqlx::query_scalar::<_, String>(
            "SELECT path FROM external_minecraft_roots",
        )
        .fetch_all(pool)
        .await
        {
            return rows;
        }
    }
    Vec::new()
}

async fn list_direct_subdirs(root: &Path) -> Vec<PathBuf> {
    let Ok(mut entries) = tokio::fs::read_dir(root).await else {
        return Vec::new();
    };
    let mut result = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if let Ok(meta) = tokio::fs::symlink_metadata(&path).await {
            if meta.is_dir() && !meta.file_type().is_symlink() {
                result.push(path);
            }
        }
    }
    result.sort();
    result
}

async fn list_subdirs_with_file(
    root: &Path,
    marker_file: &str,
) -> Vec<PathBuf> {
    let subdirs = list_direct_subdirs(root).await;
    let mut matched = Vec::new();
    for dir in subdirs {
        if tokio::fs::try_exists(dir.join(marker_file))
            .await
            .unwrap_or(false)
        {
            matched.push(dir);
        }
    }
    matched
}

/// Computes total file bytes under `root`, ignoring symlinks to prevent loops
/// or escaping outside the source directory.
pub(crate) async fn dir_size_no_symlinks(root: &Path) -> u64 {
    if !tokio::fs::try_exists(root).await.unwrap_or(false) {
        return 0;
    }
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
            continue;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            let Ok(meta) = tokio::fs::symlink_metadata(&path).await else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}
