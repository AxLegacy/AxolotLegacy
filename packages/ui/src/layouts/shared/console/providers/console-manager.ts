// SPDX-FileCopyrightText: Rinth, Inc. and Modrinth contributors
// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import type { ComputedRef, Ref } from 'vue'

import { createContext } from '#ui/providers/create-context'

import type { LogLine, LogSource } from '../types'

export interface LocalCrashAnalysis {
    crashed: boolean
    sources: Array<{ filename: string; source_type: string; line_count: number }>
    findings: Array<{
        id: string
        confidence: string
        evidence: Array<{ filename: string; line: number; text: string }>
    }>
    mods: Array<{
        file_name: string
        id?: string
        name?: string
        matched_class?: string
    }>
    mod_changes: Array<{
        kind: 'added' | 'removed' | 'modified'
        filename: string
        previous_size?: number
        current_size?: number
        current_sha256?: string
        project_id?: string
        project_title?: string
        icon_url?: string
        version_id?: string
        version_number?: string
    }>
    mod_change_counts: { added: number; removed: number; modified: number }
    windows_events: Array<{
        event_id: number
        provider: string
        time_created: string
        message: string
    }>
}

export interface ConsoleQuickCommand {
    label: string
    command: string
    color?: 'default' | 'red'
}

export type ConsoleConnectionState = 'connected' | 'connecting' | 'reconnecting' | 'disconnected'

export interface ConsoleManagerContext {
    logLines: Ref<LogLine[]>

    logSources?: ComputedRef<LogSource[]>
    activeLogSourceIndex?: Ref<number>

    /** When true (default), command input and quick actions are hidden. */
    readonly?: boolean | Ref<boolean>
    sendCommand?: (cmd: string) => void
    showCommandInput?: boolean | Ref<boolean>
    disableCommandInput?: boolean | Ref<boolean>
    disableCommandInputTooltip?: string | Ref<string | undefined>
    quickCommands?: ConsoleQuickCommand[] | Ref<ConsoleQuickCommand[]>

    /** Optional remote connection banner (omitted for local instances). */
    connectionState?: Ref<ConsoleConnectionState>
    connectionMessage?: Ref<string | undefined>
    onReconnect?: () => void | Promise<void>

    /** Optional upward historical log pagination. */
    hasMoreHistory?: Ref<boolean>
    loadingHistory?: Ref<boolean>
    onLoadOlderLogs?: () => Promise<void>
    viewingHistory?: Ref<boolean>
    historyPageNumber?: Ref<number>
    onLoadNewerLogs?: () => Promise<void>
    onReturnToLive?: () => void

    loading?: Ref<boolean>

    onClear?: () => void
    clearDisabled?: Ref<boolean>
    clearDisabledTooltip?: string | Ref<string | undefined>
    onDelete?: () => Promise<void>
    onExportLog?: (() => Promise<void>) | Ref<(() => Promise<void>) | undefined>
    deleteDisabled?: Ref<boolean>
    deleteDisabledTooltip?: string | Ref<string | undefined>

    shareDisabled?: Ref<boolean>
    /** Optional custom content builder for log sharing (e.g. sanitized VPS export). */
    prepareShareContent?: () => Promise<string> | string

    emptyStateType?: 'server' | 'instance'

    localCrashAnalysis?: Ref<LocalCrashAnalysis | null>
    crashAnalysisLoading?: Ref<boolean>
    onExportCrashContext?: () => Promise<void>
}

export const [injectConsoleManager, provideConsoleManager] = createContext<ConsoleManagerContext>(
    'ConsolePageLayout',
    'consoleManagerContext',
)
