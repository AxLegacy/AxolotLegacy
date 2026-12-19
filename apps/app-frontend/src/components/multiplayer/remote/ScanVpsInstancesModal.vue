<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import { FolderSearchIcon, PlusIcon, RefreshCwIcon, SearchIcon, XIcon } from '@modrinth/assets'
import {
    Admonition,
    Button,
    Checkbox,
    Combobox,
    commonMessages,
    defineMessages,
    EmptyState,
    injectNotificationManager,
    LoadingIndicator,
    NewModal,
    StyledInput,
    TagItem,
    useVIntl,
} from '@modrinth/ui'
import { computed, reactive, ref } from 'vue'

import { errorText } from '@/helpers/error-text'
import {
    vpsApi,
    type VpsDiscoveredInstance,
    type VpsInstanceData,
    type VpsJavaRuntime,
} from '@/helpers/vps'

interface ImportDraft {
    selected: boolean
    name: string
    serverType: string
    gameVersion: string
    jarName: string
    javaPath: string
    memoryMb: string
    port: string
}

const props = defineProps<{
    nodeId: string
    runtimes: VpsJavaRuntime[]
}>()

const emit = defineEmits<{
    imported: [instances: VpsInstanceData[]]
}>()

const { formatMessage } = useVIntl()
const { addNotification } = injectNotificationManager()

const modal = ref<InstanceType<typeof NewModal> | null>(null)
const scanning = ref(false)
const probingCustom = ref(false)
const importing = ref(false)
const scanError = ref<string | null>(null)
const customPathInput = ref('')
const candidates = ref<VpsDiscoveredInstance[]>([])
const drafts = reactive<Record<string, ImportDraft>>({})

const messages = defineMessages({
    title: {
        id: 'app.vps.scan.title',
        defaultMessage: 'Scan & Import Existing Remote Instances',
    },
    manualPlaceholder: {
        id: 'app.vps.scan.manual-placeholder',
        defaultMessage: 'Or enter an absolute VPS directory path (e.g. /opt/mc-server)',
    },
    probeBtn: { id: 'app.vps.scan.probe-btn', defaultMessage: 'Probe Path' },
    rescanBtn: { id: 'app.vps.scan.rescan-btn', defaultMessage: 'Rescan' },
    scanningLabel: {
        id: 'app.vps.scan.scanning',
        defaultMessage: 'Scanning running Java processes and common server directories...',
    },
    emptyHeading: {
        id: 'app.vps.scan.empty-heading',
        defaultMessage: 'No Minecraft server directories found automatically',
    },
    emptyDesc: {
        id: 'app.vps.scan.empty-desc',
        defaultMessage:
            'If your server is stored in a custom location, enter its absolute path above to probe and import it.',
    },
    manualNotFound: {
        id: 'app.vps.scan.manual-not-found',
        defaultMessage: 'No valid directory found at "{path}".',
    },
    tagManaged: { id: 'app.vps.scan.tag.managed', defaultMessage: 'Managed' },
    tagRunning: { id: 'app.vps.scan.tag.running', defaultMessage: 'Running externally' },
    tagReadonly: { id: 'app.vps.scan.tag.readonly', defaultMessage: 'Read-only' },
    tagFromProcess: { id: 'app.vps.scan.tag.from-process', defaultMessage: 'From live process' },
    fieldName: { id: 'app.vps.scan.field.name', defaultMessage: 'Instance Name' },
    fieldType: { id: 'app.vps.scan.field.type', defaultMessage: 'Server Core' },
    fieldVersion: { id: 'app.vps.scan.field.version', defaultMessage: 'Minecraft Version' },
    fieldVersionPlaceholder: {
        id: 'app.vps.scan.field.version-placeholder',
        defaultMessage: 'e.g. 1.21.4 or 26.1.2',
    },
    fieldJar: { id: 'app.vps.scan.field.jar', defaultMessage: 'Launch JAR / Script' },
    fieldJava: { id: 'app.vps.scan.field.java', defaultMessage: 'Java Runtime' },
    fieldMemory: { id: 'app.vps.scan.field.memory', defaultMessage: 'Memory (MB)' },
    fieldPort: { id: 'app.vps.scan.field.port', defaultMessage: 'Port' },
    noJavaHint: {
        id: 'app.vps.scan.no-java-hint',
        defaultMessage:
            'Install or detect a Java runtime on this VPS first (or enter a Java path).',
    },
    importBtn: {
        id: 'app.vps.scan.import-btn',
        defaultMessage: 'Import Selected ({count})',
    },
    importedSuccess: {
        id: 'app.vps.scan.imported-success',
        defaultMessage: 'Imported {count} remote server instance(s)',
    },
    importedReadonlyTitle: {
        id: 'app.vps.scan.imported-readonly-title',
        defaultMessage: 'Imported in read-only monitoring mode',
    },
    importedReadonlyBody: {
        id: 'app.vps.scan.imported-readonly-body',
        defaultMessage:
            '{count} imported instance(s) belong to another Linux user or are running externally. You can view live status and logs, while power control and file edits require write/process permission on the VPS.',
    },
    partialError: {
        id: 'app.vps.scan.partial-error',
        defaultMessage: 'Failed to import "{name}": {reason}',
    },
})

const serverTypeOptions = [
    { value: 'vanilla', label: 'Vanilla' },
    { value: 'paper', label: 'Paper / Spigot / Purpur' },
    { value: 'fabric', label: 'Fabric' },
    { value: 'forge', label: 'Forge' },
    { value: 'neoforge', label: 'NeoForge' },
]

function defaultJavaForCandidate(candidate: VpsDiscoveredInstance): string {
    if (candidate.detectedJavaPath) return candidate.detectedJavaPath
    const sorted = [...props.runtimes].sort((a, b) => b.majorVersion - a.majorVersion)
    return sorted[0]?.javaPath ?? '/usr/bin/java'
}

function javaOptionsFor(candidate: VpsDiscoveredInstance) {
    const opts = props.runtimes.map((rt) => ({
        value: rt.javaPath,
        label: `Java ${rt.majorVersion} (${rt.vendor ?? rt.version}) — ${rt.javaPath}`,
    }))
    if (candidate.detectedJavaPath && !opts.some((o) => o.value === candidate.detectedJavaPath)) {
        opts.unshift({
            value: candidate.detectedJavaPath,
            label: `${candidate.detectedJavaPath} (Process)`,
        })
    }
    if (opts.length === 0) {
        opts.push({ value: '/usr/bin/java', label: '/usr/bin/java' })
    }
    return opts
}

function jarOptionsFor(candidate: VpsDiscoveredInstance) {
    const unique = Array.from(new Set([...candidate.jarCandidates, candidate.suggestedJar])).filter(
        Boolean,
    )
    return unique.map((jar) => ({ value: jar, label: jar }))
}

function ensureDraft(candidate: VpsDiscoveredInstance, autoSelect: boolean) {
    if (!drafts[candidate.workDir]) {
        drafts[candidate.workDir] = {
            selected: autoSelect && !candidate.alreadyManaged,
            name: candidate.suggestedName,
            serverType: candidate.serverType || 'vanilla',
            gameVersion: candidate.gameVersion ?? '',
            jarName: candidate.suggestedJar,
            javaPath: defaultJavaForCandidate(candidate),
            memoryMb: String(candidate.detectedMemoryMb ?? 4096),
            port: String(candidate.port || 25565),
        }
    } else if (candidate.alreadyManaged) {
        drafts[candidate.workDir].selected = false
    }
}

async function runAutoScan() {
    scanning.value = true
    scanError.value = null
    try {
        const found = await vpsApi.scanInstances(props.nodeId)
        candidates.value = found
        for (const item of found) {
            ensureDraft(item, false)
        }
    } catch (error) {
        scanError.value = errorText(error)
    } finally {
        scanning.value = false
    }
}

async function handleProbeCustomPath() {
    const target = customPathInput.value.trim()
    if (!target) return
    probingCustom.value = true
    scanError.value = null
    try {
        const found = await vpsApi.scanInstances(props.nodeId, [target])
        if (found.length === 0) {
            scanError.value = formatMessage(messages.manualNotFound, { path: target })
            return
        }
        for (const item of found) {
            const existingIdx = candidates.value.findIndex((c) => c.workDir === item.workDir)
            if (existingIdx >= 0) {
                candidates.value[existingIdx] = item
            } else {
                candidates.value.unshift(item)
            }
            ensureDraft(item, true)
            if (!item.alreadyManaged && drafts[item.workDir]) {
                drafts[item.workDir].selected = true
            }
        }
        customPathInput.value = ''
    } catch (error) {
        scanError.value = errorText(error)
    } finally {
        probingCustom.value = false
    }
}

const selectedCandidates = computed(() =>
    candidates.value.filter((c) => !c.alreadyManaged && drafts[c.workDir]?.selected),
)

const canImport = computed(() => {
    if (importing.value || selectedCandidates.value.length === 0) return false
    return selectedCandidates.value.every((c) => {
        const d = drafts[c.workDir]
        if (!d) return false
        const mem = Number(d.memoryMb)
        const port = Number(d.port)
        return (
            d.jarName.trim().length > 0 &&
            d.javaPath.trim().startsWith('/') &&
            Number.isFinite(mem) &&
            mem >= 256 &&
            mem <= 131072 &&
            Number.isFinite(port) &&
            port >= 1 &&
            port <= 65535
        )
    })
})

async function handleImportSelected() {
    if (!canImport.value) return
    importing.value = true
    scanError.value = null
    const imported: VpsInstanceData[] = []
    let readonlyOrExternalCount = 0
    const failures: string[] = []

    try {
        for (const item of selectedCandidates.value) {
            const d = drafts[item.workDir]
            if (!d) continue
            try {
                const created = await vpsApi.importInstance({
                    nodeId: props.nodeId,
                    workDir: item.workDir,
                    name: d.name.trim() || item.suggestedName,
                    serverType: d.serverType || 'vanilla',
                    gameVersion: d.gameVersion.trim() || 'unknown',
                    jarName: d.jarName.trim(),
                    javaPath: d.javaPath.trim(),
                    memoryMb: Math.round(Number(d.memoryMb) || 4096),
                    port: Math.round(Number(d.port) || 25565),
                })
                imported.push(created)
                if (!item.writable || item.runningExternally) {
                    readonlyOrExternalCount += 1
                }
                item.alreadyManaged = true
                d.selected = false
            } catch (error) {
                failures.push(
                    formatMessage(messages.partialError, {
                        name: d.name.trim() || item.suggestedName,
                        reason: errorText(error),
                    }),
                )
            }
        }

        if (imported.length > 0) {
            emit('imported', imported)
            addNotification({
                type: 'success',
                title: formatMessage(messages.importedSuccess, { count: imported.length }),
            })
            if (readonlyOrExternalCount > 0) {
                addNotification({
                    type: 'warning',
                    title: formatMessage(messages.importedReadonlyTitle),
                    text: formatMessage(messages.importedReadonlyBody, {
                        count: readonlyOrExternalCount,
                    }),
                })
            }
        }
        if (failures.length > 0) {
            scanError.value = failures.join('\n')
        } else if (imported.length > 0) {
            modal.value?.hide()
        }
    } finally {
        importing.value = false
    }
}

function show() {
    scanError.value = null
    customPathInput.value = ''
    candidates.value = []
    for (const k of Object.keys(drafts)) {
        Reflect.deleteProperty(drafts, k)
    }
    modal.value?.show()
    void runAutoScan()
}

function hide() {
    modal.value?.hide()
}

defineExpose({ show, hide })
</script>

<template>
    <NewModal
        ref="modal"
        :header="formatMessage(messages.title)"
        max-width="760px"
        :closable="!importing"
        :close-on-click-outside="!importing"
    >
        <div class="flex flex-col gap-4">
            <!-- Manual directory probe + Rescan toolbar -->
            <div class="flex flex-wrap items-center gap-2">
                <StyledInput
                    v-model="customPathInput"
                    :icon="SearchIcon"
                    :placeholder="formatMessage(messages.manualPlaceholder)"
                    wrapper-class="flex-1 min-w-[240px]"
                    clearable
                    :disabled="probingCustom || importing"
                    @keydown.enter="handleProbeCustomPath"
                />
                <Button
                    type="outlined"
                    size="sm"
                    :loading="probingCustom"
                    :disabled="!customPathInput.trim() || importing"
                    @click="handleProbeCustomPath"
                >
                    <FolderSearchIcon />
                    {{ formatMessage(messages.probeBtn) }}
                </Button>
                <Button
                    type="quiet"
                    size="sm"
                    :disabled="scanning || importing"
                    @click="runAutoScan"
                >
                    <RefreshCwIcon :class="{ 'animate-spin': scanning }" />
                    {{ formatMessage(messages.rescanBtn) }}
                </Button>
            </div>

            <Admonition v-if="scanError" type="critical" :header="scanError" />

            <Admonition
                v-if="runtimes.length === 0 && candidates.length > 0"
                type="warning"
                :header="formatMessage(messages.noJavaHint)"
            />

            <div
                v-if="scanning && candidates.length === 0"
                class="flex flex-col items-center justify-center gap-3 py-10 text-sm text-[var(--color-text-tertiary)]"
            >
                <LoadingIndicator />
                <span>{{ formatMessage(messages.scanningLabel) }}</span>
            </div>

            <EmptyState
                v-else-if="candidates.length === 0"
                type="empty"
                :heading="formatMessage(messages.emptyHeading)"
                :description="formatMessage(messages.emptyDesc)"
            />

            <div v-else class="flex max-h-[55vh] flex-col gap-2.5 overflow-y-auto pr-1">
                <div
                    v-for="item in candidates"
                    :key="item.workDir"
                    class="flex flex-col gap-3 rounded-xl border border-solid p-3 transition-colors"
                    :class="
                        drafts[item.workDir]?.selected
                            ? 'border-brand bg-surface-3'
                            : 'border-surface-4 bg-surface-2'
                    "
                >
                    <div class="flex flex-wrap items-center justify-between gap-2">
                        <div class="flex min-w-0 flex-1 items-center gap-2.5">
                            <Checkbox
                                :model-value="!!drafts[item.workDir]?.selected"
                                :disabled="item.alreadyManaged || importing"
                                @update:model-value="
                                    (val) => {
                                        if (drafts[item.workDir]) {
                                            drafts[item.workDir].selected = Boolean(val)
                                        }
                                    }
                                "
                            />
                            <div class="flex min-w-0 flex-col">
                                <span
                                    class="truncate text-sm font-semibold text-[var(--color-text-primary)]"
                                >
                                    {{ drafts[item.workDir]?.name || item.suggestedName }}
                                </span>
                                <span
                                    class="truncate font-mono text-xs text-[var(--color-text-tertiary)]"
                                >
                                    {{ item.workDir }}
                                </span>
                            </div>
                        </div>

                        <div class="flex flex-wrap items-center gap-1.5">
                            <TagItem as="span">{{ item.serverType }}</TagItem>
                            <TagItem v-if="item.gameVersion" as="span">{{
                                item.gameVersion
                            }}</TagItem>
                            <TagItem v-if="item.alreadyManaged" as="span">
                                {{ formatMessage(messages.tagManaged) }}
                            </TagItem>
                            <TagItem v-if="item.runningExternally" as="span">
                                {{ formatMessage(messages.tagRunning) }}
                            </TagItem>
                            <TagItem v-else-if="item.sourceHint === 'running_process'" as="span">
                                {{ formatMessage(messages.tagFromProcess) }}
                            </TagItem>
                            <TagItem v-if="!item.writable" as="span">
                                {{ formatMessage(messages.tagReadonly) }}
                            </TagItem>
                        </div>
                    </div>

                    <!-- Editable import details when selected -->
                    <div
                        v-if="drafts[item.workDir]?.selected && !item.alreadyManaged"
                        class="grid grid-cols-1 gap-2.5 border-0 border-t border-solid border-surface-4 pt-3 sm:grid-cols-2"
                    >
                        <div class="flex flex-col gap-1">
                            <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                                formatMessage(messages.fieldName)
                            }}</label>
                            <StyledInput
                                v-model="drafts[item.workDir].name"
                                :disabled="importing"
                            />
                        </div>

                        <div class="flex flex-col gap-1">
                            <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                                formatMessage(messages.fieldType)
                            }}</label>
                            <Combobox
                                v-model="drafts[item.workDir].serverType"
                                :options="serverTypeOptions"
                                :disabled="importing"
                            />
                        </div>

                        <div class="flex flex-col gap-1">
                            <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                                formatMessage(messages.fieldVersion)
                            }}</label>
                            <StyledInput
                                v-model="drafts[item.workDir].gameVersion"
                                :placeholder="formatMessage(messages.fieldVersionPlaceholder)"
                                :disabled="importing"
                            />
                        </div>

                        <div class="flex flex-col gap-1">
                            <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                                formatMessage(messages.fieldJar)
                            }}</label>
                            <Combobox
                                v-if="jarOptionsFor(item).length > 0"
                                v-model="drafts[item.workDir].jarName"
                                :options="jarOptionsFor(item)"
                                :disabled="importing"
                            />
                            <StyledInput
                                v-else
                                v-model="drafts[item.workDir].jarName"
                                :disabled="importing"
                            />
                        </div>

                        <div class="flex flex-col gap-1 sm:col-span-2">
                            <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                                formatMessage(messages.fieldJava)
                            }}</label>
                            <Combobox
                                v-model="drafts[item.workDir].javaPath"
                                :options="javaOptionsFor(item)"
                                :disabled="importing"
                            />
                        </div>

                        <div class="flex flex-col gap-1">
                            <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                                formatMessage(messages.fieldMemory)
                            }}</label>
                            <StyledInput
                                v-model="drafts[item.workDir].memoryMb"
                                type="number"
                                :disabled="importing"
                            />
                        </div>

                        <div class="flex flex-col gap-1">
                            <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                                formatMessage(messages.fieldPort)
                            }}</label>
                            <StyledInput
                                v-model="drafts[item.workDir].port"
                                type="number"
                                :disabled="importing"
                            />
                        </div>
                    </div>
                </div>
            </div>
        </div>

        <template #actions>
            <div class="flex justify-end gap-2">
                <Button type="outlined" :disabled="importing" @click="hide">
                    <XIcon />
                    {{ formatMessage(commonMessages.cancelButton) }}
                </Button>
                <Button
                    type="colored"
                    color="brand"
                    :loading="importing"
                    :disabled="!canImport"
                    @click="handleImportSelected"
                >
                    <PlusIcon />
                    {{ formatMessage(messages.importBtn, { count: selectedCandidates.length }) }}
                </Button>
            </div>
        </template>
    </NewModal>
</template>
