<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import { FolderUpIcon } from '@modrinth/assets'
import type { EditingFile, FileItem } from '@modrinth/ui'
import {
    Admonition,
    Button,
    commonMessages,
    defineMessages,
    FilePageLayout,
    injectFileDrop,
    injectNotificationManager,
    provideFileManager,
    useVIntl,
} from '@modrinth/ui'
import { open, save } from '@tauri-apps/plugin-dialog'
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'

import { errorText } from '@/helpers/error-text'
import { createRequestGeneration } from '@/helpers/request-generation'
import { vpsApi } from '@/helpers/vps'
import { containsRemoteModpack } from '@/helpers/vps-modpack-drop'

const props = defineProps<{
    instanceId: string
    workDir: string
    isRunning: boolean
}>()

const { formatMessage } = useVIntl()
const { addNotification } = injectNotificationManager()

const messages = defineMessages({
    saveAs: { id: 'app.servers.files.save-as', defaultMessage: 'Save as...' },
    runningWarning: {
        id: 'app.vps.files.running-warning',
        defaultMessage:
            'Server is running. Editing or deleting active world/JAR files while running may cause corruption.',
    },
    binaryPreviewUnsupported: {
        id: 'app.vps.files.binary-preview-unsupported',
        defaultMessage:
            'Binary file preview is not available over remote SFTP. Use "Save as..." to download the file locally.',
    },
    downloadedTitle: {
        id: 'app.vps.files.downloaded',
        defaultMessage: 'Downloaded "{file}"',
    },
    uploadFiles: {
        id: 'app.vps.files.upload',
        defaultMessage: 'Upload files',
    },
    uploadedTitle: {
        id: 'app.vps.files.uploaded',
        defaultMessage: 'Uploaded {count} file(s)',
    },
    uploadFailed: {
        id: 'app.vps.files.upload-failed',
        defaultMessage: 'Failed to upload files',
    },
})

const items = ref<FileItem[]>([])
const loading = ref(true)
const uploading = ref(false)
const dragging = ref(false)
const error = ref<Error | null>(null)
const currentPath = ref('')
const editingFile = ref<EditingFile | null>(null)
const refreshRequests = createRequestGeneration()
const fileDrop = injectFileDrop(null)
let unlistenDrop: (() => void) | null = null
let isDisposed = false
let dropRegisterToken = 0

const basePath = computed(() => props.workDir)
const busyWarning = computed(() =>
    props.isRunning ? formatMessage(messages.runningWarning) : null,
)

function normalizeRel(path: string): string {
    return path.replace(/^\/+/, '').replace(/\/+$/, '')
}

async function refresh() {
    const requestedPath = normalizeRel(currentPath.value)
    const token = refreshRequests.begin(`${props.instanceId}\0${requestedPath}`)
    loading.value = true
    error.value = null
    try {
        const entries = await vpsApi.listInstanceFiles(props.instanceId, requestedPath)
        if (!refreshRequests.isCurrent(token, `${props.instanceId}\0${requestedPath}`)) return
        items.value = entries.map((entry) => ({
            name: entry.name,
            type: entry.type,
            path: entry.path,
            size: entry.sizeBytes,
            modified: entry.modifiedAt ?? 0,
            created: entry.modifiedAt ?? 0,
        }))
    } catch (e) {
        if (!refreshRequests.isCurrent(token, `${props.instanceId}\0${requestedPath}`)) return
        error.value = e instanceof Error ? e : new Error(errorText(e))
        items.value = []
    } finally {
        if (refreshRequests.isCurrent(token, `${props.instanceId}\0${requestedPath}`)) {
            loading.value = false
        }
    }
}

function navigateTo(path: string) {
    currentPath.value = normalizeRel(path)
    void refresh()
}

function startEditing(file: EditingFile) {
    editingFile.value = file
}

function stopEditing() {
    editingFile.value = null
}

function notifyFailure(label: string, e: unknown) {
    addNotification({
        title: label,
        text: errorText(e),
        type: 'error',
    })
}

async function handleCreateItem(name: string, type: 'file' | 'directory') {
    const targetPath = currentPath.value ? `${currentPath.value}/${name}` : name
    try {
        await vpsApi.createInstanceFile(props.instanceId, targetPath, type === 'directory')
        await refresh()
    } catch (e) {
        notifyFailure(formatMessage(commonMessages.createFailedLabel), e)
    }
}

async function handleRenameItem(path: string, newName: string) {
    const normalized = normalizeRel(path)
    const parentDir = normalized.includes('/')
        ? normalized.substring(0, normalized.lastIndexOf('/'))
        : ''
    const nextPath = parentDir ? `${parentDir}/${newName}` : newName
    try {
        await vpsApi.renameInstanceFile(props.instanceId, normalized, nextPath)
        await refresh()
    } catch (e) {
        notifyFailure(formatMessage(commonMessages.renameFailedLabel), e)
    }
}

async function handleMoveItem(source: string, destination: string) {
    try {
        await vpsApi.renameInstanceFile(
            props.instanceId,
            normalizeRel(source),
            normalizeRel(destination),
        )
        await refresh()
    } catch (e) {
        notifyFailure(formatMessage(commonMessages.moveFailedLabel), e)
    }
}

async function handleDeleteItem(path: string, recursive: boolean) {
    try {
        await vpsApi.deleteInstanceFile(props.instanceId, normalizeRel(path), recursive)
        await refresh()
    } catch (e) {
        notifyFailure(formatMessage(commonMessages.deleteFailedLabel), e)
    }
}

async function handleReadFile(path: string): Promise<string> {
    return await vpsApi.readInstanceTextFile(props.instanceId, normalizeRel(path))
}

async function handleReadFileAsBlob(_path: string): Promise<Blob> {
    throw new Error(formatMessage(messages.binaryPreviewUnsupported))
}

async function handleWriteFile(path: string, content: string) {
    await vpsApi.writeInstanceTextFile(props.instanceId, normalizeRel(path), content)
}

async function handleDownloadFile(path: string, fileName: string) {
    try {
        const outputPath = await save({ defaultPath: fileName })
        if (!outputPath) return
        await vpsApi.downloadInstanceFile(props.instanceId, normalizeRel(path), outputPath)
        addNotification({
            type: 'success',
            title: formatMessage(messages.downloadedTitle, { file: fileName }),
        })
    } catch (err) {
        addNotification({
            type: 'error',
            title: errorText(err),
        })
    }
}

async function uploadLocalPaths(paths: string[]) {
    if (paths.length === 0 || uploading.value) return
    uploading.value = true
    try {
        const uploaded = await vpsApi.uploadInstanceFiles(
            props.instanceId,
            normalizeRel(currentPath.value),
            paths,
        )
        addNotification({
            type: 'success',
            title: formatMessage(messages.uploadedTitle, { count: uploaded.length }),
        })
        await refresh()
    } catch (err) {
        notifyFailure(formatMessage(messages.uploadFailed), err)
    } finally {
        uploading.value = false
    }
}

async function handlePickUploadFiles() {
    if (uploading.value) return
    const selected = await open({ multiple: true, directory: false })
    if (!selected) return
    const paths = Array.isArray(selected) ? selected : [selected]
    await uploadLocalPaths(paths)
}

onMounted(async () => {
    const token = ++dropRegisterToken
    if (!fileDrop) return
    try {
        const unlisten = await fileDrop.listenNativeFileDrop(async (event) => {
            if (isDisposed || token !== dropRegisterToken || editingFile.value) return
            if (event.type === 'enter' || event.type === 'over') {
                dragging.value = true
            } else if (event.type === 'leave') {
                dragging.value = false
            } else if (event.type === 'drop') {
                dragging.value = false
                if (event.paths.length > 0) {
                    const instanceId = props.instanceId
                    const directory = currentPath.value
                    const handledByImport = await containsRemoteModpack(event.paths).catch(
                        () => true,
                    )
                    if (
                        !handledByImport &&
                        !isDisposed &&
                        token === dropRegisterToken &&
                        !editingFile.value &&
                        props.instanceId === instanceId &&
                        currentPath.value === directory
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

watch(
    () => props.instanceId,
    () => {
        refreshRequests.invalidate()
        currentPath.value = ''
        editingFile.value = null
        void refresh()
    },
    { immediate: true },
)

provideFileManager({
    items,
    loading,
    error,
    currentPath,
    navigateTo,
    editingFile,
    startEditing,
    stopEditing,
    createItem: handleCreateItem,
    renameItem: handleRenameItem,
    moveItem: handleMoveItem,
    deleteItem: handleDeleteItem,
    readFile: handleReadFile,
    readFileAsBlob: handleReadFileAsBlob,
    writeFile: handleWriteFile,
    downloadFile: handleDownloadFile,
    refresh,
    busyWarning,
    basePath,
    downloadButtonLabel: formatMessage(messages.saveAs),
})
</script>

<template>
    <div
        class="flex min-h-0 w-full flex-col gap-3 rounded-xl transition-colors"
        :class="dragging ? 'ring-2 ring-brand ring-offset-2 ring-offset-transparent' : ''"
    >
        <Admonition v-if="busyWarning" type="info" :header="busyWarning" />
        <FilePageLayout :show-refresh-button="true">
            <template #before-refresh>
                <Button
                    type="outlined"
                    :loading="uploading"
                    :disabled="loading"
                    @click="handlePickUploadFiles"
                >
                    <FolderUpIcon />
                    {{ formatMessage(messages.uploadFiles) }}
                </Button>
            </template>
        </FilePageLayout>
    </div>
</template>
