// SPDX-FileCopyrightText: 2026 AxLegacy Community
// SPDX-License-Identifier: GPL-3.0-only

import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'

export type MigrationDomain =
    | 'core_settings'
    | 'appearance'
    | 'theme_packs'
    | 'ai_providers'
    | 'translation'
    | 'skins'
    | 'favorites'
    | 'sync_config'
    | 'java_runtimes'
    | 'playtime_records'
    | 'instances'
    | 'local_servers'
    | 'backup_settings'

export type SourceStorageFormat = 'document_store' | 'legacy_sqlite' | 'hybrid'

export type MigrationNoticeCode =
    | 'source_process_running'
    | 'source_database_in_use_or_corrupt'
    | 'partial_file_access_denied'
    | 'insufficient_disk_space'
    | 'macos_keychain_prompt_expected'

export interface MigrationNotice {
    code: MigrationNoticeCode
    message: string
}

export interface LegacySourceDetection {
    pendingFromInstaller: string | null
    detectedInstallDir?: string | null
    autoDetectedPath: string | null
    recommendedPath: string | null
    autoExpand: boolean
}

export interface DomainInspection {
    domain: MigrationDomain
    available: boolean
    itemCount: number
    estimatedBytes: number
    defaultSelected: boolean
    detailCounts: Record<string, number>
}

export interface AppearanceToneInspection {
    isUpstreamDefaultTone: boolean
    sourceAccentColor: string | null
    activeThemePackId: string | null
    customBackgroundExists: boolean
}

export type AccentToneChoice = 'use_legacy_default' | 'keep_source_tone'

export type AiMigrationAction =
    | 'direct_builtin'
    | 'direct_custom'
    | 'convert_to_custom'
    | 'convert_to_custom_needs_endpoint'
    | 'skip_unsupported_auth'

export interface AiProviderMigrationPreview {
    sourceProviderId: string
    displayName: string
    action: AiMigrationAction
    resolvedProtocol: string
    resolvedEndpoint: string
    expectsApiKey: boolean
    modelCount: number
    enabledInSource: boolean
}

export interface DangerZoneEntry {
    key: string
    preview: string
}

export interface LegacyMigrationInspection {
    settingsDir: string
    contentDir: string
    format: SourceStorageFormat
    domains: DomainInspection[]
    appearanceTone: AppearanceToneInspection
    aiProviders: AiProviderMigrationPreview[]
    dangerZoneKeys: DangerZoneEntry[]
    estimatedCopyBytes: number
    targetAvailableBytes: number | null
    targetConfigDir: string
    sourceProcessRunning: boolean
    warnings: MigrationNotice[]
}

export type ConflictPolicy = 'merge_keep_existing' | 'overwrite'

export interface LegacyMigrationRequest {
    sourceDir: string
    selectedDomains: MigrationDomain[]
    conflictPolicy: ConflictPolicy
    accentToneChoice: AccentToneChoice
    includeDangerZoneSettings: boolean
}

export interface LegacyMigrationProgressEvent {
    currentDomain: MigrationDomain
    completedDomains: number
    totalDomains: number
    domainFraction: number
    messageKey: string
}

export type DomainOutcomeStatus = 'succeeded' | 'partial' | 'skipped' | 'failed'

export interface DomainOutcome {
    domain: MigrationDomain
    status: DomainOutcomeStatus
    importedCount: number
    skippedCount: number
    warnings: string[]
    error: string | null
}

export interface ConvertedAiProviderOutcome {
    sourceProviderId: string
    targetProviderId: string
    customName: string
    endpoint: string
    needsEndpoint: boolean
    apiKeyMigrated: boolean
    translationRebound: boolean
}

export interface LegacyMigrationReport {
    sourceDir: string
    outcomes: DomainOutcome[]
    convertedAiProviders: ConvertedAiProviderOutcome[]
    followUpNotices: string[]
}

export function requiredDiskBytesWithMargin(copyBytes: number): number {
    return Math.ceil(copyBytes * 1.1)
}

export function formatByteSize(bytes: number): string {
    if (bytes <= 0) return '0 B'
    const units = ['B', 'KB', 'MB', 'GB', 'TB']
    let value = bytes
    let idx = 0
    while (value >= 1024 && idx < units.length - 1) {
        value /= 1024
        idx += 1
    }
    return idx === 0 ? `${Math.round(value)} ${units[idx]}` : `${value.toFixed(1)} ${units[idx]}`
}

export async function detectLegacySource(): Promise<LegacySourceDetection> {
    try {
        const result = await invoke<LegacySourceDetection | undefined>(
            'plugin:legacy-migration|legacy_migration_detect_source',
        )
        if (result && typeof result === 'object') {
            return result
        }
    } catch {
        // Fallback cleanly in browser/mocked environments without the plugin.
    }
    return {
        pendingFromInstaller: null,
        autoDetectedPath: null,
        recommendedPath: null,
        autoExpand: false,
    }
}

export async function dismissPendingLegacyImport(): Promise<void> {
    await invoke('plugin:legacy-migration|legacy_migration_dismiss_pending')
}

export async function inspectLegacyMigration(
    sourceDir: string,
): Promise<LegacyMigrationInspection> {
    return await invoke<LegacyMigrationInspection>(
        'plugin:legacy-migration|legacy_migration_inspect',
        { sourceDir },
    )
}

export async function runLegacyMigration(
    request: LegacyMigrationRequest,
): Promise<LegacyMigrationReport> {
    return await invoke<LegacyMigrationReport>('plugin:legacy-migration|legacy_migration_run', {
        request,
    })
}

export async function onLegacyMigrationProgress(
    handler: (event: LegacyMigrationProgressEvent) => void,
): Promise<UnlistenFn> {
    return await listen<LegacyMigrationProgressEvent>('legacy_migration_progress', (event) => {
        handler(event.payload)
    })
}
