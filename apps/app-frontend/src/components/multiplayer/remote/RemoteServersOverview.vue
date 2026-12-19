<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import { PlusIcon, RefreshCwIcon, SearchIcon } from '@modrinth/assets'
import {
    Admonition,
    Button,
    commonMessages,
    defineMessages,
    EmptyState,
    injectNotificationManager,
    StyledInput,
    useVIntl,
} from '@modrinth/ui'
import { computed, onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'

import { useVpsNodes } from '@/composables/useVpsNodes'
import { errorText } from '@/helpers/error-text'
import { vpsApi, type VpsHostKeyProbeResult, type VpsNodeData } from '@/helpers/vps'
import { isHostKeyMismatchError } from '@/helpers/vps-errors'

import AddVpsNodeModal from './AddVpsNodeModal.vue'
import VpsHostKeyModal from './VpsHostKeyModal.vue'
import VpsNodeCard from './VpsNodeCard.vue'

const router = useRouter()
const { formatMessage } = useVIntl()
const { addNotification } = injectNotificationManager()
const {
    nodes,
    isRefreshing,
    hasLoaded,
    loadError,
    metricsByNode,
    busyNodeIds,
    refresh,
    connectNode,
    disconnectNode,
    upsertLocalNode,
} = useVpsNodes()

const addNodeModal = ref<InstanceType<typeof AddVpsNodeModal> | null>(null)
const hostKeyModal = ref<InstanceType<typeof VpsHostKeyModal> | null>(null)
const pendingRetrustNode = ref<VpsNodeData | null>(null)
const searchQuery = ref('')

const messages = defineMessages({
    heading: { id: 'app.vps.overview.heading', defaultMessage: 'Remote VPS hosts' },
    search: {
        id: 'app.vps.overview.search',
        defaultMessage: 'Search by name, host or username',
    },
    addNode: { id: 'app.vps.overview.add-node', defaultMessage: 'Add VPS host' },
    refresh: { id: 'app.vps.overview.refresh', defaultMessage: 'Refresh' },
    loadFailed: {
        id: 'app.vps.overview.load-failed',
        defaultMessage: 'Failed to load remote hosts',
    },
    emptyHeading: {
        id: 'app.vps.overview.empty-heading',
        defaultMessage: 'No remote VPS hosts yet',
    },
    emptyDescription: {
        id: 'app.vps.overview.empty-description',
        defaultMessage:
            'Connect a Linux VPS over SSH to deploy and manage dedicated Minecraft servers.',
    },
    noMatches: {
        id: 'app.vps.overview.no-matches',
        defaultMessage: 'No matching remote hosts',
    },
    clearSearch: { id: 'app.vps.overview.clear-search', defaultMessage: 'Clear search' },
    count: {
        id: 'app.vps.overview.count',
        defaultMessage:
            '{count, plural, =0 {No remote hosts} one {# remote host} other {# remote hosts}}',
    },
    loading: { id: 'app.vps.overview.loading', defaultMessage: 'Loading remote hosts...' },
    connectFailed: {
        id: 'app.vps.action.connect-failed',
        defaultMessage: 'SSH connection failed',
    },
})

const filteredNodes = computed(() => {
    const query = searchQuery.value.trim().toLocaleLowerCase()
    if (!query) return nodes.value
    return nodes.value.filter((node) =>
        `${node.name} ${node.host} ${node.username} ${node.osPrettyName ?? ''}`
            .toLocaleLowerCase()
            .includes(query),
    )
})

onMounted(() => {
    void refresh().catch(() => {})
})

function openNode(nodeId: string) {
    void router.push('/multiplayer/remote/nodes/' + encodeURIComponent(nodeId))
}

function handleNodeCreated(node: VpsNodeData) {
    upsertLocalNode(node)
    openNode(node.id)
}

async function handleToggleConnect(node: VpsNodeData) {
    try {
        if (node.connectionState === 'connected') {
            await disconnectNode(node.id)
        } else {
            await connectNode(node.id)
        }
    } catch (error) {
        if (isHostKeyMismatchError(error)) {
            try {
                const probe = await vpsApi.probeHostKey(node.host, node.port)
                if (probe.status !== 'trusted') {
                    pendingRetrustNode.value = node
                    hostKeyModal.value?.show(probe)
                    return
                }
            } catch {
                // Fall through to standard error toast if probe also fails
            }
        }
        addNotification({
            type: 'error',
            title: formatMessage(messages.connectFailed),
            text: errorText(error),
        })
    }
}

async function handleHostKeyTrusted(probe: VpsHostKeyProbeResult, replaceMismatch: boolean) {
    const targetNode = pendingRetrustNode.value
    pendingRetrustNode.value = null
    try {
        await vpsApi.trustHostKey(
            probe.host,
            probe.port,
            probe.keyAlgorithm,
            probe.fingerprintSha256,
            replaceMismatch,
        )
        hostKeyModal.value?.hide()
        if (targetNode) {
            await connectNode(targetNode.id)
        }
    } catch (error) {
        hostKeyModal.value?.hide()
        addNotification({
            type: 'error',
            title: formatMessage(messages.connectFailed),
            text: errorText(error),
        })
    }
}
</script>

<template>
    <div class="flex min-h-0 w-full flex-1 flex-col gap-4">
        <div class="flex flex-wrap items-start justify-between gap-4">
            <div class="flex min-w-0 flex-col gap-1">
                <h2 class="m-0 text-xl font-semibold text-[var(--color-text-primary)]">
                    {{ formatMessage(messages.heading) }}
                </h2>
                <span class="text-sm text-[var(--color-text-tertiary)]" role="status">
                    {{
                        loadError && !hasLoaded
                            ? formatMessage(messages.loadFailed)
                            : hasLoaded
                              ? formatMessage(messages.count, { count: nodes.length })
                              : formatMessage(messages.loading)
                    }}
                </span>
            </div>

            <div class="flex gap-2">
                <Button type="quiet" :disabled="isRefreshing" @click="refresh()">
                    <RefreshCwIcon :class="{ 'animate-spin': isRefreshing }" />
                    {{ formatMessage(messages.refresh) }}
                </Button>
                <Button type="colored" color="brand" @click="addNodeModal?.show()">
                    <PlusIcon />
                    {{ formatMessage(messages.addNode) }}
                </Button>
            </div>
        </div>

        <StyledInput
            v-if="nodes.length"
            v-model="searchQuery"
            :icon="SearchIcon"
            :placeholder="formatMessage(messages.search)"
            :aria-label="formatMessage(messages.search)"
            wrapper-class="w-full max-w-lg"
            clearable
        />

        <Admonition
            v-if="loadError && hasLoaded"
            type="warning"
            :header="formatMessage(messages.loadFailed)"
        >
            <Button type="outlined" :loading="isRefreshing" @click="refresh()">
                {{ formatMessage(commonMessages.retryButton) }}
            </Button>
        </Admonition>

        <EmptyState
            v-if="loadError && !hasLoaded"
            type="error"
            :heading="formatMessage(messages.loadFailed)"
        >
            <template #actions>
                <Button type="outlined" :loading="isRefreshing" @click="refresh()">
                    {{ formatMessage(commonMessages.retryButton) }}
                </Button>
            </template>
        </EmptyState>

        <EmptyState
            v-else-if="hasLoaded && nodes.length === 0 && !isRefreshing"
            type="empty"
            :heading="formatMessage(messages.emptyHeading)"
            :description="formatMessage(messages.emptyDescription)"
        >
            <template #actions>
                <Button type="colored" color="brand" @click="addNodeModal?.show()">
                    <PlusIcon />
                    {{ formatMessage(messages.addNode) }}
                </Button>
            </template>
        </EmptyState>

        <EmptyState
            v-else-if="nodes.length && !filteredNodes.length"
            type="empty"
            :heading="formatMessage(messages.noMatches)"
        >
            <template #actions>
                <Button type="outlined" @click="searchQuery = ''">
                    {{ formatMessage(messages.clearSearch) }}
                </Button>
            </template>
        </EmptyState>

        <div
            v-else
            class="grid w-full auto-rows-fr grid-cols-[repeat(auto-fill,minmax(min(100%,19rem),1fr))] gap-4"
        >
            <VpsNodeCard
                v-for="node in filteredNodes"
                :key="node.id"
                :node="node"
                :metrics="metricsByNode[node.id]"
                :busy="!!busyNodeIds[node.id]"
                @open="openNode(node.id)"
                @toggle-connect="handleToggleConnect(node)"
            />
        </div>

        <AddVpsNodeModal ref="addNodeModal" @created="handleNodeCreated" />
        <VpsHostKeyModal
            ref="hostKeyModal"
            @trust="handleHostKeyTrusted"
            @cancel="pendingRetrustNode = null"
        />
    </div>
</template>
