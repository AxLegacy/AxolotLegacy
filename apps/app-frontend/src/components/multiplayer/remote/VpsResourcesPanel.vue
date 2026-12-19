<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import {
    CheckIcon,
    FileArchiveIcon,
    FolderOpenIcon,
    FolderUpIcon,
    GlobeIcon,
    InfoIcon,
    PackageIcon,
    RefreshCwIcon,
    SearchIcon,
    TrashIcon,
    XIcon,
} from '@modrinth/assets'
import {
    Admonition,
    Button,
    commonMessages,
    defineMessages,
    EmptyState,
    injectFileDrop,
    injectNotificationManager,
    LoadingIndicator,
    NewModal,
    StyledInput,
    TagItem,
    Toggle,
    useFormatBytes,
    useVIntl,
} from '@modrinth/ui'
import { open } from '@tauri-apps/plugin-dialog'
import { computed, onMounted, onUnmounted, reactive, ref, watch } from 'vue'

import { errorText } from '@/helpers/error-text'
import { vpsApi, type VpsInstanceData, type VpsModEntry, type VpsWorldEntry } from '@/helpers/vps'
import { containsRemoteModpack } from '@/helpers/vps-modpack-drop'

import VpsFilesPanel from './VpsFilesPanel.vue'
import VpsModsPanel from './VpsModsPanel.vue'

type ResourceSubTab = 'mods' | 'datapacks' | 'worlds' | 'files'

const props = defineProps<{
    instance: VpsInstanceData
    isRunning: boolean
}>()

const emit = defineEmits<{
    updated: [instance: VpsInstanceData]
}>()

const { formatMessage } = useVIntl()
const formatBytes = useFormatBytes()
const { addNotification } = injectNotificationManager()
const fileDrop = injectFileDrop(null)

const supportsMods = computed(() =>
    ['fabric', 'forge', 'neoforge', 'quilt'].includes(props.instance.serverType.toLowerCase()),
)

const activeSubTab = ref<ResourceSubTab>(supportsMods.value ? 'mods' : 'datapacks')

watch(supportsMods, (allowed) => {
    if (!allowed && activeSubTab.value === 'mods') {
        activeSubTab.value = 'datapacks'
    }
})

// --- Datapacks state ---
const datapacks = ref<VpsModEntry[]>([])
const loadingDatapacks = ref(false)
const uploadingDatapacks = ref(false)
const draggingDatapacks = ref(false)
const datapackSearch = ref('')
const datapackError = ref<string | null>(null)
const togglingDatapacks = reactive<Record<string, boolean>>({})
const deleteDatapackModal = ref<InstanceType<typeof NewModal> | null>(null)
const pendingDeleteDatapack = ref<VpsModEntry | null>(null)

// --- Worlds state ---
const worlds = ref<VpsWorldEntry[]>([])
const loadingWorlds = ref(false)
const worldError = ref<string | null>(null)
const busyWorldName = ref<string | null>(null)
const deleteWorldModal = ref<InstanceType<typeof NewModal> | null>(null)
const pendingDeleteWorld = ref<VpsWorldEntry | null>(null)

let unlistenDrop: (() => void) | null = null
let isDisposed = false
let dropRegisterToken = 0

const messages = defineMessages({
    remoteNotice: {
        id: 'app.vps.resources.remote-notice',
        defaultMessage:
            'Files reside on the remote VPS host. Names, sizes, and timestamps are listed via SFTP without parsing local mod metadata.',
    },
    subTabMods: { id: 'app.vps.resources.tab.mods', defaultMessage: 'Mods' },
    subTabDatapacks: { id: 'app.vps.resources.tab.datapacks', defaultMessage: 'Data Packs' },
    subTabWorlds: { id: 'app.vps.resources.tab.worlds', defaultMessage: 'Worlds' },
    subTabFiles: { id: 'app.vps.resources.tab.files', defaultMessage: 'All Files' },
    dpSearch: {
        id: 'app.vps.datapacks.search',
        defaultMessage: 'Search data packs by filename',
    },
    dpUpload: { id: 'app.vps.datapacks.upload', defaultMessage: 'Upload .zip data packs' },
    dpRefresh: { id: 'app.vps.mods.refresh', defaultMessage: 'Refresh' },
    dpCount: {
        id: 'app.vps.datapacks.count',
        defaultMessage: '{total} data packs ({enabled} enabled)',
    },
    dpEmptyHeading: {
        id: 'app.vps.datapacks.empty-heading',
        defaultMessage: 'No data packs in active world yet',
    },
    dpEmptyDesc: {
        id: 'app.vps.datapacks.empty-desc',
        defaultMessage:
            'Upload .zip data pack files or install them from the Community Resources tab.',
    },
    dpDropHint: {
        id: 'app.vps.datapacks.drop-hint',
        defaultMessage: 'Drop .zip data pack files here to upload to the active world via SFTP',
    },
    dpOnlyZipWarning: {
        id: 'app.vps.datapacks.only-zip-warning',
        defaultMessage: 'Only .zip or .zip.disabled data pack files are supported',
    },
    dpUploadedTitle: {
        id: 'app.vps.datapacks.uploaded-title',
        defaultMessage: 'Uploaded {count} data pack(s) via SFTP',
    },
    dpDeleteTitle: {
        id: 'app.vps.datapacks.delete-title',
        defaultMessage: 'Delete remote data pack?',
    },
    dpDeleteBody: {
        id: 'app.vps.datapacks.delete-body',
        defaultMessage:
            'Permanently delete "{filename}" from the active world\'s datapacks/ directory?',
    },
    disabledTag: { id: 'app.vps.mods.disabled-tag', defaultMessage: 'Disabled' },
    worldsEmptyHeading: {
        id: 'app.vps.worlds.empty-heading',
        defaultMessage: 'No world saves found yet',
    },
    worldsEmptyDesc: {
        id: 'app.vps.worlds.empty-desc',
        defaultMessage:
            'Start the server once to generate a default world, or install a community map from the Community Resources tab.',
    },
    worldActiveTag: { id: 'app.vps.worlds.active-tag', defaultMessage: 'Active' },
    worldDatapackCount: {
        id: 'app.vps.worlds.datapack-count',
        defaultMessage: '{count} data pack(s)',
    },
    worldActivateBtn: {
        id: 'app.vps.worlds.activate',
        defaultMessage: 'Set as active world',
    },
    worldActivatedToast: {
        id: 'app.vps.worlds.activated-toast',
        defaultMessage: 'Switched level-name to "{world}" (restart server to take effect)',
    },
    worldDeleteTitle: {
        id: 'app.vps.worlds.delete-title',
        defaultMessage: 'Delete remote world save?',
    },
    worldDeleteBody: {
        id: 'app.vps.worlds.delete-body',
        defaultMessage:
            'Permanently delete world directory "{world}" and all its chunks from the VPS? This cannot be undone.',
    },
    worldActiveDeleteHint: {
        id: 'app.vps.worlds.cannot-delete-active',
        defaultMessage: 'Switch to another active world before deleting this save',
    },
    worldRunningDeleteHint: {
        id: 'app.vps.worlds.cannot-delete-running',
        defaultMessage: 'Stop the server before deleting any world save',
    },
})

const filteredDatapacks = computed(() => {
    const q = datapackSearch.value.trim().toLocaleLowerCase()
    if (!q) return datapacks.value
    return datapacks.value.filter((d) => d.filename.toLocaleLowerCase().includes(q))
})

const enabledDatapackCount = computed(() => datapacks.value.filter((d) => d.enabled).length)

async function refreshDatapacks(preserveError = false) {
    loadingDatapacks.value = true
    if (!preserveError) {
        datapackError.value = null
    }
    try {
        datapacks.value = await vpsApi.listDatapacks(props.instance.id)
    } catch (error) {
        if (!preserveError) {
            datapackError.value = errorText(error)
        }
    } finally {
        loadingDatapacks.value = false
    }
}

async function handleToggleDatapack(item: VpsModEntry, nextEnabled: boolean) {
    togglingDatapacks[item.filename] = true
    try {
        const updated = await vpsApi.toggleDatapack(props.instance.id, item.filename, nextEnabled)
        const idx = datapacks.value.findIndex((d) => d.filename === item.filename)
        if (idx >= 0) datapacks.value[idx] = updated
    } catch (error) {
        addNotification({ type: 'error', title: errorText(error) })
        await refreshDatapacks()
    } finally {
        togglingDatapacks[item.filename] = false
    }
}

async function uploadLocalDatapacks(paths: string[]) {
    const zipPaths = paths.filter((p) => {
        const lower = p.toLocaleLowerCase()
        return lower.endsWith('.zip') || lower.endsWith('.zip.disabled')
    })
    if (zipPaths.length === 0) {
        addNotification({
            type: 'warning',
            title: formatMessage(messages.dpOnlyZipWarning),
        })
        return
    }
    uploadingDatapacks.value = true
    datapackError.value = null
    let failed = false
    try {
        const uploaded = await vpsApi.uploadDatapacks(props.instance.id, zipPaths)
        addNotification({
            type: 'success',
            title: formatMessage(messages.dpUploadedTitle, { count: uploaded.length }),
        })
    } catch (error) {
        failed = true
        datapackError.value = errorText(error)
    } finally {
        await refreshDatapacks(failed)
        uploadingDatapacks.value = false
    }
}

async function handlePickDatapacks() {
    try {
        const picked = await open({
            multiple: true,
            filters: [{ name: 'Minecraft Data Pack (.zip)', extensions: ['zip'] }],
        })
        const paths = Array.isArray(picked) ? picked : picked ? [picked] : []
        if (paths.length > 0) {
            await uploadLocalDatapacks(paths)
        }
    } catch (error) {
        addNotification({ type: 'error', title: errorText(error) })
    }
}

function askDeleteDatapack(item: VpsModEntry) {
    pendingDeleteDatapack.value = item
    deleteDatapackModal.value?.show()
}

async function confirmDeleteDatapack() {
    if (!pendingDeleteDatapack.value) return
    const target = pendingDeleteDatapack.value
    try {
        await vpsApi.deleteDatapack(props.instance.id, target.filename)
        datapacks.value = datapacks.value.filter((d) => d.filename !== target.filename)
        deleteDatapackModal.value?.hide()
        pendingDeleteDatapack.value = null
    } catch (error) {
        addNotification({ type: 'error', title: errorText(error) })
    }
}

async function refreshWorlds() {
    loadingWorlds.value = true
    worldError.value = null
    try {
        worlds.value = await vpsApi.listWorlds(props.instance.id)
    } catch (error) {
        worldError.value = errorText(error)
    } finally {
        loadingWorlds.value = false
    }
}

async function handleActivateWorld(world: VpsWorldEntry) {
    busyWorldName.value = world.name
    try {
        const updated = await vpsApi.activateWorld(props.instance.id, world.name)
        emit('updated', updated)
        addNotification({
            type: 'success',
            title: formatMessage(messages.worldActivatedToast, { world: world.name }),
        })
        await refreshWorlds()
    } catch (error) {
        addNotification({ type: 'error', title: errorText(error) })
    } finally {
        busyWorldName.value = null
    }
}

function askDeleteWorld(world: VpsWorldEntry) {
    if (world.active || props.isRunning) return
    pendingDeleteWorld.value = world
    deleteWorldModal.value?.show()
}

async function confirmDeleteWorld() {
    if (!pendingDeleteWorld.value || props.isRunning) return
    const target = pendingDeleteWorld.value
    busyWorldName.value = target.name
    try {
        await vpsApi.deleteWorld(props.instance.id, target.name)
        worlds.value = worlds.value.filter((w) => w.name !== target.name)
        deleteWorldModal.value?.hide()
        pendingDeleteWorld.value = null
    } catch (error) {
        addNotification({ type: 'error', title: errorText(error) })
    } finally {
        busyWorldName.value = null
    }
}

watch(
    activeSubTab,
    (tab) => {
        if (tab === 'datapacks') void refreshDatapacks()
        if (tab === 'worlds') void refreshWorlds()
    },
    { immediate: true },
)

onMounted(async () => {
    const token = ++dropRegisterToken
    try {
        if (!fileDrop) return
        const unlisten = await fileDrop.listenNativeFileDrop(async (event) => {
            if (isDisposed || token !== dropRegisterToken || activeSubTab.value !== 'datapacks') {
                return
            }
            if (event.type === 'enter' || event.type === 'over') {
                draggingDatapacks.value = true
            } else if (event.type === 'leave') {
                draggingDatapacks.value = false
            } else if (event.type === 'drop') {
                draggingDatapacks.value = false
                if (event.paths.length > 0) {
                    const instanceId = props.instance.id
                    const handledByImport = await containsRemoteModpack(event.paths).catch(
                        () => true,
                    )
                    if (
                        !handledByImport &&
                        !isDisposed &&
                        token === dropRegisterToken &&
                        activeSubTab.value === 'datapacks' &&
                        props.instance.id === instanceId &&
                        !uploadingDatapacks.value
                    ) {
                        await uploadLocalDatapacks(event.paths)
                    }
                }
            }
        })
        if (isDisposed || token !== dropRegisterToken) {
            unlisten()
            return
        }
        unlistenDrop = unlisten
    } catch {
        // Non-Tauri environment fallback
    }
})

onUnmounted(() => {
    isDisposed = true
    dropRegisterToken += 1
    draggingDatapacks.value = false
    unlistenDrop?.()
    unlistenDrop = null
})
</script>

<template>
    <div class="flex min-h-0 flex-1 flex-col gap-3">
        <!-- Sub-navigation & remote metadata disclaimer -->
        <div
            class="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-solid border-surface-4 bg-surface-2 px-3 py-2"
        >
            <div class="flex flex-wrap items-center gap-1.5">
                <Button
                    v-if="supportsMods"
                    :type="activeSubTab === 'mods' ? 'highlight' : 'quiet'"
                    size="sm"
                    @click="activeSubTab = 'mods'"
                >
                    <PackageIcon />
                    {{ formatMessage(messages.subTabMods) }}
                </Button>
                <Button
                    :type="activeSubTab === 'datapacks' ? 'highlight' : 'quiet'"
                    size="sm"
                    @click="activeSubTab = 'datapacks'"
                >
                    <FileArchiveIcon />
                    {{ formatMessage(messages.subTabDatapacks) }}
                </Button>
                <Button
                    :type="activeSubTab === 'worlds' ? 'highlight' : 'quiet'"
                    size="sm"
                    @click="activeSubTab = 'worlds'"
                >
                    <GlobeIcon />
                    {{ formatMessage(messages.subTabWorlds) }}
                </Button>
                <Button
                    :type="activeSubTab === 'files' ? 'highlight' : 'quiet'"
                    size="sm"
                    @click="activeSubTab = 'files'"
                >
                    <FolderOpenIcon />
                    {{ formatMessage(messages.subTabFiles) }}
                </Button>
            </div>

            <div class="flex items-center gap-1.5 text-xs text-[var(--color-text-tertiary)]">
                <InfoIcon class="size-3.5 shrink-0" />
                <span>{{ formatMessage(messages.remoteNotice) }}</span>
            </div>
        </div>

        <!-- Sub-tab 1: Mods -->
        <VpsModsPanel v-if="supportsMods && activeSubTab === 'mods'" :instance-id="instance.id" />

        <!-- Sub-tab 2: Datapacks -->
        <div
            v-else-if="activeSubTab === 'datapacks'"
            class="flex min-h-0 flex-1 flex-col gap-3 rounded-xl border border-solid p-3 transition-colors"
            :class="
                draggingDatapacks ? 'border-brand bg-surface-3' : 'border-surface-4 bg-surface-2'
            "
        >
            <div class="flex flex-wrap items-center justify-between gap-2">
                <StyledInput
                    v-model="datapackSearch"
                    :icon="SearchIcon"
                    :placeholder="formatMessage(messages.dpSearch)"
                    wrapper-class="flex-1 min-w-[200px]"
                    clearable
                />
                <div class="flex items-center gap-2">
                    <span class="text-xs text-[var(--color-text-tertiary)]">
                        {{
                            formatMessage(messages.dpCount, {
                                total: datapacks.length,
                                enabled: enabledDatapackCount,
                            })
                        }}
                    </span>
                    <Button
                        type="quiet"
                        size="sm"
                        :disabled="loadingDatapacks"
                        @click="refreshDatapacks"
                    >
                        <RefreshCwIcon :class="{ 'animate-spin': loadingDatapacks }" />
                        {{ formatMessage(messages.dpRefresh) }}
                    </Button>
                    <Button
                        type="colored"
                        color="brand"
                        size="sm"
                        :loading="uploadingDatapacks"
                        @click="handlePickDatapacks"
                    >
                        <FolderUpIcon />
                        {{ formatMessage(messages.dpUpload) }}
                    </Button>
                </div>
            </div>

            <Admonition v-if="datapackError" type="critical" :header="datapackError" />

            <div
                v-if="loadingDatapacks && datapacks.length === 0"
                class="flex flex-1 items-center justify-center py-8"
            >
                <LoadingIndicator />
            </div>

            <EmptyState
                v-else-if="datapacks.length === 0"
                type="empty"
                :heading="formatMessage(messages.dpEmptyHeading)"
                :description="formatMessage(messages.dpEmptyDesc)"
            >
                <template #actions>
                    <Button
                        type="colored"
                        color="brand"
                        :loading="uploadingDatapacks"
                        @click="handlePickDatapacks"
                    >
                        <FolderUpIcon />
                        {{ formatMessage(messages.dpUpload) }}
                    </Button>
                </template>
            </EmptyState>

            <div v-else class="flex min-h-0 flex-1 flex-col gap-1.5 overflow-y-auto pr-1">
                <div
                    v-for="dp in filteredDatapacks"
                    :key="dp.filename"
                    class="flex items-center justify-between gap-3 rounded-lg border border-solid border-surface-4 bg-surface-3 px-3 py-2"
                >
                    <div class="flex min-w-0 flex-1 items-center gap-2.5">
                        <FileArchiveIcon
                            class="size-4 shrink-0 text-[var(--color-text-tertiary)]"
                        />
                        <span
                            class="truncate font-mono text-sm"
                            :class="
                                dp.enabled
                                    ? 'text-[var(--color-text-primary)]'
                                    : 'line-through text-[var(--color-text-tertiary)]'
                            "
                        >
                            {{ dp.filename }}
                        </span>
                        <TagItem v-if="!dp.enabled" as="span">
                            {{ formatMessage(messages.disabledTag) }}
                        </TagItem>
                    </div>

                    <div class="flex shrink-0 items-center gap-3">
                        <span class="font-mono text-xs text-[var(--color-text-tertiary)]">
                            {{ formatBytes(dp.sizeBytes) }}
                        </span>
                        <Toggle
                            :model-value="dp.enabled"
                            :disabled="!!togglingDatapacks[dp.filename]"
                            @update:model-value="(val) => handleToggleDatapack(dp, Boolean(val))"
                        />
                        <Button
                            type="quiet"
                            color="red"
                            size="sm"
                            icon-only
                            :aria-label="formatMessage(commonMessages.deleteLabel)"
                            @click="askDeleteDatapack(dp)"
                        >
                            <TrashIcon />
                        </Button>
                    </div>
                </div>
            </div>

            <div class="text-center text-xs text-[var(--color-text-tertiary)]">
                {{ formatMessage(messages.dpDropHint) }}
            </div>
        </div>

        <!-- Sub-tab 3: Worlds -->
        <div
            v-else-if="activeSubTab === 'worlds'"
            class="flex min-h-0 flex-1 flex-col gap-3 rounded-xl border border-solid border-surface-4 bg-surface-2 p-3"
        >
            <div class="flex items-center justify-between gap-2">
                <span class="text-xs font-medium text-[var(--color-text-tertiary)]">
                    {{ instance.workDir }}
                </span>
                <Button type="quiet" size="sm" :disabled="loadingWorlds" @click="refreshWorlds">
                    <RefreshCwIcon :class="{ 'animate-spin': loadingWorlds }" />
                    {{ formatMessage(messages.dpRefresh) }}
                </Button>
            </div>

            <Admonition v-if="worldError" type="critical" :header="worldError" />

            <div
                v-if="loadingWorlds && worlds.length === 0"
                class="flex flex-1 items-center justify-center py-8"
            >
                <LoadingIndicator />
            </div>

            <EmptyState
                v-else-if="worlds.length === 0"
                type="empty"
                :heading="formatMessage(messages.worldsEmptyHeading)"
                :description="formatMessage(messages.worldsEmptyDesc)"
            />

            <div v-else class="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto pr-1">
                <div
                    v-for="world in worlds"
                    :key="world.name"
                    class="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-solid border-surface-4 bg-surface-3 px-3.5 py-2.5"
                >
                    <div class="flex min-w-0 flex-1 items-center gap-2.5">
                        <GlobeIcon class="size-4 shrink-0 text-[var(--color-text-tertiary)]" />
                        <span
                            class="truncate font-mono text-sm font-semibold text-[var(--color-text-primary)]"
                        >
                            {{ world.name }}
                        </span>
                        <TagItem v-if="world.active" as="span">
                            {{ formatMessage(messages.worldActiveTag) }}
                        </TagItem>
                        <span class="text-xs text-[var(--color-text-tertiary)]">
                            {{
                                formatMessage(messages.worldDatapackCount, {
                                    count: world.datapackCount,
                                })
                            }}
                        </span>
                    </div>

                    <div class="flex shrink-0 items-center gap-2">
                        <Button
                            v-if="!world.active"
                            type="outlined"
                            size="sm"
                            :loading="busyWorldName === world.name"
                            @click="handleActivateWorld(world)"
                        >
                            <CheckIcon />
                            {{ formatMessage(messages.worldActivateBtn) }}
                        </Button>
                        <Button
                            v-tooltip="
                                world.active
                                    ? formatMessage(messages.worldActiveDeleteHint)
                                    : isRunning
                                      ? formatMessage(messages.worldRunningDeleteHint)
                                      : undefined
                            "
                            type="quiet"
                            color="red"
                            size="sm"
                            icon-only
                            :disabled="world.active || isRunning || busyWorldName === world.name"
                            :aria-label="formatMessage(commonMessages.deleteLabel)"
                            @click="askDeleteWorld(world)"
                        >
                            <TrashIcon />
                        </Button>
                    </div>
                </div>
            </div>
        </div>

        <!-- Sub-tab 4: All Instance Files (reusing @modrinth/ui FilePageLayout + Monaco Editor) -->
        <VpsFilesPanel
            v-else
            :instance-id="instance.id"
            :work-dir="instance.workDir"
            :is-running="isRunning"
        />

        <!-- Delete Datapack confirmation -->
        <NewModal
            ref="deleteDatapackModal"
            :header="formatMessage(messages.dpDeleteTitle)"
            fade="danger"
            max-width="460px"
        >
            <p v-if="pendingDeleteDatapack" class="m-0 text-sm text-[var(--color-text-default)]">
                {{
                    formatMessage(messages.dpDeleteBody, {
                        filename: pendingDeleteDatapack.filename,
                    })
                }}
            </p>
            <template #actions>
                <div class="flex justify-end gap-2">
                    <Button type="outlined" @click="deleteDatapackModal?.hide()">
                        <XIcon />
                        {{ formatMessage(commonMessages.cancelButton) }}
                    </Button>
                    <Button type="colored" color="red" @click="confirmDeleteDatapack">
                        <TrashIcon />
                        {{ formatMessage(commonMessages.deleteLabel) }}
                    </Button>
                </div>
            </template>
        </NewModal>

        <!-- Delete World confirmation -->
        <NewModal
            ref="deleteWorldModal"
            :header="formatMessage(messages.worldDeleteTitle)"
            fade="danger"
            max-width="460px"
        >
            <p v-if="pendingDeleteWorld" class="m-0 text-sm text-[var(--color-text-default)]">
                {{
                    formatMessage(messages.worldDeleteBody, {
                        world: pendingDeleteWorld.name,
                    })
                }}
            </p>
            <template #actions>
                <div class="flex justify-end gap-2">
                    <Button type="outlined" @click="deleteWorldModal?.hide()">
                        <XIcon />
                        {{ formatMessage(commonMessages.cancelButton) }}
                    </Button>
                    <Button type="colored" color="red" @click="confirmDeleteWorld">
                        <TrashIcon />
                        {{ formatMessage(commonMessages.deleteLabel) }}
                    </Button>
                </div>
            </template>
        </NewModal>
    </div>
</template>
