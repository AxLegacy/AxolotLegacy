// SPDX-FileCopyrightText: 2026 AxLegacy Community
// SPDX-License-Identifier: GPL-3.0-only

//! Full data migration wizard backend for importing user data from an upstream
//! Axolotl Launcher v1 installation into Axolotl Legacy.

pub mod ai_fallback;
pub mod detect;
pub mod domains;
pub mod reader;
pub mod types;

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::PathBuf;

pub use detect::{detect_source, dismiss_pending};
pub use types::{
    AccentToneChoice, AiMigrationAction, AiProviderMigrationPreview,
    AppearanceToneInspection, ConflictPolicy, ConvertedAiProviderOutcome,
    DangerZoneEntry, DomainInspection, DomainOutcome, DomainOutcomeStatus,
    LegacyMigrationInspection, LegacyMigrationProgressEvent,
    LegacyMigrationReport, LegacyMigrationRequest, LegacySourceDetection,
    MigrationDomain, MigrationNotice, MigrationNoticeCode, SourceStorageFormat,
    required_disk_bytes_with_margin,
};

use crate::{ErrorKind, Result, State};

/// Read-only inspection of `source_dir`.
///
/// Never mutates `source_dir` and never reads the OS Keyring.
pub async fn inspect(source_dir: PathBuf) -> Result<LegacyMigrationInspection> {
    let state = State::get().await?;
    let validated = reader::validate_source_dir(
        &source_dir,
        &state.directories.settings_dir,
        &state.directories.config_dir,
    )
    .await?;
    let snapshot = reader::load_source_snapshot(&validated).await?;
    Ok(
        reader::build_inspection(&snapshot, &state.directories.config_dir)
            .await,
    )
}

/// Runs the requested domain migrations in canonical dependency order.
///
/// Enforces the 1.1x target disk space safety check before copying, defers
/// cross-namespace Keyring reads strictly to this execution phase, and clears
/// the Windows installer pending registry marker upon completion.
pub async fn run<F>(
    request: LegacyMigrationRequest,
    mut emit_progress: F,
) -> Result<LegacyMigrationReport>
where
    F: FnMut(LegacyMigrationProgressEvent),
{
    let state = State::get().await?;
    let source_path = PathBuf::from(&request.source_dir);
    let validated = reader::validate_source_dir(
        &source_path,
        &state.directories.settings_dir,
        &state.directories.config_dir,
    )
    .await?;

    let snapshot = reader::load_source_snapshot(&validated).await?;
    let inspection =
        reader::build_inspection(&snapshot, &state.directories.config_dir)
            .await;

    let selected: HashSet<MigrationDomain> =
        request.selected_domains.iter().copied().collect();

    // Backend disk space guard (1.1x margin) for the selected domains.
    let selected_bytes: u64 = inspection
        .domains
        .iter()
        .filter(|d| selected.contains(&d.domain))
        .map(|d| d.estimated_bytes)
        .fold(0u64, u64::saturating_add);
    let required_bytes = required_disk_bytes_with_margin(selected_bytes);
    if let Some(available) = inspection.target_available_bytes {
        if required_bytes > available {
            return Err(ErrorKind::InputError(format!(
                "Insufficient disk space on target drive: need {} bytes (including 10% safety margin), only {} bytes available.",
                required_bytes, available
            ))
            .into());
        }
    }

    let ordered_selected: Vec<MigrationDomain> = MigrationDomain::ALL_ORDERED
        .into_iter()
        .filter(|domain| selected.contains(domain))
        .collect();
    let total = ordered_selected.len();

    let mut ctx = domains::MigrationExecutionContext::new(
        inspection.appearance_tone.is_upstream_default_tone,
    );
    let mut outcomes = Vec::with_capacity(total);

    for (index, domain) in ordered_selected.into_iter().enumerate() {
        let outcome = domains::execute_domain(
            &state,
            &snapshot,
            &request,
            domain,
            &mut ctx,
            index,
            total,
            &mut emit_progress,
        )
        .await;
        outcomes.push(outcome);
    }

    // Clear the Windows installer pending registry marker only once migration
    // finishes (Peek-then-Clear contract).
    let _ = detect::dismiss_pending();

    Ok(LegacyMigrationReport {
        source_dir: validated.to_string_lossy().to_string(),
        outcomes,
        converted_ai_providers: ctx.converted_ai_providers,
        follow_up_notices: ctx.follow_up_notices,
    })
}
