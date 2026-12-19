<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import {
    FolderUpIcon,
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
import { computed, onMounted, onUnmounted, reactive, ref } from 'vue'

import { errorText } from '@/helpers/error-text'
import { vpsApi, type VpsModEntry } from '@/helpers/vps'
import { containsRemoteModpack } from '@/helpers/vps-modpack-drop'

const props = defineProps<{
    instanceId: string
}>()

const { formatMessage } = useVIntl()
const formatBytes = useFormatBytes()
const { addNotification } = injectNotificationManager()
const fileDrop = injectFileDrop(null)

const mods = ref<VpsModEntry[]>([])
const loading = ref(true)
const uploading = ref(false)
const dragging = ref(false)
const errorMessage = ref<string | null>(null)
const searchQuery = ref('')
const togglingFiles = reactive<Record<string, boolean>>({})

const deleteModal = ref<InstanceType<typeof NewModal> | null>(null)
const pendingDelete = ref<VpsModEntry | null>(null)
let unlistenDrop: (() => void) | null = null
let isDisposed = false
let dropRegisterToken = 0

const messages = defineMessages({
    search: { id: 'app.vps.mods.search', defaultMessage: 'Search mods by filename' },
    upload: { id: 'app.vps.mods.upload', defaultMessage: 'Upload .jar mods' },
    refresh: { id: 'app.vps.mods.refresh', defaultMessage: 'Refresh' },
    dropHint: {
        id: 'app.vps.mods.drop-hint',
        defaultMessage: 'Drop .jar mod files anywhere here to upload via SFTP',
    },
    countSummary: {
        id: 'app.vps.mods.count',
        defaultMessage: '{total} mods ({enabled} enabled)',
    },
    emptyHeading: { id: 'app.vps.mods.empty-heading', defaultMessage: 'No mods in mods/ yet' },
    emptyDesc: {
        id: 'app.vps.mods.empty-desc',
        defaultMessage: 'Upload .jar files or drag and drop them here to install via SFTP.',
    },
    disabledTag: { id: 'app.vps.mods.disabled-tag', defaultMessage: 'Disabled' },
    deleteTitle: { id: 'app.vps.mods.delete-title', defaultMessage: 'Delete remote mod?' },
    deleteBody: {
        id: 'app.vps.mods.delete-body',
        defaultMessage: 'Permanently delete "{filename}" from the remote server mods/ directory?',
    },
    uploadedTitle: {
        id: 'app.vps.mods.uploaded-title',
        defaultMessage: 'Uploaded {count} mod(s) via SFTP',
    },
    onlyJarWarning: {
        id: 'app.vps.mods.only-jar-warning',
        defaultMessage: 'Only .jar or .jar.disabled files are supported',
    },
})

const filteredMods = computed(() => {
    const q = searchQuery.value.trim().toLocaleLowerCase()
    if (!q) return mods.value
    return mods.value.filter((m) => m.filename.toLocaleLowerCase().includes(q))
})

const enabledCount = computed(() => mods.value.filter((m) => m.enabled).length)

async function refresh(preserveError = false) {
    loading.value = true
    if (!preserveError) {
        errorMessage.value = null
    }
    try {
        mods.value = await vpsApi.listMods(props.instanceId)
    } catch (error) {
        if (!preserveError) {
            errorMessage.value = errorText(error)
        }
    } finally {
        loading.value = false
    }
}

async function handleToggle(mod: VpsModEntry, nextEnabled: boolean) {
    togglingFiles[mod.filename] = true
    try {
        const updated = await vpsApi.toggleMod(props.instanceId, mod.filename, nextEnabled)
        const idx = mods.value.findIndex((m) => m.filename === mod.filename)
        if (idx >= 0) mods.value[idx] = updated
    } catch (error) {
        addNotification({ type: 'error', title: errorText(error) })
        await refresh()
    } finally {
        togglingFiles[mod.filename] = false
    }
}

async function uploadLocalPaths(paths: string[]) {
    const jarPaths = paths.filter((p) => {
        const lower = p.toLocaleLowerCase()
        return lower.endsWith('.jar') || lower.endsWith('.jar.disabled')
    })
    if (jarPaths.length === 0) {
        addNotification({
            type: 'warning',
            title: formatMessage(messages.onlyJarWarning),
        })
        return
    }
    uploading.value = true
    errorMessage.value = null
    let failed = false
    try {
        const uploaded = await vpsApi.uploadMods(props.instanceId, jarPaths)
        addNotification({
            type: 'success',
            title: formatMessage(messages.uploadedTitle, { count: uploaded.length }),
        })
    } catch (error) {
        failed = true
        errorMessage.value = errorText(error)
    } finally {
        await refresh(failed)
        uploading.value = false
    }
}

async function handlePickUpload() {
    try {
        const picked = await open({
            multiple: true,
            filters: [{ name: 'Minecraft Mod (.jar)', extensions: ['jar'] }],
        })
        const paths = Array.isArray(picked) ? picked : picked ? [picked] : []
        if (paths.length > 0) {
            await uploadLocalPaths(paths)
        }
    } catch (error) {
        addNotification({ type: 'error', title: errorText(error) })
    }
}

function askDelete(mod: VpsModEntry) {
    pendingDelete.value = mod
    deleteModal.value?.show()
}

async function confirmDelete() {
    if (!pendingDelete.value) return
    const target = pendingDelete.value
    try {
        await vpsApi.deleteMod(props.instanceId, target.filename)
        mods.value = mods.value.filter((m) => m.filename !== target.filename)
        deleteModal.value?.hide()
        pendingDelete.value = null
    } catch (error) {
        addNotification({ type: 'error', title: errorText(error) })
    }
}

onMounted(async () => {
    const token = ++dropRegisterToken
    await refresh()
    if (isDisposed || token !== dropRegisterToken) return
    try {
        if (!fileDrop) return
        const unlisten = await fileDrop.listenNativeFileDrop(async (event) => {
            if (isDisposed || token !== dropRegisterToken) return
            if (event.type === 'enter' || event.type === 'over') {
                dragging.value = true
            } else if (event.type === 'leave') {
                dragging.value = false
            } else if (event.type === 'drop') {
                dragging.value = false
                if (event.paths.length > 0) {
                    const instanceId = props.instanceId
                    const handledByImport = await containsRemoteModpack(event.paths).catch(
                        () => true,
                    )
                    if (
                        !handledByImport &&
                        !isDisposed &&
                        token === dropRegisterToken &&
                        props.instanceId === instanceId &&
                        !uploading.value
                    ) {
                        await uploadLocalPaths(event.paths)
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
    dragging.value = false
    unlistenDrop?.()
    unlistenDrop = null
})
</script>

<template>
    <div
        class="flex min-h-0 flex-1 flex-col gap-3 rounded-xl border border-solid p-3 transition-colors"
        :class="dragging ? 'border-brand bg-surface-3' : 'border-surface-4 bg-surface-2'"
    >
        <div class="flex flex-wrap items-center justify-between gap-2">
            <StyledInput
                v-model="searchQuery"
                :icon="SearchIcon"
                :placeholder="formatMessage(messages.search)"
                wrapper-class="flex-1 min-w-[200px]"
                clearable
            />
            <div class="flex items-center gap-2">
                <span class="text-xs text-[var(--color-text-tertiary)]">
                    {{
                        formatMessage(messages.countSummary, {
                            total: mods.length,
                            enabled: enabledCount,
                        })
                    }}
                </span>
                <Button type="quiet" size="sm" :disabled="loading" @click="refresh">
                    <RefreshCwIcon :class="{ 'animate-spin': loading }" />
                    {{ formatMessage(messages.refresh) }}
                </Button>
                <Button
                    type="colored"
                    color="brand"
                    size="sm"
                    :loading="uploading"
                    @click="handlePickUpload"
                >
                    <FolderUpIcon />
                    {{ formatMessage(messages.upload) }}
                </Button>
            </div>
        </div>

        <Admonition v-if="errorMessage" type="critical" :header="errorMessage" />

        <div
            v-if="loading && mods.length === 0"
            class="flex flex-1 items-center justify-center py-8"
        >
            <LoadingIndicator />
        </div>

        <EmptyState
            v-else-if="mods.length === 0"
            type="empty"
            :heading="formatMessage(messages.emptyHeading)"
            :description="formatMessage(messages.emptyDesc)"
        >
            <template #actions>
                <Button type="colored" color="brand" :loading="uploading" @click="handlePickUpload">
                    <FolderUpIcon />
                    {{ formatMessage(messages.upload) }}
                </Button>
            </template>
        </EmptyState>

        <div v-else class="flex min-h-0 flex-1 flex-col gap-1.5 overflow-y-auto pr-1">
            <div
                v-for="mod in filteredMods"
                :key="mod.filename"
                class="flex items-center justify-between gap-3 rounded-lg border border-solid border-surface-4 bg-surface-3 px-3 py-2"
            >
                <div class="flex min-w-0 flex-1 items-center gap-2.5">
                    <PackageIcon class="size-4 shrink-0 text-[var(--color-text-tertiary)]" />
                    <span
                        class="truncate font-mono text-sm"
                        :class="
                            mod.enabled
                                ? 'text-[var(--color-text-primary)]'
                                : 'line-through text-[var(--color-text-tertiary)]'
                        "
                    >
                        {{ mod.filename }}
                    </span>
                    <TagItem v-if="!mod.enabled" as="span">
                        {{ formatMessage(messages.disabledTag) }}
                    </TagItem>
                </div>

                <div class="flex shrink-0 items-center gap-3">
                    <span class="font-mono text-xs text-[var(--color-text-tertiary)]">
                        {{ formatBytes(mod.sizeBytes) }}
                    </span>
                    <Toggle
                        :model-value="mod.enabled"
                        :disabled="!!togglingFiles[mod.filename]"
                        @update:model-value="(val) => handleToggle(mod, Boolean(val))"
                    />
                    <Button
                        type="quiet"
                        color="red"
                        size="sm"
                        icon-only
                        :aria-label="formatMessage(commonMessages.deleteLabel)"
                        @click="askDelete(mod)"
                    >
                        <TrashIcon />
                    </Button>
                </div>
            </div>
        </div>

        <div class="text-center text-xs text-[var(--color-text-tertiary)]">
            {{ formatMessage(messages.dropHint) }}
        </div>

        <NewModal
            ref="deleteModal"
            :header="formatMessage(messages.deleteTitle)"
            fade="danger"
            max-width="460px"
        >
            <p v-if="pendingDelete" class="m-0 text-sm text-[var(--color-text-default)]">
                {{ formatMessage(messages.deleteBody, { filename: pendingDelete.filename }) }}
            </p>
            <template #actions>
                <div class="flex justify-end gap-2">
                    <Button type="outlined" @click="deleteModal?.hide()">
                        <XIcon />
                        {{ formatMessage(commonMessages.cancelButton) }}
                    </Button>
                    <Button type="colored" color="red" @click="confirmDelete">
                        <TrashIcon />
                        {{ formatMessage(commonMessages.deleteLabel) }}
                    </Button>
                </div>
            </template>
        </NewModal>
    </div>
</template>
