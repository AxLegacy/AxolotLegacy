<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import { GameIcon, ServerIcon } from '@modrinth/assets'
import { SERVER_TYPES } from '@modrinth/server'
import { BigOptionButton, Button, defineMessages, NewModal, useVIntl } from '@modrinth/ui'
import { computed, nextTick, onUnmounted, ref, useTemplateRef } from 'vue'
import { useRoute, useRouter } from 'vue-router'

import AddVpsInstanceModal from '@/components/multiplayer/remote/AddVpsInstanceModal.vue'
import AddVpsNodeModal from '@/components/multiplayer/remote/AddVpsNodeModal.vue'
import CreateModpackServerModal from '@/components/multiplayer/servers/modpack/CreateModpackServerModal.vue'
import { useVpsNodes } from '@/composables/useVpsNodes'
import { errorText } from '@/helpers/error-text'
import { type LocalServerPack, servers } from '@/helpers/servers'
import { vpsApi, type VpsJavaRuntime, type VpsNodeData } from '@/helpers/vps'

const messages = defineMessages({
    title: {
        id: 'app.drop.pack-target.title',
        defaultMessage: 'Where do you want to install this modpack?',
    },
    client: { id: 'app.drop.pack-target.client', defaultMessage: 'Local instance' },
    play: {
        id: 'app.drop.pack-target.play',
        defaultMessage: 'Create a game instance on this computer.',
    },
    server: { id: 'app.drop.pack-target.server', defaultMessage: 'Server' },
    host: { id: 'app.drop.pack-target.host', defaultMessage: 'Create a new Minecraft server.' },
    location: { id: 'app.drop.pack-target.location', defaultMessage: 'Choose a server location' },
    local: { id: 'app.drop.pack-target.local', defaultMessage: 'Local server' },
    localHint: {
        id: 'app.drop.pack-target.localHint',
        defaultMessage: 'Run the server on this computer.',
    },
    add: { id: 'app.drop.pack-target.add', defaultMessage: 'Add a VPS node' },
    current: { id: 'app.drop.pack-target.current', defaultMessage: 'Current node' },
    connected: { id: 'app.drop.pack-target.connected', defaultMessage: 'Connected' },
    connect: { id: 'app.drop.pack-target.connect', defaultMessage: 'Connect and continue' },
    back: { id: 'app.drop.pack-target.back', defaultMessage: 'Back' },
    busy: { id: 'app.drop.pack-target.busy', defaultMessage: 'Preparing server setup…' },
    unsupported: {
        id: 'app.drop.pack-target.unsupported',
        defaultMessage:
            'Server import requires a Modrinth pack containing modrinth.index.json. You can still try installing it locally.',
    },
})
const { formatMessage: t } = useVIntl()
const route = useRoute()
const router = useRouter()
const { nodes, refresh, connectNode, upsertLocalNode } = useVpsNodes()
const modal = useTemplateRef('modal')
const addNode = useTemplateRef('addNode')
const local = useTemplateRef('local')
const remote = useTemplateRef('remote')
const fileName = ref('')
const pack = ref<LocalServerPack>()
const localSelected = ref(false)
const nodeId = ref('')
const runtimes = ref<VpsJavaRuntime[]>([])
const busy = ref(false)
const error = ref('')
const orderedNodes = computed(() =>
    [...nodes.value].sort(
        (a, b) => Number(b.id === route.params.nodeId) - Number(a.id === route.params.nodeId),
    ),
)

type Target = 'client' | 'server' | 'back'
let resolve: ((target: Target) => void) | undefined
let path = ''
function choose(source: string, name: string): Promise<Target> {
    resolve?.('back')
    path = source
    fileName.value = name
    pack.value = undefined
    localSelected.value = false
    nodeId.value = ''
    error.value = ''
    busy.value = false
    return new Promise((done) => {
        resolve = done
        modal.value?.show()
    })
}

function settle(target: Target) {
    resolve?.(target)
    resolve = undefined
}
onUnmounted(() => settle('back'))

function finish(target: Target) {
    settle(target)
    void modal.value?.hide()
}

function back() {
    if (!pack.value) return finish('back')
    pack.value = undefined
    error.value = ''
}

async function selectServer() {
    const request = resolve
    busy.value = true
    error.value = ''
    try {
        const info = await servers.inspectPack(path)
        if (resolve !== request) return
        pack.value = {
            ...info,
            name: info.name.trim() || fileName.value.replace(/\.(zip|mrpack)$/i, ''),
        }
        await refresh()
    } catch (e) {
        if (resolve === request) error.value = pack.value ? errorText(e) : t(messages.unsupported)
    } finally {
        if (resolve === request) busy.value = false
    }
}

async function configure(node?: VpsNodeData) {
    if (!pack.value || busy.value) return
    const request = resolve
    busy.value = true
    error.value = ''
    try {
        if (node) {
            if (node.connectionState !== 'connected') await connectNode(node.id)
            if (request !== resolve) return
            const installed = await vpsApi.listJava(node.id)
            const available = installed.length ? installed : await vpsApi.detectJava(node.id)
            if (request !== resolve) return
            runtimes.value = available
            nodeId.value = node.id
        } else {
            localSelected.value = true
        }
        await nextTick()
        if (request !== resolve) return
        if (node) remote.value!.show()
        else local.value!.showLocal(pack.value)
        finish('server')
    } catch (e) {
        if (request === resolve) error.value = errorText(e)
    } finally {
        if (request === resolve) busy.value = false
    }
}

defineExpose({ choose })
</script>

<template>
    <NewModal
        ref="modal"
        max-width="560px"
        :header="t(pack ? messages.location : messages.title)"
        @hide="settle('back')"
    >
        <div class="flex flex-col gap-3">
            <span class="break-all text-sm text-[var(--color-text-tertiary)]">{{ fileName }}</span>
            <span v-if="busy" role="status">{{ t(messages.busy) }}</span>
            <div v-else-if="!pack" class="grid grid-cols-2 gap-3">
                <BigOptionButton
                    :icon="GameIcon"
                    :title="t(messages.client)"
                    :description="t(messages.play)"
                    no-icon-border
                    @click="finish('client')"
                />
                <BigOptionButton
                    :icon="ServerIcon"
                    :title="t(messages.server)"
                    :description="t(messages.host)"
                    no-icon-border
                    @click="selectServer"
                />
            </div>
            <template v-else>
                <span class="break-words text-sm font-semibold">
                    {{ pack.name }} · {{ pack.gameVersion }} ·
                    {{ SERVER_TYPES[pack.serverType].label }}
                    {{ pack.loaderVersion }}
                </span>
                <BigOptionButton
                    :icon="ServerIcon"
                    :title="t(messages.local)"
                    :description="t(messages.localHint)"
                    no-icon-border
                    @click="configure()"
                />
                <BigOptionButton
                    v-for="node in orderedNodes"
                    :key="node.id"
                    :icon="ServerIcon"
                    :title="node.name"
                    :description="
                        t(
                            node.connectionState === 'connected'
                                ? messages.connected
                                : messages.connect,
                        )
                    "
                    :note="node.id === route.params.nodeId ? t(messages.current) : undefined"
                    no-icon-border
                    @click="configure(node)"
                />
                <Button type="outlined" @click="addNode?.show()">{{ t(messages.add) }}</Button>
            </template>
            <span v-if="error" role="alert" class="break-words text-red">{{ error }}</span>
        </div>
        <template #actions>
            <Button type="outlined" :disabled="busy" @click="back">{{ t(messages.back) }}</Button>
        </template>
    </NewModal>
    <AddVpsNodeModal v-if="pack" ref="addNode" @created="upsertLocalNode" />
    <CreateModpackServerModal
        v-if="pack && localSelected"
        ref="local"
        @created="router.push('/multiplayer/servers/' + encodeURIComponent($event))"
    />
    <AddVpsInstanceModal
        v-if="pack && nodeId"
        ref="remote"
        :pack="pack"
        :node-id="nodeId"
        :runtimes="runtimes"
        @runtimes-updated="runtimes = $event"
        @created="
            router.push(
                '/multiplayer/remote/nodes/' +
                    encodeURIComponent($event.nodeId) +
                    '/instances/' +
                    encodeURIComponent($event.id),
            )
        "
    />
</template>
