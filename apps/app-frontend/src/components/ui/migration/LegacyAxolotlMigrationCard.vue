<!-- SPDX-FileCopyrightText: 2026 AxLegacy Community -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import {
    CheckIcon,
    FolderOpenIcon,
    ImportIcon,
    IssuesIcon,
    RefreshCwIcon,
    SpinnerIcon,
} from '@modrinth/assets'
import { Button, Checkbox, Chips, defineMessages, useVIntl } from '@modrinth/ui'
import { open } from '@tauri-apps/plugin-dialog'
import { computed, onMounted, onUnmounted, ref } from 'vue'

import { errorText } from '@/helpers/error-text'
import {
    type AccentToneChoice,
    type ConflictPolicy,
    detectLegacySource,
    dismissPendingLegacyImport,
    formatByteSize,
    inspectLegacyMigration,
    type LegacyMigrationInspection,
    type LegacyMigrationProgressEvent,
    type LegacyMigrationReport,
    type LegacySourceDetection,
    type MigrationDomain,
    onLegacyMigrationProgress,
    requiredDiskBytesWithMargin,
    runLegacyMigration,
} from '@/helpers/legacy-migration'

const props = withDefaults(
    defineProps<{
        /** `oobe` hides until detected or opened; `settings` is always visible. */
        mode?: 'oobe' | 'settings'
        /** Override macOS detection in tests. */
        isMacOs?: boolean
    }>(),
    {
        mode: 'oobe',
        isMacOs: undefined,
    },
)

const emit = defineEmits<{
    (event: 'completed', report: LegacyMigrationReport): void
}>()

const { formatMessage } = useVIntl()

const messages = defineMessages({
    title: {
        id: 'app.legacy-migration.title',
        defaultMessage: 'Migrate from Axolotl Launcher (v1)',
    },
    description: {
        id: 'app.legacy-migration.description',
        defaultMessage:
            'Bring over your settings, appearance, theme packs, AI providers, skins, favorites, sync config, and instances from an upstream Axolotl Launcher installation. Accounts are skipped so you can sign in cleanly.',
    },
    detectedBanner: {
        id: 'app.legacy-migration.detected-banner',
        defaultMessage: 'Found upstream Axolotl Launcher data at {path}.',
    },
    detectedInstallDirLabel: {
        id: 'app.legacy-migration.detected-install-dir',
        defaultMessage: 'Detected installation: {path}',
    },
    contentDirLabel: {
        id: 'app.legacy-migration.content-dir',
        defaultMessage: 'Instances & files directory: {path}',
    },
    openWizard: {
        id: 'app.legacy-migration.open-wizard',
        defaultMessage: 'Review & import',
    },
    dismiss: {
        id: 'app.legacy-migration.dismiss',
        defaultMessage: 'Dismiss',
    },
    chooseFolder: {
        id: 'app.legacy-migration.choose-folder',
        defaultMessage: 'Choose data folder',
    },
    chooseFolderTitle: {
        id: 'app.legacy-migration.choose-folder.title',
        defaultMessage: 'Select upstream Axolotl Launcher data folder',
    },
    rescan: {
        id: 'app.legacy-migration.rescan',
        defaultMessage: 'Rescan',
    },
    inspecting: {
        id: 'app.legacy-migration.inspecting',
        defaultMessage: 'Inspecting upstream Axolotl Launcher data…',
    },
    processRunningWarning: {
        id: 'app.legacy-migration.warning.process-running',
        defaultMessage:
            'Upstream Axolotl Launcher appears to be running. Please close it before migrating so files and databases are read consistently.',
    },
    closeUpstreamTip: {
        id: 'app.legacy-migration.tip.close-upstream',
        defaultMessage:
            'Tip: Close the original Axolotl Launcher before starting migration to avoid reading incomplete files.',
    },
    diskSummary: {
        id: 'app.legacy-migration.disk-summary',
        defaultMessage:
            'Estimated copy: {needed} (1.1x safety margin: {required}) · Available: {available}',
    },
    diskInsufficient: {
        id: 'app.legacy-migration.disk-insufficient',
        defaultMessage:
            'Not enough free space on the target drive ({available} available, need at least {required}). Uncheck large items such as instances or local servers, or change your launcher data directory first.',
    },
    domainsTitle: {
        id: 'app.legacy-migration.domains.title',
        defaultMessage: 'Choose what to import',
    },
    domainCoreSettings: {
        id: 'app.legacy-migration.domain.core_settings',
        defaultMessage: 'Core settings (downloads, proxy, CurseForge, network)',
    },
    domainAppearance: {
        id: 'app.legacy-migration.domain.appearance',
        defaultMessage: 'Appearance, home layout & custom background',
    },
    domainThemePacks: {
        id: 'app.legacy-migration.domain.theme_packs',
        defaultMessage: 'Installed theme packs',
    },
    domainAiProviders: {
        id: 'app.legacy-migration.domain.ai_providers',
        defaultMessage: 'AI providers & models',
    },
    domainTranslation: {
        id: 'app.legacy-migration.domain.translation',
        defaultMessage: 'Translation settings',
    },
    domainSkins: {
        id: 'app.legacy-migration.domain.skins',
        defaultMessage: 'Saved skins & offline skin bindings',
    },
    domainFavorites: {
        id: 'app.legacy-migration.domain.favorites',
        defaultMessage: 'Favorites & favorite groups',
    },
    domainSyncConfig: {
        id: 'app.legacy-migration.domain.sync_config',
        defaultMessage: 'Cross-instance sync configuration',
    },
    domainJavaRuntimes: {
        id: 'app.legacy-migration.domain.java_runtimes',
        defaultMessage: 'Java runtimes & default versions',
    },
    domainPlaytimeRecords: {
        id: 'app.legacy-migration.domain.playtime_records',
        defaultMessage: 'Playtime history',
    },
    domainInstances: {
        id: 'app.legacy-migration.domain.instances',
        defaultMessage: 'Instances, groups & linked .minecraft folders',
    },
    domainLocalServers: {
        id: 'app.legacy-migration.domain.local_servers',
        defaultMessage: 'Local servers',
    },
    domainBackupSettings: {
        id: 'app.legacy-migration.domain.backup_settings',
        defaultMessage: 'Backup repository path',
    },
    tonePromptTitle: {
        id: 'app.legacy-migration.tone.title',
        defaultMessage: 'Upstream uses its default accent color',
    },
    tonePromptDesc: {
        id: 'app.legacy-migration.tone.description',
        defaultMessage:
            'Your original launcher used the default accent tone. Would you like to switch to Axolotl Legacy Gold or keep the original tone?',
    },
    toneUseLegacy: {
        id: 'app.legacy-migration.tone.use-legacy',
        defaultMessage: 'Use Axolotl Legacy Gold (Recommended)',
    },
    toneKeepSource: {
        id: 'app.legacy-migration.tone.keep-source',
        defaultMessage: 'Keep original accent tone',
    },
    aiPreviewTitle: {
        id: 'app.legacy-migration.ai.preview-title',
        defaultMessage: 'AI provider migration plan',
    },
    aiConvertNote: {
        id: 'app.legacy-migration.ai.convert-note',
        defaultMessage:
            'Providers not built into Axolotl Legacy will be imported as Custom providers:',
    },
    aiActionCustom: {
        id: 'app.legacy-migration.ai.action.custom',
        defaultMessage: 'Convert to Custom provider',
    },
    aiActionNeedsEndpoint: {
        id: 'app.legacy-migration.ai.action.needs-endpoint',
        defaultMessage: 'Convert to Custom (disabled until endpoint is filled)',
    },
    aiActionSkipOauth: {
        id: 'app.legacy-migration.ai.action.skip-oauth',
        defaultMessage: 'Skipped (OAuth — sign in again)',
    },
    macosKeychainHint: {
        id: 'app.legacy-migration.ai.macos-keychain-hint',
        defaultMessage:
            'macOS may prompt you to allow reading API keys from the original Axolotl Launcher Keychain entry after you start migration.',
    },
    dangerZoneTitle: {
        id: 'app.legacy-migration.danger-zone.title',
        defaultMessage: 'Advanced / high-risk settings detected',
    },
    dangerZoneCheckbox: {
        id: 'app.legacy-migration.danger-zone.checkbox',
        defaultMessage:
            'Also import launch hooks, custom environment variables, JVM args, and relaxed network/scheme flags',
    },
    conflictPolicyLabel: {
        id: 'app.legacy-migration.conflict-policy.label',
        defaultMessage: 'If an item already exists',
    },
    conflictMerge: {
        id: 'app.legacy-migration.conflict-policy.merge',
        defaultMessage: 'Merge & keep existing',
    },
    conflictOverwrite: {
        id: 'app.legacy-migration.conflict-policy.overwrite',
        defaultMessage: 'Overwrite with imported',
    },
    startMigration: {
        id: 'app.legacy-migration.start',
        defaultMessage: 'Start migration',
    },
    migrating: {
        id: 'app.legacy-migration.migrating',
        defaultMessage: 'Migrating ({completed}/{total})…',
    },
    completedTitle: {
        id: 'app.legacy-migration.completed.title',
        defaultMessage: 'Migration finished',
    },
    completedSummary: {
        id: 'app.legacy-migration.completed.summary',
        defaultMessage: '{succeeded} domains migrated, {failed} failed.',
    },
    convertedAiSummary: {
        id: 'app.legacy-migration.completed.converted-ai',
        defaultMessage: '{name} -> Custom provider ({endpoint})',
    },
    translationReboundTag: {
        id: 'app.legacy-migration.completed.translation-rebound',
        defaultMessage: 'Translation rebound',
    },
})

const DOMAIN_LABELS: Record<MigrationDomain, (typeof messages)[keyof typeof messages]> = {
    core_settings: messages.domainCoreSettings,
    appearance: messages.domainAppearance,
    theme_packs: messages.domainThemePacks,
    ai_providers: messages.domainAiProviders,
    translation: messages.domainTranslation,
    skins: messages.domainSkins,
    favorites: messages.domainFavorites,
    sync_config: messages.domainSyncConfig,
    java_runtimes: messages.domainJavaRuntimes,
    playtime_records: messages.domainPlaytimeRecords,
    instances: messages.domainInstances,
    local_servers: messages.domainLocalServers,
    backup_settings: messages.domainBackupSettings,
}

const TONE_OPTIONS: AccentToneChoice[] = ['use_legacy_default', 'keep_source_tone']
const CONFLICT_OPTIONS: ConflictPolicy[] = ['merge_keep_existing', 'overwrite']

const detection = ref<LegacySourceDetection | null>(null)
const expanded = ref(props.mode === 'settings')
const dismissed = ref(false)
const sourcePath = ref<string | null>(null)
const inspecting = ref(false)
const inspectError = ref<string | null>(null)
const inspection = ref<LegacyMigrationInspection | null>(null)

const selectedDomains = ref<Set<MigrationDomain>>(new Set())
const accentToneChoice = ref<AccentToneChoice>('use_legacy_default')
const conflictPolicy = ref<ConflictPolicy>('merge_keep_existing')
const includeDangerZone = ref(false)

const running = ref(false)
const progress = ref<LegacyMigrationProgressEvent | null>(null)
const runError = ref<string | null>(null)
const report = ref<LegacyMigrationReport | null>(null)
let unlistenProgress: (() => void) | null = null

const isMac = computed(() => {
    if (typeof props.isMacOs === 'boolean') return props.isMacOs
    return (
        typeof navigator !== 'undefined' && /mac/i.test(navigator.platform || navigator.userAgent)
    )
})

const visible = computed(() => {
    if (props.mode === 'settings') return true
    if (dismissed.value) return false
    return Boolean(detection.value?.recommendedPath || sourcePath.value || report.value)
})

const availableDomains = computed(
    () => inspection.value?.domains.filter((entry) => entry.available) ?? [],
)

const selectedCopyBytes = computed(() =>
    availableDomains.value
        .filter((entry) => selectedDomains.value.has(entry.domain))
        .reduce((sum, entry) => sum + entry.estimatedBytes, 0),
)

const requiredCopyBytes = computed(() => requiredDiskBytesWithMargin(selectedCopyBytes.value))

const insufficientDiskSpace = computed(() => {
    const avail = inspection.value?.targetAvailableBytes
    if (avail === null || avail === undefined) return false
    return requiredCopyBytes.value > avail
})

const showToneChoice = computed(
    () =>
        Boolean(inspection.value?.appearanceTone.isUpstreamDefaultTone) &&
        selectedDomains.value.has('appearance'),
)

const convertedOrSkippedAi = computed(
    () =>
        inspection.value?.aiProviders.filter(
            (provider) =>
                provider.action === 'convert_to_custom' ||
                provider.action === 'convert_to_custom_needs_endpoint' ||
                provider.action === 'skip_unsupported_auth',
        ) ?? [],
)

const showMacosKeychainHint = computed(
    () =>
        isMac.value &&
        selectedDomains.value.has('ai_providers') &&
        Boolean(inspection.value?.aiProviders.some((p) => p.expectsApiKey)),
)

const canStart = computed(
    () =>
        !running.value &&
        !inspecting.value &&
        Boolean(inspection.value) &&
        selectedDomains.value.size > 0 &&
        !insufficientDiskSpace.value,
)

onMounted(async () => {
    unlistenProgress = await onLegacyMigrationProgress((evt) => {
        progress.value = evt
    }).catch(() => null)

    const detected = await detectLegacySource()
    detection.value = detected
    if (detected.recommendedPath) {
        sourcePath.value = detected.recommendedPath
        if (detected.autoExpand || props.mode === 'settings') {
            expanded.value = true
            await runInspect(detected.recommendedPath)
        }
    }
})

onUnmounted(() => {
    unlistenProgress?.()
    unlistenProgress = null
})

async function openAndInspect() {
    expanded.value = true
    if (sourcePath.value && !inspection.value && !inspecting.value) {
        await runInspect(sourcePath.value)
    }
}

async function dismissBanner() {
    dismissed.value = true
    try {
        await dismissPendingLegacyImport()
    } catch {
        // Best effort cleanup.
    }
}

async function pickFolder() {
    const choice = await open({
        multiple: false,
        directory: true,
        title: formatMessage(messages.chooseFolderTitle),
    })
    if (typeof choice === 'string' && choice.trim()) {
        sourcePath.value = choice
        expanded.value = true
        await runInspect(choice)
    }
}

async function runInspect(path: string) {
    inspecting.value = true
    inspectError.value = null
    report.value = null
    runError.value = null
    try {
        const result = await inspectLegacyMigration(path)
        inspection.value = result
        selectedDomains.value = new Set(
            result.domains.filter((d) => d.available && d.defaultSelected).map((d) => d.domain),
        )
        accentToneChoice.value = 'use_legacy_default'
        includeDangerZone.value = false
    } catch (error) {
        inspection.value = null
        inspectError.value = errorText(error)
    } finally {
        inspecting.value = false
    }
}

function toggleDomain(domain: MigrationDomain, checked: boolean) {
    const next = new Set(selectedDomains.value)
    if (checked) next.add(domain)
    else next.delete(domain)
    selectedDomains.value = next
}

function toneLabel(choice: AccentToneChoice) {
    return formatMessage(
        choice === 'use_legacy_default' ? messages.toneUseLegacy : messages.toneKeepSource,
    )
}

function conflictLabel(policy: ConflictPolicy) {
    return formatMessage(
        policy === 'merge_keep_existing' ? messages.conflictMerge : messages.conflictOverwrite,
    )
}

async function executeMigration() {
    if (!canStart.value || !sourcePath.value) return
    running.value = true
    runError.value = null
    progress.value = null
    try {
        const result = await runLegacyMigration({
            sourceDir: sourcePath.value,
            selectedDomains: [...selectedDomains.value],
            conflictPolicy: conflictPolicy.value,
            accentToneChoice: accentToneChoice.value,
            includeDangerZoneSettings: includeDangerZone.value,
        })
        report.value = result
        emit('completed', result)
    } catch (error) {
        runError.value = errorText(error)
    } finally {
        running.value = false
    }
}
</script>

<template>
    <section
        v-if="visible"
        class="flex flex-col gap-4 rounded-[var(--radius-lg)] border border-solid border-surface-4 bg-surface-3 p-4"
        data-testid="legacy-migration-card"
    >
        <div class="flex flex-wrap items-start justify-between gap-3">
            <div class="flex min-w-0 flex-1 flex-col gap-1">
                <h2 class="m-0 text-base font-semibold text-[var(--color-text-primary)]">
                    {{ formatMessage(messages.title) }}
                </h2>
                <p class="m-0 text-sm text-[var(--color-text-tertiary)]">
                    {{ formatMessage(messages.description) }}
                </p>
            </div>
            <div class="flex shrink-0 flex-wrap gap-2">
                <Button v-if="!expanded" type="colored" color="brand" @click="openAndInspect">
                    <ImportIcon />
                    {{ formatMessage(messages.openWizard) }}
                </Button>
                <Button
                    v-if="mode === 'oobe' && !running && !report"
                    type="quiet"
                    @click="dismissBanner"
                >
                    {{ formatMessage(messages.dismiss) }}
                </Button>
            </div>
        </div>

        <p
            v-if="!expanded && sourcePath"
            class="m-0 truncate text-xs text-[var(--color-text-tertiary)]"
            :title="sourcePath"
        >
            {{ formatMessage(messages.detectedBanner, { path: sourcePath }) }}
        </p>

        <template v-if="expanded">
            <div class="flex flex-wrap items-center gap-2">
                <span
                    v-if="sourcePath"
                    class="min-w-0 flex-1 truncate rounded-[var(--radius-sm)] bg-surface-2 px-3 py-1.5 text-xs text-[var(--color-secondary)]"
                    :title="sourcePath"
                >
                    {{ sourcePath }}
                </span>
                <Button :disabled="running || inspecting" @click="pickFolder">
                    <FolderOpenIcon />
                    {{ formatMessage(messages.chooseFolder) }}
                </Button>
                <Button
                    v-if="sourcePath"
                    :disabled="running || inspecting"
                    @click="runInspect(sourcePath)"
                >
                    <RefreshCwIcon />
                    {{ formatMessage(messages.rescan) }}
                </Button>
            </div>

            <div
                v-if="
                    detection?.detectedInstallDir ||
                    (inspection && inspection.sourceContentDir !== inspection.sourceDir)
                "
                class="flex flex-col gap-1 text-xs text-[var(--color-text-tertiary)]"
            >
                <span
                    v-if="detection?.detectedInstallDir"
                    class="truncate"
                    :title="detection.detectedInstallDir"
                    data-testid="legacy-detected-install-dir"
                >
                    {{
                        formatMessage(messages.detectedInstallDirLabel, {
                            path: detection.detectedInstallDir,
                        })
                    }}
                </span>
                <span
                    v-if="inspection && inspection.sourceContentDir !== inspection.sourceDir"
                    class="truncate"
                    :title="inspection.sourceContentDir"
                    data-testid="legacy-content-dir"
                >
                    {{
                        formatMessage(messages.contentDirLabel, {
                            path: inspection.sourceContentDir,
                        })
                    }}
                </span>
            </div>

            <p
                v-if="inspecting"
                class="m-0 flex items-center gap-2 text-sm text-[var(--color-text-tertiary)]"
            >
                <SpinnerIcon class="size-4 animate-spin" />
                {{ formatMessage(messages.inspecting) }}
            </p>

            <p
                v-if="inspectError"
                class="m-0 rounded-[var(--radius-sm)] bg-surface-2 px-3 py-2 text-sm text-[var(--color-red)]"
                role="alert"
            >
                {{ inspectError }}
            </p>

            <template v-if="inspection && !report">
                <div
                    v-if="inspection.sourceProcessRunning"
                    class="flex items-start gap-2 rounded-[var(--radius-sm)] border border-solid border-[var(--color-orange)] bg-surface-2 px-3 py-2 text-sm text-[var(--color-orange)]"
                    role="alert"
                    data-testid="legacy-process-running-warning"
                >
                    <IssuesIcon class="mt-0.5 size-4 shrink-0" />
                    <span>{{ formatMessage(messages.processRunningWarning) }}</span>
                </div>
                <p v-else class="m-0 text-xs text-[var(--color-text-tertiary)]">
                    {{ formatMessage(messages.closeUpstreamTip) }}
                </p>

                <div
                    v-for="(notice, idx) in inspection.warnings.filter(
                        (w) => w.code !== 'source_process_running',
                    )"
                    :key="idx"
                    class="rounded-[var(--radius-sm)] bg-surface-2 px-3 py-2 text-xs text-[var(--color-orange)]"
                >
                    {{ notice.message }}
                </div>

                <!-- Disk space check (1.1x safety margin) -->
                <div
                    v-if="inspection.targetAvailableBytes !== null"
                    class="rounded-[var(--radius-sm)] px-3 py-2 text-xs"
                    :class="
                        insufficientDiskSpace
                            ? 'border border-solid border-[var(--color-red)] bg-surface-2 text-[var(--color-red)]'
                            : 'bg-surface-2 text-[var(--color-text-tertiary)]'
                    "
                    data-testid="legacy-disk-check"
                >
                    <template v-if="insufficientDiskSpace">
                        {{
                            formatMessage(messages.diskInsufficient, {
                                available: formatByteSize(inspection.targetAvailableBytes),
                                required: formatByteSize(requiredCopyBytes),
                            })
                        }}
                    </template>
                    <template v-else>
                        {{
                            formatMessage(messages.diskSummary, {
                                needed: formatByteSize(selectedCopyBytes),
                                required: formatByteSize(requiredCopyBytes),
                                available: formatByteSize(inspection.targetAvailableBytes),
                            })
                        }}
                    </template>
                </div>

                <!-- Domain checkboxes -->
                <div class="flex flex-col gap-2">
                    <span class="text-sm font-semibold text-[var(--color-text-primary)]">
                        {{ formatMessage(messages.domainsTitle) }}
                    </span>
                    <div class="grid grid-cols-1 gap-2 sm:grid-cols-2">
                        <div
                            v-for="entry in availableDomains"
                            :key="entry.domain"
                            class="flex items-center justify-between gap-2 rounded-[var(--radius-sm)] bg-surface-2 px-3 py-2"
                        >
                            <Checkbox
                                :model-value="selectedDomains.has(entry.domain)"
                                :disabled="running"
                                :label="formatMessage(DOMAIN_LABELS[entry.domain])"
                                @update:model-value="
                                    (val: boolean) => toggleDomain(entry.domain, val)
                                "
                            />
                            <span class="shrink-0 text-xs text-[var(--color-text-tertiary)]">
                                <template v-if="entry.estimatedBytes > 0">
                                    {{ formatByteSize(entry.estimatedBytes) }}
                                </template>
                                <template v-else>
                                    {{ entry.itemCount }}
                                </template>
                            </span>
                        </div>
                    </div>
                </div>

                <!-- Default accent tone prompt -->
                <div
                    v-if="showToneChoice"
                    class="flex flex-col gap-2 rounded-[var(--radius-sm)] bg-surface-2 p-3"
                    data-testid="legacy-tone-choice"
                >
                    <span class="text-sm font-semibold text-[var(--color-text-primary)]">
                        {{ formatMessage(messages.tonePromptTitle) }}
                    </span>
                    <p class="m-0 text-xs text-[var(--color-text-tertiary)]">
                        {{ formatMessage(messages.tonePromptDesc) }}
                    </p>
                    <Chips
                        :model-value="accentToneChoice"
                        :items="TONE_OPTIONS"
                        :format-label="toneLabel"
                        :capitalize="false"
                        size="small"
                        hide-checkmark-icon
                        @update:model-value="
                            (val: AccentToneChoice | null | undefined) =>
                                val && (accentToneChoice = val)
                        "
                    />
                </div>

                <!-- AI conversion preview + macOS Keychain hint -->
                <div
                    v-if="
                        selectedDomains.has('ai_providers') &&
                        (convertedOrSkippedAi.length > 0 || showMacosKeychainHint)
                    "
                    class="flex flex-col gap-2 rounded-[var(--radius-sm)] bg-surface-2 p-3"
                    data-testid="legacy-ai-preview"
                >
                    <span class="text-sm font-semibold text-[var(--color-text-primary)]">
                        {{ formatMessage(messages.aiPreviewTitle) }}
                    </span>
                    <template v-if="convertedOrSkippedAi.length > 0">
                        <p class="m-0 text-xs text-[var(--color-text-tertiary)]">
                            {{ formatMessage(messages.aiConvertNote) }}
                        </p>
                        <ul
                            class="m-0 flex flex-col gap-1 pl-4 text-xs text-[var(--color-secondary)]"
                        >
                            <li
                                v-for="provider in convertedOrSkippedAi"
                                :key="provider.sourceProviderId"
                            >
                                <strong>{{ provider.displayName }}</strong
                                >:
                                <template v-if="provider.action === 'convert_to_custom'">
                                    {{ formatMessage(messages.aiActionCustom) }}
                                    ({{ provider.resolvedEndpoint }})
                                </template>
                                <template
                                    v-else-if="
                                        provider.action === 'convert_to_custom_needs_endpoint'
                                    "
                                >
                                    {{ formatMessage(messages.aiActionNeedsEndpoint) }}
                                </template>
                                <template v-else>
                                    {{ formatMessage(messages.aiActionSkipOauth) }}
                                </template>
                            </li>
                        </ul>
                    </template>
                    <p
                        v-if="showMacosKeychainHint"
                        class="m-0 text-xs text-[var(--color-orange)]"
                        data-testid="legacy-macos-keychain-hint"
                    >
                        {{ formatMessage(messages.macosKeychainHint) }}
                    </p>
                </div>

                <!-- DANGER_ZONE confirmation -->
                <div
                    v-if="
                        inspection.dangerZoneKeys.length > 0 && selectedDomains.has('core_settings')
                    "
                    class="flex flex-col gap-2 rounded-[var(--radius-sm)] bg-surface-2 p-3"
                    data-testid="legacy-danger-zone"
                >
                    <span class="text-sm font-semibold text-[var(--color-text-primary)]">
                        {{ formatMessage(messages.dangerZoneTitle) }}
                    </span>
                    <ul class="m-0 pl-4 text-xs text-[var(--color-text-tertiary)]">
                        <li v-for="entry in inspection.dangerZoneKeys" :key="entry.key">
                            <code>{{ entry.key }}</code
                            >: {{ entry.preview }}
                        </li>
                    </ul>
                    <Checkbox
                        v-model="includeDangerZone"
                        :disabled="running"
                        :label="formatMessage(messages.dangerZoneCheckbox)"
                    />
                </div>

                <!-- Conflict policy in settings mode -->
                <div v-if="mode === 'settings'" class="flex flex-wrap items-center gap-3">
                    <span class="text-xs font-medium text-[var(--color-secondary)]">
                        {{ formatMessage(messages.conflictPolicyLabel) }}
                    </span>
                    <Chips
                        :model-value="conflictPolicy"
                        :items="CONFLICT_OPTIONS"
                        :format-label="conflictLabel"
                        :capitalize="false"
                        size="small"
                        hide-checkmark-icon
                        @update:model-value="
                            (val: ConflictPolicy | null | undefined) =>
                                val && (conflictPolicy = val)
                        "
                    />
                </div>

                <p
                    v-if="runError"
                    class="m-0 rounded-[var(--radius-sm)] bg-surface-2 px-3 py-2 text-sm text-[var(--color-red)]"
                    role="alert"
                >
                    {{ runError }}
                </p>

                <div class="flex items-center gap-3">
                    <Button
                        type="colored"
                        color="brand"
                        :disabled="!canStart"
                        data-testid="legacy-start-migration"
                        @click="executeMigration"
                    >
                        <SpinnerIcon v-if="running" class="animate-spin" />
                        <ImportIcon v-else />
                        <template v-if="running && progress">
                            {{
                                formatMessage(messages.migrating, {
                                    completed: progress.completedDomains,
                                    total: progress.totalDomains,
                                })
                            }}
                        </template>
                        <template v-else>
                            {{ formatMessage(messages.startMigration) }}
                        </template>
                    </Button>
                </div>
            </template>

            <!-- Completion summary -->
            <div
                v-if="report"
                class="flex flex-col gap-2 rounded-[var(--radius-sm)] bg-surface-2 p-3"
                data-testid="legacy-migration-report"
            >
                <div class="flex items-center gap-2 text-sm font-semibold text-brand">
                    <CheckIcon class="size-4" />
                    <span>{{ formatMessage(messages.completedTitle) }}</span>
                </div>
                <p class="m-0 text-xs text-[var(--color-secondary)]">
                    {{
                        formatMessage(messages.completedSummary, {
                            succeeded: report.outcomes.filter(
                                (o) => o.status === 'succeeded' || o.status === 'partial',
                            ).length,
                            failed: report.outcomes.filter((o) => o.status === 'failed').length,
                        })
                    }}
                </p>
                <ul
                    v-if="report.convertedAiProviders.length > 0"
                    class="m-0 flex flex-col gap-1 pl-4 text-xs text-[var(--color-secondary)]"
                >
                    <li v-for="conv in report.convertedAiProviders" :key="conv.targetProviderId">
                        {{
                            formatMessage(messages.convertedAiSummary, {
                                name: conv.customName,
                                endpoint: conv.endpoint || '-',
                            })
                        }}
                        <span v-if="conv.translationRebound" class="ml-1 text-brand">
                            [{{ formatMessage(messages.translationReboundTag) }}]
                        </span>
                    </li>
                </ul>
                <ul
                    v-if="report.followUpNotices.length > 0"
                    class="m-0 flex flex-col gap-1 pl-4 text-xs text-[var(--color-orange)]"
                >
                    <li v-for="(notice, idx) in report.followUpNotices" :key="idx">
                        {{ notice }}
                    </li>
                </ul>
            </div>
        </template>
    </section>
</template>
