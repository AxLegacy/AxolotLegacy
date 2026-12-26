// SPDX-FileCopyrightText: 2026 AxLegacy Community
// SPDX-License-Identifier: GPL-3.0-only

use std::path::PathBuf;

use tauri::Emitter;
use theseus::legacy_migration::{
    self, LegacyMigrationInspection, LegacyMigrationReport,
    LegacyMigrationRequest, LegacySourceDetection,
};

use crate::api::Result;

pub fn init<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("legacy-migration")
        .invoke_handler(tauri::generate_handler![
            legacy_migration_detect_source,
            legacy_migration_dismiss_pending,
            legacy_migration_inspect,
            legacy_migration_run,
        ])
        .build()
}

/// Detects the upstream Axolotl Launcher source path (peeks the Windows
/// installer pending handoff without clearing it).
#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn legacy_migration_detect_source() -> Result<LegacySourceDetection> {
    Ok(legacy_migration::detect_source().await)
}

/// Clears the pending Windows installer legacy-import marker when skipped.
#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn legacy_migration_dismiss_pending() -> Result<()> {
    Ok(legacy_migration::dismiss_pending()?)
}

/// Read-only inspection of an upstream Axolotl Launcher directory (never touches
/// OS Keyring).
#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn legacy_migration_inspect(
    source_dir: PathBuf,
) -> Result<LegacyMigrationInspection> {
    Ok(legacy_migration::inspect(source_dir).await?)
}

/// Executes the selected legacy migration domains and streams progress events.
#[tracing::instrument(skip_all, level = "info")]
#[tauri::command]
pub async fn legacy_migration_run<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    request: LegacyMigrationRequest,
) -> Result<LegacyMigrationReport> {
    let report = legacy_migration::run(request, |progress| {
        let _ = app.emit("legacy_migration_progress", progress);
    })
    .await?;
    Ok(report)
}
