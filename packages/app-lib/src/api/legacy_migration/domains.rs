// SPDX-FileCopyrightText: 2026 AxLegacy Community
// SPDX-License-Identifier: GPL-3.0-only

//! Dependency-ordered execution engine for migrating data domains from an
//! upstream Axolotl Launcher v1 directory into Axolotl Legacy.
//!
//! Uses `tokio::fs` exclusively (no `std::fs`, no bare `tokio::spawn`) so it
//! stays compliant with the repository scheduler gates.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use serde_json::Value;
use uuid::Uuid;

use super::ai_fallback::{
    build_converted_provider_config, classify_provider_preview,
    copy_api_key_from_upstream, resolve_converted_target_id,
};
use super::reader::SourceSnapshot;
use super::types::{
    AccentToneChoice, AiMigrationAction, ConflictPolicy,
    ConvertedAiProviderOutcome, DomainOutcome, DomainOutcomeStatus,
    LegacyMigrationProgressEvent, LegacyMigrationRequest, MigrationDomain,
};
use crate::api::pack::import::ImportLauncherType;
use crate::api::servers::manifest::ServerManifest;
use crate::api::theme_pack::{self, ThemePackManifest, ThemePackStorage};
use crate::state::AccentColor;
use crate::state::documents::Documents;
use crate::state::documents::ai as ai_doc;
use crate::state::documents::java::{self as java_doc, JavaRuntime};
use crate::state::documents::settings::DANGER_ZONE;
use crate::state::documents::translation as translation_doc;
use crate::state::media::Media;
use crate::state::minecraft_skins::CustomMinecraftSkinInsertPosition;
use crate::state::store::records_db;
use crate::state::user_state::favorites as favorites_store;
use crate::state::{
    MinecraftSkinVariant, Settings, State, curseforge_settings,
    favorite_groups, instance_groups, proxy_settings,
};
use crate::util::proxy::{ProxyConfig, ProxyMode};
use crate::{ErrorKind, Result};

/// Tracks path prefix remappings created during migration (copied internal JREs,
/// copied custom backgrounds) so downstream domains (`JavaRuntimes`, `Instances`,
/// `LocalServers`) rewrite old absolute paths pointing inside the upstream data directory.
#[derive(Debug, Default, Clone)]
pub(crate) struct PathRemapper {
    mappings: Vec<(PathBuf, PathBuf)>,
}

impl PathRemapper {
    pub(crate) fn add(&mut self, old_prefix: PathBuf, new_prefix: PathBuf) {
        if old_prefix != new_prefix {
            self.mappings.push((old_prefix, new_prefix));
            // Longest prefixes match first.
            self.mappings.sort_by(|a, b| {
                b.0.as_os_str().len().cmp(&a.0.as_os_str().len())
            });
        }
    }

    pub(crate) fn remap_str(&self, raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let norm_raw = normalize_path_key(Path::new(trimmed));
        for (old, new) in &self.mappings {
            let norm_old = normalize_path_key(old);
            if norm_raw == norm_old {
                return Some(new.to_string_lossy().to_string());
            }
            if let Some(rest) = norm_raw.strip_prefix(&norm_old) {
                if let Some(rel) = rest.strip_prefix('/') {
                    let mut out = new.clone();
                    for seg in rel.split('/').filter(|s| !s.is_empty()) {
                        out.push(seg);
                    }
                    return Some(out.to_string_lossy().to_string());
                }
            }
        }
        None
    }
}

fn normalize_path_key(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    #[cfg(target_os = "windows")]
    let text = text.to_ascii_lowercase();
    text.trim_end_matches('/').to_string()
}

fn is_path_inside(child: &Path, parent: &Path) -> bool {
    let nc = normalize_path_key(child);
    let np = normalize_path_key(parent);
    nc == np || nc.strip_prefix(&np).is_some_and(|r| r.starts_with('/'))
}

pub(crate) struct MigrationExecutionContext {
    pub path_remapper: PathRemapper,
    pub ai_provider_remap: HashMap<String, String>,
    pub converted_ai_providers: Vec<ConvertedAiProviderOutcome>,
    pub follow_up_notices: Vec<String>,
    pub is_upstream_default_tone: bool,
}

impl MigrationExecutionContext {
    pub(crate) fn new(is_upstream_default_tone: bool) -> Self {
        Self {
            path_remapper: PathRemapper::default(),
            ai_provider_remap: HashMap::new(),
            converted_ai_providers: Vec::new(),
            follow_up_notices: Vec::new(),
            is_upstream_default_tone,
        }
    }
}

pub(crate) async fn execute_domain<F>(
    state: &State,
    snapshot: &SourceSnapshot,
    request: &LegacyMigrationRequest,
    domain: MigrationDomain,
    ctx: &mut MigrationExecutionContext,
    completed: usize,
    total: usize,
    emit_progress: &mut F,
) -> DomainOutcome
where
    F: FnMut(LegacyMigrationProgressEvent),
{
    emit_progress(LegacyMigrationProgressEvent {
        current_domain: domain,
        completed_domains: completed,
        total_domains: total,
        domain_fraction: 0.0,
        message_key: format!("legacy_migration.domain.{domain:?}"),
    });

    let outcome = match domain {
        MigrationDomain::CoreSettings => {
            migrate_core_settings(state, snapshot, request).await
        }
        MigrationDomain::ThemePacks => {
            migrate_theme_packs(state, snapshot, request).await
        }
        MigrationDomain::Appearance => {
            migrate_appearance(state, snapshot, request, ctx).await
        }
        MigrationDomain::AiProviders => {
            migrate_ai_providers(state, snapshot, request, ctx).await
        }
        MigrationDomain::Translation => {
            migrate_translation(state, snapshot, ctx).await
        }
        MigrationDomain::Skins => migrate_skins(state, snapshot).await,
        MigrationDomain::Favorites => {
            migrate_favorites(state, snapshot, request).await
        }
        MigrationDomain::JavaRuntimes => {
            migrate_java_runtimes(state, snapshot, ctx).await
        }
        MigrationDomain::Instances => {
            migrate_instances(state, snapshot, request, ctx).await
        }
        MigrationDomain::SyncConfig => {
            migrate_sync_config(state, snapshot, request).await
        }
        MigrationDomain::PlaytimeRecords => {
            migrate_playtime_records(state, snapshot, request).await
        }
        MigrationDomain::LocalServers => {
            migrate_local_servers(state, snapshot, request, ctx).await
        }
        MigrationDomain::BackupSettings => {
            migrate_backup_settings(state, snapshot).await
        }
    };

    emit_progress(LegacyMigrationProgressEvent {
        current_domain: domain,
        completed_domains: completed + 1,
        total_domains: total,
        domain_fraction: 1.0,
        message_key: format!("legacy_migration.domain.{domain:?}"),
    });

    match outcome {
        Ok(res) => res,
        Err(error) => DomainOutcome {
            domain,
            status: DomainOutcomeStatus::Failed,
            imported_count: 0,
            skipped_count: 0,
            warnings: Vec::new(),
            error: Some(error.to_string()),
        },
    }
}

async fn migrate_core_settings(
    state: &State,
    snapshot: &SourceSnapshot,
    request: &LegacyMigrationRequest,
) -> Result<DomainOutcome> {
    let settings = Settings::get(&state.data).await?;
    let mut current_val = serde_json::to_value(&settings)?;
    let Some(target_obj) = current_val.as_object_mut() else {
        return Err(ErrorKind::OtherError(
            "Settings did not serialize to an object".into(),
        )
        .into());
    };

    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut warnings = Vec::new();
    let danger_set: HashSet<&str> = DANGER_ZONE.iter().copied().collect();

    for domain_name in ["download", "game", "network", "privacy"] {
        let Some(src_map) = snapshot.settings_domains.get(domain_name) else {
            continue;
        };
        for (key, value) in src_map {
            if matches!(
                key.as_str(),
                "telemetry"
                    | "telemetry_consent_version"
                    | "custom_dir"
                    | "prev_custom_dir"
            ) {
                skipped += 1;
                continue;
            }
            if danger_set.contains(key.as_str())
                && !request.include_danger_zone_settings
            {
                skipped += 1;
                continue;
            }
            if target_obj.contains_key(key) {
                target_obj.insert(key.clone(), value.clone());
                imported += 1;
            } else {
                skipped += 1;
            }
        }
    }

    if imported > 0 {
        match serde_json::from_value::<Settings>(current_val) {
            Ok(updated) => {
                updated.update(&state.data).await?;
            }
            Err(error) => {
                warnings.push(format!(
                    "Some core settings could not be deserialized cleanly and were skipped: {error}"
                ));
            }
        }
    }

    // Proxy settings
    if let Some(mode_str) = snapshot.proxy_mode.as_deref() {
        let mode = ProxyMode::from_string(mode_str);
        let config = ProxyConfig {
            mode,
            url: snapshot.proxy_url.clone().unwrap_or_default(),
            username: snapshot.proxy_username.clone().unwrap_or_default(),
            password: snapshot.proxy_password.clone().unwrap_or_default(),
        };
        if config.validate().is_ok() {
            proxy_settings::set(&state.pool, &config).await?;
            imported += 1;
        }
    }

    // CurseForge API key override
    if let Some(key) = snapshot
        .curseforge_api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        curseforge_settings::set(&state.pool, Some(key)).await?;
        imported += 1;
    }

    Ok(DomainOutcome {
        domain: MigrationDomain::CoreSettings,
        status: if imported > 0 {
            DomainOutcomeStatus::Succeeded
        } else {
            DomainOutcomeStatus::Skipped
        },
        imported_count: imported,
        skipped_count: skipped,
        warnings,
        error: None,
    })
}

async fn migrate_theme_packs(
    state: &State,
    snapshot: &SourceSnapshot,
    request: &LegacyMigrationRequest,
) -> Result<DomainOutcome> {
    if snapshot.theme_pack_ids.is_empty() {
        return Ok(DomainOutcome {
            domain: MigrationDomain::ThemePacks,
            status: DomainOutcomeStatus::Skipped,
            imported_count: 0,
            skipped_count: 0,
            warnings: Vec::new(),
            error: None,
        });
    }

    let source_storage = ThemePackStorage::new(&snapshot.settings_dir);
    let target_storage = ThemePackStorage::new(&state.directories.settings_dir);
    tokio::fs::create_dir_all(target_storage.themes_dir()).await?;
    tokio::fs::create_dir_all(target_storage.data_dir()).await?;

    let launcher_ver = theme_pack::launcher_version();
    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut warnings = Vec::new();

    for pack_id in &snapshot.theme_pack_ids {
        let Ok(src_pack_dir) = source_storage.pack_dir(pack_id) else {
            skipped += 1;
            warnings.push(format!("Skipped invalid theme pack ID: {pack_id}"));
            continue;
        };
        let Ok(dst_pack_dir) = target_storage.pack_dir(pack_id) else {
            skipped += 1;
            continue;
        };

        // Validate manifest & launcher version compatibility before copying.
        match ThemePackManifest::load(&src_pack_dir) {
            Ok(manifest) if manifest.supports_launcher(&launcher_ver) => {}
            Ok(manifest) => {
                skipped += 1;
                warnings.push(format!(
                    "Theme pack '{pack_id}' requires Axolotl {} which is incompatible",
                    manifest.engines.axolotl
                ));
                continue;
            }
            Err(error) => {
                skipped += 1;
                warnings.push(format!(
                    "Skipped invalid theme pack '{pack_id}': {error}"
                ));
                continue;
            }
        }

        if tokio::fs::try_exists(&dst_pack_dir).await.unwrap_or(false) {
            match request.conflict_policy {
                ConflictPolicy::MergeKeepExisting => {
                    skipped += 1;
                    continue;
                }
                ConflictPolicy::Overwrite => {
                    tokio::fs::remove_dir_all(&dst_pack_dir).await?;
                }
            }
        }

        copy_dir_no_symlinks(&src_pack_dir, &dst_pack_dir).await?;

        // Copy theme-pack-data/<id> if present.
        if let (Ok(src_data), Ok(dst_data)) = (
            source_storage.pack_data_dir(pack_id),
            target_storage.pack_data_dir(pack_id),
        ) {
            if tokio::fs::try_exists(&src_data).await.unwrap_or(false) {
                if request.conflict_policy == ConflictPolicy::Overwrite
                    && tokio::fs::try_exists(&dst_data).await.unwrap_or(false)
                {
                    let _ = tokio::fs::remove_dir_all(&dst_data).await;
                }
                if !tokio::fs::try_exists(&dst_data).await.unwrap_or(false) {
                    let _ = copy_dir_no_symlinks(&src_data, &dst_data).await;
                }
            }
        }

        imported += 1;
    }

    Ok(DomainOutcome {
        domain: MigrationDomain::ThemePacks,
        status: if imported > 0 && warnings.is_empty() {
            DomainOutcomeStatus::Succeeded
        } else if imported > 0 {
            DomainOutcomeStatus::Partial
        } else {
            DomainOutcomeStatus::Skipped
        },
        imported_count: imported,
        skipped_count: skipped,
        warnings,
        error: None,
    })
}

async fn migrate_appearance(
    state: &State,
    snapshot: &SourceSnapshot,
    request: &LegacyMigrationRequest,
    ctx: &mut MigrationExecutionContext,
) -> Result<DomainOutcome> {
    let Some(src_map) = snapshot.settings_domains.get("appearance") else {
        return Ok(DomainOutcome {
            domain: MigrationDomain::Appearance,
            status: DomainOutcomeStatus::Skipped,
            imported_count: 0,
            skipped_count: 0,
            warnings: Vec::new(),
            error: None,
        });
    };

    let settings = Settings::get(&state.data).await?;
    let mut current_val = serde_json::to_value(&settings)?;
    let Some(target_obj) = current_val.as_object_mut() else {
        return Err(ErrorKind::OtherError(
            "Settings did not serialize to an object".into(),
        )
        .into());
    };

    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut warnings = Vec::new();

    for (key, value) in src_map {
        if key == "accent_color" {
            // Handled explicitly below based on upstream default tone policy.
            continue;
        }
        if key == "custom_background_path" {
            if let Some(raw_path) =
                value.as_str().map(str::trim).filter(|s| !s.is_empty())
            {
                let src_bg = PathBuf::from(raw_path);
                if tokio::fs::try_exists(&src_bg).await.unwrap_or(false) {
                    let bg_dir =
                        state.directories.settings_dir.join("backgrounds");
                    tokio::fs::create_dir_all(&bg_dir).await?;
                    let file_name = src_bg
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "migrated-background.png".into());
                    let dst_bg = bg_dir.join(&file_name);
                    match tokio::fs::copy(&src_bg, &dst_bg).await {
                        Ok(_) => {
                            ctx.path_remapper
                                .add(src_bg.clone(), dst_bg.clone());
                            target_obj.insert(
                                key.clone(),
                                Value::String(
                                    dst_bg.to_string_lossy().to_string(),
                                ),
                            );
                            imported += 1;
                        }
                        Err(error) => {
                            warnings.push(format!(
                                "Failed to copy custom background {}: {error}",
                                src_bg.display()
                            ));
                        }
                    }
                } else {
                    warnings.push(format!(
                        "Custom background file no longer exists: {}",
                        src_bg.display()
                    ));
                }
            }
            continue;
        }
        if target_obj.contains_key(key) {
            target_obj.insert(key.clone(), value.clone());
            imported += 1;
        } else {
            skipped += 1;
        }
    }

    // Apply accent_color according to default-tone user preference.
    let final_accent = if ctx.is_upstream_default_tone {
        match request.accent_tone_choice {
            AccentToneChoice::UseLegacyDefault => AccentColor::Gold,
            AccentToneChoice::KeepSourceTone => src_map
                .get("accent_color")
                .and_then(Value::as_str)
                .map(AccentColor::from_string)
                .unwrap_or(AccentColor::Pink),
        }
    } else {
        src_map
            .get("accent_color")
            .and_then(Value::as_str)
            .map(AccentColor::from_string)
            .unwrap_or(AccentColor::Gold)
    };
    target_obj.insert(
        "accent_color".into(),
        Value::String(final_accent.as_str().to_string()),
    );
    imported += 1;

    let updated: Settings = serde_json::from_value(current_val)?;
    updated.update(&state.data).await?;

    Ok(DomainOutcome {
        domain: MigrationDomain::Appearance,
        status: if warnings.is_empty() {
            DomainOutcomeStatus::Succeeded
        } else {
            DomainOutcomeStatus::Partial
        },
        imported_count: imported,
        skipped_count: skipped,
        warnings,
        error: None,
    })
}

async fn migrate_ai_providers(
    state: &State,
    snapshot: &SourceSnapshot,
    request: &LegacyMigrationRequest,
    ctx: &mut MigrationExecutionContext,
) -> Result<DomainOutcome> {
    let Some(source_ai) = &snapshot.ai else {
        return Ok(DomainOutcome {
            domain: MigrationDomain::AiProviders,
            status: DomainOutcomeStatus::Skipped,
            imported_count: 0,
            skipped_count: 0,
            warnings: Vec::new(),
            error: None,
        });
    };

    let documents = Documents::new(state);
    let mut target_ai = ai_doc::read(&documents).await?;
    ai_doc::set_enabled(&documents, source_ai.enabled).await?;

    let mut model_counts: HashMap<&str, usize> = HashMap::new();
    for model in &source_ai.models {
        *model_counts.entry(model.provider_id.as_str()).or_default() += 1;
    }

    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut warnings = Vec::new();

    for (source_id, source_cfg) in &source_ai.providers {
        let model_count =
            model_counts.get(source_id.as_str()).copied().unwrap_or(0);
        let preview =
            classify_provider_preview(source_id, source_cfg, model_count);

        match preview.action {
            AiMigrationAction::SkipUnsupportedAuth => {
                skipped += 1;
                let msg = format!(
                    "AI provider '{}' uses OAuth/unsupported auth and was skipped; please sign in again in Settings -> AI.",
                    preview.display_name
                );
                warnings.push(msg.clone());
                ctx.follow_up_notices.push(msg);
            }
            AiMigrationAction::DirectBuiltin
            | AiMigrationAction::DirectCustom => {
                let target_id = if source_id == "custom" {
                    resolve_converted_target_id("custom", &target_ai.providers)
                } else {
                    source_id.clone()
                };

                if request.conflict_policy == ConflictPolicy::MergeKeepExisting
                    && target_ai.providers.contains_key(&target_id)
                {
                    skipped += 1;
                    continue;
                }

                ai_doc::upsert_provider(
                    &documents,
                    target_id.clone(),
                    source_cfg.clone(),
                )
                .await?;
                target_ai
                    .providers
                    .insert(target_id.clone(), source_cfg.clone());

                for model in source_ai
                    .models
                    .iter()
                    .filter(|m| m.provider_id == *source_id)
                {
                    ai_doc::upsert_model(
                        &documents,
                        target_id.clone(),
                        model.model_id.clone(),
                        model.display_name.clone(),
                        model.enabled,
                        model.source.clone(),
                    )
                    .await?;
                }

                // Deferred Keyring copy (only in `run`).
                match copy_api_key_from_upstream(source_id, &target_id) {
                    Ok(_) => {}
                    Err(err) => {
                        warnings.push(err);
                    }
                }

                if target_id != *source_id {
                    ctx.ai_provider_remap.insert(source_id.clone(), target_id);
                }
                imported += 1;
            }
            AiMigrationAction::ConvertToCustom
            | AiMigrationAction::ConvertToCustomNeedsEndpoint => {
                let target_id = resolve_converted_target_id(
                    source_id,
                    &target_ai.providers,
                );
                let converted_cfg = build_converted_provider_config(
                    source_id, source_cfg, &preview,
                );
                let needs_endpoint = preview.action
                    == AiMigrationAction::ConvertToCustomNeedsEndpoint;

                ai_doc::upsert_provider(
                    &documents,
                    target_id.clone(),
                    converted_cfg.clone(),
                )
                .await?;
                target_ai
                    .providers
                    .insert(target_id.clone(), converted_cfg.clone());

                for model in source_ai
                    .models
                    .iter()
                    .filter(|m| m.provider_id == *source_id)
                {
                    ai_doc::upsert_model(
                        &documents,
                        target_id.clone(),
                        model.model_id.clone(),
                        model.display_name.clone(),
                        model.enabled,
                        model.source.clone(),
                    )
                    .await?;
                }

                let api_key_migrated =
                    match copy_api_key_from_upstream(source_id, &target_id) {
                        Ok(copied) => copied,
                        Err(err) => {
                            warnings.push(err);
                            false
                        }
                    };

                if needs_endpoint {
                    ctx.follow_up_notices.push(format!(
                        "Converted AI provider '{}' has no known default endpoint and was imported disabled. Please enter its API endpoint in Settings -> AI.",
                        preview.display_name
                    ));
                }

                ctx.ai_provider_remap
                    .insert(source_id.clone(), target_id.clone());
                ctx.converted_ai_providers.push(ConvertedAiProviderOutcome {
                    source_provider_id: source_id.clone(),
                    target_provider_id: target_id,
                    custom_name: preview.display_name,
                    endpoint: preview.resolved_endpoint,
                    needs_endpoint,
                    api_key_migrated,
                    translation_rebound: false,
                });
                imported += 1;
            }
        }
    }

    Ok(DomainOutcome {
        domain: MigrationDomain::AiProviders,
        status: if warnings.is_empty() {
            DomainOutcomeStatus::Succeeded
        } else {
            DomainOutcomeStatus::Partial
        },
        imported_count: imported,
        skipped_count: skipped,
        warnings,
        error: None,
    })
}

async fn migrate_translation(
    state: &State,
    snapshot: &SourceSnapshot,
    ctx: &mut MigrationExecutionContext,
) -> Result<DomainOutcome> {
    let Some(mut src_trans) = snapshot.translation.clone() else {
        return Ok(DomainOutcome {
            domain: MigrationDomain::Translation,
            status: DomainOutcomeStatus::Skipped,
            imported_count: 0,
            skipped_count: 0,
            warnings: Vec::new(),
            error: None,
        });
    };

    // Rebind `ai_provider_id` if the referenced upstream provider was converted
    // to a custom provider during `AiProviders`.
    if let Some(new_id) = ctx.ai_provider_remap.get(&src_trans.ai_provider_id) {
        let old_id = src_trans.ai_provider_id.clone();
        src_trans.ai_provider_id = new_id.clone();
        if let Some(entry) = ctx
            .converted_ai_providers
            .iter_mut()
            .find(|e| e.source_provider_id == old_id)
        {
            entry.translation_rebound = true;
        }
    }

    let documents = Documents::new(state);
    translation_doc::update(&documents, move |doc| {
        *doc = src_trans;
    })
    .await?;

    Ok(DomainOutcome {
        domain: MigrationDomain::Translation,
        status: DomainOutcomeStatus::Succeeded,
        imported_count: 1,
        skipped_count: 0,
        warnings: Vec::new(),
        error: None,
    })
}

async fn migrate_skins(
    state: &State,
    snapshot: &SourceSnapshot,
) -> Result<DomainOutcome> {
    let media = Media::new(&state.persistence);
    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut warnings = Vec::new();

    if let Some(src_media) = &snapshot.skins_media {
        let textures_map = src_media
            .get("textures")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();

        if let Some(saved_players) =
            src_media.get("saved_skins").and_then(Value::as_object)
        {
            for (player_str, skins_obj) in saved_players {
                let Ok(player_uuid) = Uuid::parse_str(player_str) else {
                    skipped += 1;
                    continue;
                };
                let Some(skins_map) = skins_obj.as_object() else {
                    continue;
                };
                for (texture_key, raw) in skins_map {
                    let Some(variant_str) =
                        raw.get("variant").and_then(Value::as_str)
                    else {
                        skipped += 1;
                        continue;
                    };
                    let variant = parse_skin_variant(variant_str);
                    let cape = raw
                        .get("cape_id")
                        .and_then(Value::as_str)
                        .and_then(|s| Uuid::parse_str(s).ok());
                    let order = raw
                        .get("display_order")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    let Some(digest) = textures_map
                        .get(texture_key)
                        .and_then(|t| t.get("sha256"))
                        .and_then(Value::as_str)
                    else {
                        skipped += 1;
                        continue;
                    };
                    if digest.len() != 64
                        || !digest.bytes().all(|b| b.is_ascii_hexdigit())
                    {
                        skipped += 1;
                        continue;
                    }
                    let texture_file = snapshot
                        .settings_dir
                        .join("data")
                        .join("media")
                        .join("skins")
                        .join(format!("{digest}.png"));
                    match tokio::fs::read(&texture_file).await {
                        Ok(bytes) => {
                            if let Err(err) = media
                                .skin_add(
                                    player_uuid,
                                    texture_key,
                                    &bytes,
                                    variant,
                                    cape,
                                    CustomMinecraftSkinInsertPosition::At(
                                        order,
                                    ),
                                )
                                .await
                            {
                                warnings.push(format!(
                                    "Failed to import skin '{texture_key}': {err}"
                                ));
                            } else {
                                imported += 1;
                            }
                        }
                        Err(_) => {
                            skipped += 1;
                        }
                    }
                }
            }
        }

        if let Some(offline_map) =
            src_media.get("offline_skins").and_then(Value::as_object)
        {
            for (player_str, raw) in offline_map {
                let Ok(player_uuid) = Uuid::parse_str(player_str) else {
                    skipped += 1;
                    continue;
                };
                if let (Some(key), Some(var_str)) = (
                    raw.get("texture_key").and_then(Value::as_str),
                    raw.get("variant").and_then(Value::as_str),
                ) {
                    if media
                        .set_offline_skin(
                            player_uuid,
                            Some(key.to_string()),
                            parse_skin_variant(var_str),
                            None,
                        )
                        .await
                        .is_ok()
                    {
                        imported += 1;
                    }
                }
            }
        }
    } else {
        for skin in &snapshot.sqlite_skins {
            let Ok(player_uuid) = Uuid::parse_str(&skin.player_uuid) else {
                skipped += 1;
                continue;
            };
            let cape = skin
                .cape_id
                .as_deref()
                .and_then(|s| Uuid::parse_str(s).ok());
            if let Err(err) = media
                .skin_add(
                    player_uuid,
                    &skin.texture_key,
                    &skin.texture_bytes,
                    parse_skin_variant(&skin.variant),
                    cape,
                    CustomMinecraftSkinInsertPosition::At(skin.display_order),
                )
                .await
            {
                warnings.push(format!(
                    "Failed to import legacy SQLite skin '{}': {err}",
                    skin.texture_key
                ));
            } else {
                imported += 1;
            }
        }

        for offline in &snapshot.sqlite_offline_skins {
            let Ok(player_uuid) = Uuid::parse_str(&offline.player_uuid) else {
                skipped += 1;
                continue;
            };
            if media
                .set_offline_skin(
                    player_uuid,
                    Some(offline.texture_key.clone()),
                    parse_skin_variant(&offline.variant),
                    None,
                )
                .await
                .is_ok()
            {
                imported += 1;
            }
        }
    }

    Ok(DomainOutcome {
        domain: MigrationDomain::Skins,
        status: if imported > 0 && warnings.is_empty() {
            DomainOutcomeStatus::Succeeded
        } else if imported > 0 {
            DomainOutcomeStatus::Partial
        } else {
            DomainOutcomeStatus::Skipped
        },
        imported_count: imported,
        skipped_count: skipped,
        warnings,
        error: None,
    })
}

fn parse_skin_variant(raw: &str) -> MinecraftSkinVariant {
    match raw.to_ascii_uppercase().as_str() {
        "SLIM" => MinecraftSkinVariant::Slim,
        "CLASSIC" => MinecraftSkinVariant::Classic,
        _ => MinecraftSkinVariant::Unknown,
    }
}

async fn migrate_favorites(
    state: &State,
    snapshot: &SourceSnapshot,
    request: &LegacyMigrationRequest,
) -> Result<DomainOutcome> {
    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut warnings = Vec::new();

    for fav in &snapshot.favorites {
        match favorites_store::save(&state.persistence, fav.clone()).await {
            Ok(()) => imported += 1,
            Err(err) => {
                skipped += 1;
                warnings.push(format!(
                    "Skipped favorite {}:{}: {err}",
                    fav.source, fav.project_id
                ));
            }
        }
    }

    if let Some(src_groups) = &snapshot.favorite_groups {
        let target_path = state
            .directories
            .settings_dir
            .join(crate::state::layout::FAVORITE_GROUPS);
        let mut merged = if request.conflict_policy == ConflictPolicy::Overwrite
        {
            src_groups.clone()
        } else {
            let existing = tokio::fs::read(&target_path)
                .await
                .ok()
                .and_then(|b| {
                    serde_json::from_slice::<
                            favorite_groups::FavoriteGroupsFile,
                        >(&b)
                        .ok()
                })
                .unwrap_or_default();
            merge_favorite_groups(existing, src_groups)
        };
        merged.schema_version = favorite_groups::FAVORITE_GROUPS_SCHEMA_VERSION;
        if let Some(parent) = target_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let serialized = serde_json::to_vec_pretty(&merged)?;
        tokio::fs::write(&target_path, serialized).await?;
        imported += src_groups.groups.len();
    }

    Ok(DomainOutcome {
        domain: MigrationDomain::Favorites,
        status: if imported > 0 && warnings.is_empty() {
            DomainOutcomeStatus::Succeeded
        } else if imported > 0 {
            DomainOutcomeStatus::Partial
        } else {
            DomainOutcomeStatus::Skipped
        },
        imported_count: imported,
        skipped_count: skipped,
        warnings,
        error: None,
    })
}

fn merge_favorite_groups(
    mut existing: favorite_groups::FavoriteGroupsFile,
    incoming: &favorite_groups::FavoriteGroupsFile,
) -> favorite_groups::FavoriteGroupsFile {
    let mut seen: HashSet<String> =
        existing.groups.iter().map(|g| g.id.clone()).collect();
    for group in &incoming.groups {
        if seen.insert(group.id.clone()) {
            existing.groups.push(group.clone());
        }
    }
    for (fav_key, group_ids) in &incoming.memberships {
        let entry = existing.memberships.entry(fav_key.clone()).or_default();
        for id in group_ids {
            if !entry.contains(id) {
                entry.push(id.clone());
            }
        }
    }
    existing
}

async fn migrate_java_runtimes(
    state: &State,
    snapshot: &SourceSnapshot,
    ctx: &mut MigrationExecutionContext,
) -> Result<DomainOutcome> {
    let Some(source_java) = &snapshot.java else {
        return Ok(DomainOutcome {
            domain: MigrationDomain::JavaRuntimes,
            status: DomainOutcomeStatus::Skipped,
            imported_count: 0,
            skipped_count: 0,
            warnings: Vec::new(),
            error: None,
        });
    };

    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut warnings = Vec::new();

    // First copy any internal JREs stored inside upstream `meta/java_versions/`
    // and populate `PathRemapper` so `java.json`, instances, and servers all
    // receive decoupled paths.
    let src_jre_root = snapshot.content_dir.join("meta").join("java_versions");
    let dst_jre_root = state.directories.java_versions_dir();
    if tokio::fs::try_exists(&src_jre_root).await.unwrap_or(false) {
        tokio::fs::create_dir_all(&dst_jre_root).await?;
        if let Ok(mut entries) = tokio::fs::read_dir(&src_jre_root).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let src_dir = entry.path();
                let Ok(meta) = tokio::fs::symlink_metadata(&src_dir).await
                else {
                    continue;
                };
                if !meta.is_dir() || meta.file_type().is_symlink() {
                    continue;
                }
                let dst_dir = dst_jre_root.join(entry.file_name());
                if !tokio::fs::try_exists(&dst_dir).await.unwrap_or(false) {
                    if let Err(error) =
                        copy_dir_no_symlinks(&src_dir, &dst_dir).await
                    {
                        warnings.push(format!(
                            "Failed to copy bundled Java {}: {error}",
                            src_dir.display()
                        ));
                        continue;
                    }
                }
                ctx.path_remapper.add(src_dir, dst_dir);
            }
        }
    }

    let documents = Documents::new(state);
    let mut remapped_runtimes = Vec::new();

    for runtime in &source_java.runtimes {
        let final_path = ctx
            .path_remapper
            .remap_str(&runtime.path)
            .unwrap_or_else(|| runtime.path.clone());
        let final_path_buf = PathBuf::from(&final_path);

        // If the runtime still points inside upstream dir (outside meta/java_versions),
        // warn so the user knows uninstalling upstream may affect it.
        if (is_path_inside(&final_path_buf, &snapshot.settings_dir)
            || is_path_inside(&final_path_buf, &snapshot.content_dir))
            && ctx.path_remapper.remap_str(&runtime.path).is_none()
        {
            warnings.push(format!(
                "Java {} path {} lies inside the old Axolotl directory and could not be relocated automatically",
                runtime.major_version, runtime.path
            ));
        }

        if !tokio::fs::try_exists(&final_path_buf)
            .await
            .unwrap_or(false)
        {
            skipped += 1;
            continue;
        }

        remapped_runtimes.push(JavaRuntime {
            path: final_path,
            major_version: runtime.major_version,
            full_version: runtime.full_version.clone(),
            architecture: runtime.architecture.clone(),
            distribution: runtime.distribution.clone(),
        });
        imported += 1;
    }

    if !remapped_runtimes.is_empty() {
        java_doc::save_all(&documents, remapped_runtimes.clone()).await?;
    }

    for default in &source_java.defaults {
        let remapped_path = ctx
            .path_remapper
            .remap_str(&default.path)
            .unwrap_or_else(|| default.path.clone());
        if let Some(rt) = remapped_runtimes.iter().find(|r| {
            r.major_version == default.major_version && r.path == remapped_path
        }) {
            java_doc::save_as_default(&documents, rt.clone()).await?;
        }
    }

    for approval in &source_java.external_approvals {
        let remapped_path = ctx
            .path_remapper
            .remap_str(&approval.path)
            .unwrap_or_else(|| approval.path.clone());
        let _ = java_doc::approve_external(
            &documents,
            remapped_path,
            approval.volume_id.clone(),
        )
        .await;
    }

    Ok(DomainOutcome {
        domain: MigrationDomain::JavaRuntimes,
        status: if imported > 0 && warnings.is_empty() {
            DomainOutcomeStatus::Succeeded
        } else if imported > 0 {
            DomainOutcomeStatus::Partial
        } else {
            DomainOutcomeStatus::Skipped
        },
        imported_count: imported,
        skipped_count: skipped,
        warnings,
        error: None,
    })
}

async fn migrate_instances(
    state: &State,
    snapshot: &SourceSnapshot,
    request: &LegacyMigrationRequest,
    ctx: &mut MigrationExecutionContext,
) -> Result<DomainOutcome> {
    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut warnings = Vec::new();

    for folder in &snapshot.instance_folders {
        let Some(folder_name) =
            folder.file_name().map(|n| n.to_string_lossy().to_string())
        else {
            skipped += 1;
            continue;
        };

        // Fixed Copy mode (`symlink = false`): never create Windows symlinks
        // that fail with ERROR_PRIVILEGE_NOT_HELD or break on upstream uninstall.
        match crate::install::runner::import_instance_with_path(
            ImportLauncherType::Axolotl,
            snapshot.content_dir.clone(),
            folder_name.clone(),
            Some(folder.to_string_lossy().to_string()),
            false,
        )
        .await
        {
            Ok(job) => {
                // Rewrite any remapped internal JRE / icon paths inside the
                // imported instance's `axolotl_config.json` & DB record.
                if let Some(instance_id) = job.instance_id.as_deref() {
                    let target_instance_dir = state
                        .directories
                        .config_dir
                        .join(crate::state::INSTANCES_FOLDER_NAME)
                        .join(instance_id);
                    if let Err(err) = rewrite_instance_internal_paths(
                        state,
                        instance_id,
                        &target_instance_dir,
                        &ctx.path_remapper,
                    )
                    .await
                    {
                        warnings.push(format!(
                            "Imported instance '{folder_name}', but failed to rewrite internal paths: {err}"
                        ));
                    }
                }
                imported += 1;
            }
            Err(error) => {
                skipped += 1;
                warnings.push(format!(
                    "Failed to import instance '{folder_name}': {error}"
                ));
            }
        }
    }

    // Merge instance groups.
    if let Some(src_groups) = &snapshot.instance_groups {
        let target_path = state
            .directories
            .settings_dir
            .join(crate::state::layout::INSTANCE_GROUPS);
        let mut merged = if request.conflict_policy == ConflictPolicy::Overwrite
        {
            src_groups.clone()
        } else {
            let existing = tokio::fs::read(&target_path)
                .await
                .ok()
                .and_then(|b| {
                    serde_json::from_slice::<
                            instance_groups::InstanceGroupsFile,
                        >(&b)
                        .ok()
                })
                .unwrap_or_default();
            merge_instance_groups(existing, src_groups)
        };
        merged.schema_version = instance_groups::INSTANCE_GROUPS_SCHEMA_VERSION;
        if let Some(parent) = target_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let serialized = serde_json::to_vec_pretty(&merged)?;
        tokio::fs::write(&target_path, serialized).await?;
    }

    // Restore external `.minecraft` Direct Link roots if they exist on disk.
    if !snapshot.external_minecraft_roots.is_empty() {
        let valid_roots: Vec<crate::state::ExternalMinecraftRoot> = snapshot
            .external_minecraft_roots
            .iter()
            .filter(|root| Path::new(root).is_dir())
            .map(|root| crate::state::ExternalMinecraftRoot {
                path: PathBuf::from(root),
                mode: crate::launcher::ExternalGameDirMode::Automatic,
            })
            .collect();
        if !valid_roots.is_empty() {
            if let Err(err) =
                crate::state::sync_direct_link_instances(valid_roots, state)
                    .await
            {
                warnings.push(format!(
                    "Could not sync external .minecraft roots: {err}"
                ));
            }
        }
    }

    Ok(DomainOutcome {
        domain: MigrationDomain::Instances,
        status: if imported > 0 && warnings.is_empty() {
            DomainOutcomeStatus::Succeeded
        } else if imported > 0 {
            DomainOutcomeStatus::Partial
        } else {
            DomainOutcomeStatus::Skipped
        },
        imported_count: imported,
        skipped_count: skipped,
        warnings,
        error: None,
    })
}

pub(crate) async fn rewrite_instance_config_file_paths(
    config_path: &Path,
    remapper: &PathRemapper,
) -> Result<bool> {
    if !tokio::fs::try_exists(config_path).await.unwrap_or(false) {
        return Ok(false);
    }
    let raw = tokio::fs::read(config_path).await?;
    let mut doc: Value = serde_json::from_slice(&raw)?;
    let mut changed = false;

    if let Some(java_path) = doc
        .get("launch_overrides")
        .and_then(|o| o.get("java_path"))
        .and_then(Value::as_str)
        .map(str::to_string)
    {
        if let Some(remapped) = remapper.remap_str(&java_path) {
            if let Some(overrides) = doc
                .get_mut("launch_overrides")
                .and_then(Value::as_object_mut)
            {
                overrides.insert("java_path".into(), Value::String(remapped));
                changed = true;
            }
        }
    }

    if let Some(icon_path) = doc
        .get("icon_path")
        .and_then(Value::as_str)
        .map(str::to_string)
    {
        if let Some(remapped) = remapper.remap_str(&icon_path) {
            if let Some(obj) = doc.as_object_mut() {
                obj.insert("icon_path".into(), Value::String(remapped));
                changed = true;
            }
        }
    }

    if changed {
        let updated = serde_json::to_vec_pretty(&doc)?;
        tokio::fs::write(config_path, updated).await?;
    }
    Ok(changed)
}

async fn rewrite_instance_internal_paths(
    state: &State,
    instance_id: &str,
    instance_dir: &Path,
    remapper: &PathRemapper,
) -> Result<()> {
    let config_path = instance_dir.join("axolotl_config.json");
    let _ = rewrite_instance_config_file_paths(&config_path, remapper).await?;

    // Also update the DB row if `override_java_path` points into the old directory.
    if let Ok(Some(current_java)) = sqlx::query_scalar::<_, Option<String>>(
        "SELECT override_java_path FROM profiles WHERE path = ?",
    )
    .bind(instance_id)
    .fetch_optional(&state.pool)
    .await
    {
        if let Some(old_java) = current_java {
            if let Some(remapped) = remapper.remap_str(&old_java) {
                let _ = sqlx::query(
                    "UPDATE profiles SET override_java_path = ? WHERE path = ?",
                )
                .bind(remapped)
                .bind(instance_id)
                .execute(&state.pool)
                .await;
            }
        }
    }
    Ok(())
}

fn merge_instance_groups(
    mut existing: instance_groups::InstanceGroupsFile,
    incoming: &instance_groups::InstanceGroupsFile,
) -> instance_groups::InstanceGroupsFile {
    let mut seen: HashSet<String> =
        existing.groups.iter().map(|g| g.id.clone()).collect();
    for group in &incoming.groups {
        if seen.insert(group.id.clone()) {
            existing.groups.push(group.clone());
        }
    }
    for (inst_id, group_ids) in &incoming.memberships {
        let entry = existing.memberships.entry(inst_id.clone()).or_default();
        for id in group_ids {
            if !entry.contains(id) {
                entry.push(id.clone());
            }
        }
    }
    existing
}

async fn migrate_sync_config(
    state: &State,
    snapshot: &SourceSnapshot,
    request: &LegacyMigrationRequest,
) -> Result<DomainOutcome> {
    if !snapshot.sync_root_present {
        return Ok(DomainOutcome {
            domain: MigrationDomain::SyncConfig,
            status: DomainOutcomeStatus::Skipped,
            imported_count: 0,
            skipped_count: 0,
            warnings: Vec::new(),
            error: None,
        });
    }

    let src_sync = snapshot.settings_dir.join(crate::state::layout::SYNC_ROOT);
    let dst_sync = state
        .directories
        .settings_dir
        .join(crate::state::layout::SYNC_ROOT);

    if tokio::fs::try_exists(dst_sync.join("state").join("head.json"))
        .await
        .unwrap_or(false)
    {
        match request.conflict_policy {
            ConflictPolicy::MergeKeepExisting => {
                return Ok(DomainOutcome {
                    domain: MigrationDomain::SyncConfig,
                    status: DomainOutcomeStatus::Skipped,
                    imported_count: 0,
                    skipped_count: 1,
                    warnings: vec![
                        "Target sync configuration already exists and was preserved."
                            .into(),
                    ],
                    error: None,
                });
            }
            ConflictPolicy::Overwrite => {
                tokio::fs::remove_dir_all(&dst_sync).await?;
            }
        }
    }

    copy_dir_no_symlinks(&src_sync, &dst_sync).await?;

    Ok(DomainOutcome {
        domain: MigrationDomain::SyncConfig,
        status: DomainOutcomeStatus::Succeeded,
        imported_count: 1,
        skipped_count: 0,
        warnings: Vec::new(),
        error: None,
    })
}

async fn migrate_playtime_records(
    state: &State,
    snapshot: &SourceSnapshot,
    request: &LegacyMigrationRequest,
) -> Result<DomainOutcome> {
    if snapshot.playtime_rows.is_empty() {
        return Ok(DomainOutcome {
            domain: MigrationDomain::PlaytimeRecords,
            status: DomainOutcomeStatus::Skipped,
            imported_count: 0,
            skipped_count: 0,
            warnings: Vec::new(),
            error: None,
        });
    }

    let Some(records_pool) = records_db::pool_for(&state.pool).await else {
        return Ok(DomainOutcome {
            domain: MigrationDomain::PlaytimeRecords,
            status: DomainOutcomeStatus::Skipped,
            imported_count: 0,
            skipped_count: snapshot.playtime_rows.len(),
            warnings: vec!["Playtime records store is unavailable.".into()],
            error: None,
        });
    };

    let mut imported = 0usize;
    for row in &snapshot.playtime_rows {
        let query = match request.conflict_policy {
            ConflictPolicy::MergeKeepExisting => {
                "INSERT INTO instance_daily_playtime \
                 (played_on, instance_id, instance_name, played_seconds, session_count) \
                 VALUES (?, ?, ?, ?, ?) \
                 ON CONFLICT(played_on, instance_id) DO UPDATE SET \
                 played_seconds = MAX(instance_daily_playtime.played_seconds, excluded.played_seconds), \
                 session_count = MAX(instance_daily_playtime.session_count, excluded.session_count)"
            }
            ConflictPolicy::Overwrite => {
                "INSERT INTO instance_daily_playtime \
                 (played_on, instance_id, instance_name, played_seconds, session_count) \
                 VALUES (?, ?, ?, ?, ?) \
                 ON CONFLICT(played_on, instance_id) DO UPDATE SET \
                 instance_name = excluded.instance_name, \
                 played_seconds = excluded.played_seconds, \
                 session_count = excluded.session_count"
            }
        };
        sqlx::query(query)
            .bind(&row.played_on)
            .bind(&row.instance_id)
            .bind(&row.instance_name)
            .bind(row.played_seconds)
            .bind(row.session_count)
            .execute(&records_pool)
            .await?;
        imported += 1;
    }

    Ok(DomainOutcome {
        domain: MigrationDomain::PlaytimeRecords,
        status: DomainOutcomeStatus::Succeeded,
        imported_count: imported,
        skipped_count: 0,
        warnings: Vec::new(),
        error: None,
    })
}

async fn migrate_local_servers(
    state: &State,
    snapshot: &SourceSnapshot,
    request: &LegacyMigrationRequest,
    ctx: &mut MigrationExecutionContext,
) -> Result<DomainOutcome> {
    if snapshot.server_folders.is_empty() {
        return Ok(DomainOutcome {
            domain: MigrationDomain::LocalServers,
            status: DomainOutcomeStatus::Skipped,
            imported_count: 0,
            skipped_count: 0,
            warnings: Vec::new(),
            error: None,
        });
    }

    let target_servers_root = state
        .directories
        .config_dir
        .join(crate::state::SERVERS_FOLDER_NAME);
    tokio::fs::create_dir_all(&target_servers_root).await?;

    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut warnings = Vec::new();

    for src_dir in &snapshot.server_folders {
        let Some(name) = src_dir.file_name() else {
            skipped += 1;
            continue;
        };
        let dst_dir = target_servers_root.join(name);
        if tokio::fs::try_exists(&dst_dir).await.unwrap_or(false) {
            match request.conflict_policy {
                ConflictPolicy::MergeKeepExisting => {
                    skipped += 1;
                    continue;
                }
                ConflictPolicy::Overwrite => {
                    tokio::fs::remove_dir_all(&dst_dir).await?;
                }
            }
        }

        copy_dir_no_symlinks(src_dir, &dst_dir).await?;
        ctx.path_remapper.add(src_dir.clone(), dst_dir.clone());

        // Rewrite `javaPath` and `iconPath` inside `axolotl-server.json`.
        let manifest_path = dst_dir.join("axolotl-server.json");
        if let Err(err) =
            rewrite_server_manifest_paths(&manifest_path, &ctx.path_remapper)
                .await
        {
            warnings.push(format!(
                "Copied server '{}' but failed to rewrite manifest paths: {err}",
                name.to_string_lossy()
            ));
        }

        imported += 1;
    }

    Ok(DomainOutcome {
        domain: MigrationDomain::LocalServers,
        status: if imported > 0 && warnings.is_empty() {
            DomainOutcomeStatus::Succeeded
        } else if imported > 0 {
            DomainOutcomeStatus::Partial
        } else {
            DomainOutcomeStatus::Skipped
        },
        imported_count: imported,
        skipped_count: skipped,
        warnings,
        error: None,
    })
}

pub(crate) async fn rewrite_server_manifest_paths(
    manifest_path: &Path,
    remapper: &PathRemapper,
) -> Result<bool> {
    if !tokio::fs::try_exists(manifest_path).await.unwrap_or(false) {
        return Ok(false);
    }
    let bytes = tokio::fs::read(manifest_path).await?;
    let mut manifest: ServerManifest = serde_json::from_slice(&bytes)?;
    let mut changed = false;

    if let Some(old_java) = manifest.java_path.as_deref() {
        if let Some(remapped) = remapper.remap_str(old_java) {
            manifest.java_path = Some(remapped);
            changed = true;
        }
    }
    if let Some(old_icon) = manifest.icon_path.as_deref() {
        if let Some(remapped) = remapper.remap_str(old_icon) {
            manifest.icon_path = Some(remapped);
            changed = true;
        }
    }

    if changed {
        let updated = serde_json::to_vec_pretty(&manifest)?;
        tokio::fs::write(manifest_path, updated).await?;
    }
    Ok(changed)
}

async fn migrate_backup_settings(
    state: &State,
    snapshot: &SourceSnapshot,
) -> Result<DomainOutcome> {
    let Some(path) = snapshot
        .settings_domains
        .get("backup")
        .and_then(|m| m.get("backup_repository_path"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(DomainOutcome {
            domain: MigrationDomain::BackupSettings,
            status: DomainOutcomeStatus::Skipped,
            imported_count: 0,
            skipped_count: 0,
            warnings: Vec::new(),
            error: None,
        });
    };

    let mut settings = Settings::get(&state.data).await?;
    settings.backup_repository_path = Some(path.to_string());
    settings.update(&state.data).await?;

    Ok(DomainOutcome {
        domain: MigrationDomain::BackupSettings,
        status: DomainOutcomeStatus::Succeeded,
        imported_count: 1,
        skipped_count: 0,
        warnings: Vec::new(),
        error: None,
    })
}

/// Recursively copies `src` to `dst` using `tokio::fs` only, skipping symlinks
/// and rejecting `..` path traversal components.
pub(crate) async fn copy_dir_no_symlinks(src: &Path, dst: &Path) -> Result<()> {
    tokio::fs::create_dir_all(dst).await?;
    let mut stack = vec![(src.to_path_buf(), dst.to_path_buf())];

    while let Some((cur_src, cur_dst)) = stack.pop() {
        tokio::fs::create_dir_all(&cur_dst).await?;
        let mut entries = tokio::fs::read_dir(&cur_src).await?;
        while let Some(entry) = entries.next_entry().await? {
            let file_name = entry.file_name();
            if Path::new(&file_name)
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir))
            {
                continue;
            }
            let entry_src = entry.path();
            let meta = tokio::fs::symlink_metadata(&entry_src).await?;
            if meta.file_type().is_symlink() {
                continue;
            }
            let entry_dst = cur_dst.join(&file_name);
            if meta.is_dir() {
                stack.push((entry_src, entry_dst));
            } else if meta.is_file() {
                tokio::fs::copy(&entry_src, &entry_dst).await?;
            }
        }
    }
    Ok(())
}
