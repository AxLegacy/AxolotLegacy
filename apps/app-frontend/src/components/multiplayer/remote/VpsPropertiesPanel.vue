<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import { RefreshCwIcon, SaveIcon, UndoIcon } from '@modrinth/assets'
import {
    Admonition,
    Button,
    defineMessages,
    injectNotificationManager,
    useVIntl,
} from '@modrinth/ui'
import { computed, ref } from 'vue'

import ServerPropertiesEditor from '@/components/multiplayer/servers/ServerPropertiesEditor.vue'
import { vpsApi, type VpsInstanceData } from '@/helpers/vps'

const props = defineProps<{
    instanceId: string
    workDir?: string
    isRunning: boolean
}>()

const propertiesDisplayPath = computed(() => {
    const base = props.workDir?.trim().replace(/\/+$/, '')
    return base
        ? `${base}/server.properties`
        : `~/axolotl-servers/${props.instanceId}/server.properties`
})

const emit = defineEmits<{
    updated: [instance: VpsInstanceData]
}>()

const { formatMessage } = useVIntl()
const { addNotification } = injectNotificationManager()

const editorRef = ref<InstanceType<typeof ServerPropertiesEditor> | null>(null)
const reloading = ref(false)
const saving = ref(false)

const isDirty = computed(() => Boolean(editorRef.value?.isDirty))

const messages = defineMessages({
    runningHint: {
        id: 'app.vps.properties.running-hint',
        defaultMessage:
            'This server is currently running. Saved server.properties changes will take effect after restarting the server.',
    },
    reload: { id: 'app.vps.properties.reload', defaultMessage: 'Reload from VPS' },
    discard: { id: 'app.vps.properties.discard', defaultMessage: 'Discard' },
    save: { id: 'app.vps.properties.save', defaultMessage: 'Save server.properties' },
    savedTitle: { id: 'app.vps.properties.saved', defaultMessage: 'server.properties saved' },
})

async function loadRemoteProperties(): Promise<string | null> {
    const doc = await vpsApi.readInstanceProperties(props.instanceId)
    return doc.exists ? doc.content : null
}

async function saveRemoteProperties(content: string): Promise<void> {
    const updated = await vpsApi.writeInstanceProperties(props.instanceId, content)
    emit('updated', updated)
}

async function handleReload() {
    if (saving.value) return
    reloading.value = true
    try {
        await editorRef.value?.reload()
    } finally {
        reloading.value = false
    }
}

function handleDiscard() {
    if (saving.value || reloading.value) return
    editorRef.value?.cancel()
}

async function handleSave() {
    if (reloading.value || saving.value) return
    saving.value = true
    try {
        const ok = await editorRef.value?.save()
        if (ok === true) {
            addNotification({
                type: 'success',
                title: formatMessage(messages.savedTitle),
            })
        }
    } finally {
        saving.value = false
    }
}
</script>

<template>
    <div class="flex flex-col gap-3">
        <div
            class="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-solid border-surface-4 bg-surface-2 px-4 py-3"
        >
            <span class="font-mono text-xs text-[var(--color-text-tertiary)]">
                {{ propertiesDisplayPath }}
            </span>
            <div class="flex items-center gap-2">
                <Button
                    type="outlined"
                    size="sm"
                    :disabled="saving"
                    :loading="reloading"
                    @click="handleReload"
                >
                    <RefreshCwIcon />
                    {{ formatMessage(messages.reload) }}
                </Button>
                <Button
                    v-if="isDirty"
                    type="quiet"
                    size="sm"
                    :disabled="saving || reloading"
                    @click="handleDiscard"
                >
                    <UndoIcon />
                    {{ formatMessage(messages.discard) }}
                </Button>
                <Button
                    type="colored"
                    color="brand"
                    size="sm"
                    :disabled="!isDirty || reloading"
                    :loading="saving"
                    @click="handleSave"
                >
                    <SaveIcon />
                    {{ formatMessage(messages.save) }}
                </Button>
            </div>
        </div>

        <Admonition v-if="isRunning" type="info" :header="formatMessage(messages.runningHint)" />

        <div class="rounded-xl border border-solid border-surface-4 bg-surface-2 p-4">
            <ServerPropertiesEditor
                ref="editorRef"
                :server-id="instanceId"
                :load-file="loadRemoteProperties"
                :save-file="saveRemoteProperties"
            />
        </div>
    </div>
</template>
