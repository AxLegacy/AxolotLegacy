<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import {
    ArrowLeftIcon,
    CpuIcon,
    FolderSearchIcon,
    GlobeIcon,
    PlugIcon,
    PlusIcon,
    RefreshCwIcon,
    ServerIcon,
    SettingsIcon,
    TrashIcon,
    WrenchIcon,
    XIcon,
} from '@modrinth/assets'
import {
    Admonition,
    Button,
    commonMessages,
    defineMessages,
    EmptyState,
    injectNotificationManager,
    NewModal,
    ProgressBar,
    TagItem,
    useFormatBytes,
    useVIntl,
} from '@modrinth/ui'
import { computed, onMounted, onUnmounted, reactive, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'

import { useVpsNodes } from '@/composables/useVpsNodes'
import { errorText } from '@/helpers/error-text'
import {
    vpsApi,
    type VpsHostKeyProbeResult,
    type VpsInstanceData,
    type VpsInstanceMetrics,
    type VpsJavaRuntime,
    type VpsNodeData,
} from '@/helpers/vps'
import {
    formatVpsActionError,
    getUncontrollableWarningText,
    isHostKeyMismatchError,
    vpsPermissionMessages,
} from '@/helpers/vps-errors'

import AddVpsInstanceModal from './AddVpsInstanceModal.vue'
import EditVpsNodeModal from './EditVpsNodeModal.vue'
import ScanVpsInstancesModal from './ScanVpsInstancesModal.vue'
import VpsHostKeyModal from './VpsHostKeyModal.vue'
import VpsInstanceCard from './VpsInstanceCard.vue'
import VpsJavaManagerModal from './VpsJavaManagerModal.vue'

const route = useRoute()
const router = useRouter()
const { formatMessage } = useVIntl()
const formatBytes = useFormatBytes()
const { addNotification } = injectNotificationManager()

const nodeId = computed(() => route.params.nodeId as string)
const {
    nodes,
    metricsByNode,
    busyNodeIds,
    refresh,
    connectNode,
    disconnectNode,
    deleteNode,
    fetchNodeMetrics,
    upsertLocalNode,
} = useVpsNodes()

const deleteModal = ref<InstanceType<typeof NewModal> | null>(null)
const editNodeModal = ref<InstanceType<typeof EditVpsNodeModal> | null>(null)
const javaModal = ref<InstanceType<typeof VpsJavaManagerModal> | null>(null)
const addInstanceModal = ref<InstanceType<typeof AddVpsInstanceModal> | null>(null)
const scanInstancesModal = ref<InstanceType<typeof ScanVpsInstancesModal> | null>(null)

const runtimes = ref<VpsJavaRuntime[]>([])
const instances = ref<VpsInstanceData[]>([])
const instanceMetrics = reactive<Record<string, VpsInstanceMetrics | undefined>>({})
const busyInstanceIds = reactive<Record<string, boolean>>({})

const pollingMetrics = ref(false)
let pollTimer: ReturnType<typeof setInterval> | null = null

const node = computed(() => nodes.value.find((entry) => entry.id === nodeId.value))
const metrics = computed(() => metricsByNode[nodeId.value])
const isConnected = computed(() => node.value?.connectionState === 'connected')

const messages = defineMessages({
    back: { id: 'app.vps.detail.back', defaultMessage: 'Remote Servers' },
    notFound: {
        id: 'app.vps.detail.not-found',
        defaultMessage: 'This remote VPS host no longer exists.',
    },
    connect: { id: 'app.vps.action.connect', defaultMessage: 'Connect' },
    disconnect: { id: 'app.vps.action.disconnect', defaultMessage: 'Disconnect' },
    addInstance: { id: 'app.vps.detail.add-instance', defaultMessage: 'Add Instance' },
    scanInstances: { id: 'app.vps.detail.scan-instances', defaultMessage: 'Scan Existing' },
    editNode: { id: 'app.vps.detail.edit-node', defaultMessage: 'Edit host' },
    javaManager: { id: 'app.vps.detail.java-manager', defaultMessage: 'Java Runtimes' },
    deleteNode: { id: 'app.vps.detail.delete', defaultMessage: 'Remove host' },
    deleteConfirmHeader: {
        id: 'app.vps.detail.delete-header',
        defaultMessage: 'Remove this remote VPS host?',
    },
    deleteConfirmBody: {
        id: 'app.vps.detail.delete-body',
        defaultMessage:
            'This removes the saved host record and clears its stored credentials from your OS keyring. Files on the remote VPS are not deleted.',
    },
    diskLowHeader: {
        id: 'app.vps.metrics.disk-low-header',
        defaultMessage: 'Low disk space on remote host ({mount})',
    },
    diskLowBody: {
        id: 'app.vps.metrics.disk-low-body',
        defaultMessage:
            'Only {available} remaining out of {total}. Free up disk space to avoid world corruption.',
    },
    keepaliveMissingHeader: {
        id: 'app.vps.detail.keepalive-missing-header',
        defaultMessage: 'No background keepalive tool (tmux / screen / systemd linger) detected',
    },
    keepaliveMissingBody: {
        id: 'app.vps.detail.keepalive-missing-body',
        defaultMessage:
            'Install tmux on the VPS (e.g. apt install tmux / dnf install tmux / apk add tmux) so Minecraft servers stay alive after closing Axolotl.',
    },
    cpuCard: { id: 'app.vps.metrics.cpu', defaultMessage: 'CPU Usage' },
    cpuPeakCore: {
        id: 'app.vps.metrics.cpu-peak-core',
        defaultMessage: 'Peak single core: {pct}% ({cores} cores)',
    },
    ramCard: { id: 'app.vps.metrics.ram', defaultMessage: 'Memory & Swap' },
    swapLabel: { id: 'app.vps.metrics.swap', defaultMessage: 'Swap: {used} / {total}' },
    diskCard: { id: 'app.vps.metrics.disk', defaultMessage: 'Disk ({mount})' },
    diskFree: { id: 'app.vps.metrics.disk-free', defaultMessage: '{available} free of {total}' },
    netCard: { id: 'app.vps.metrics.network', defaultMessage: 'Network I/O' },
    netDownUp: { id: 'app.vps.metrics.net-rates', defaultMessage: '↑ {tx}/s  |  ↓ {rx}/s' },
    connectHintHeading: {
        id: 'app.vps.detail.disconnected-heading',
        defaultMessage: 'Host is disconnected',
    },
    connectHintDescription: {
        id: 'app.vps.detail.disconnected-description',
        defaultMessage: 'Connect over SSH to inspect live CPU, memory, disk and network telemetry.',
    },
    refreshMetrics: { id: 'app.vps.metrics.refresh', defaultMessage: 'Refresh metrics' },
    connectFailed: {
        id: 'app.vps.action.connect-failed',
        defaultMessage: 'SSH connection failed',
    },
    instancesHeading: {
        id: 'app.vps.detail.instances-heading',
        defaultMessage: 'Server Instances',
    },
    instancesEmptyHeading: {
        id: 'app.vps.detail.instances-empty-heading',
        defaultMessage: 'No server instances on this host yet',
    },
    instancesEmptyDesc: {
        id: 'app.vps.detail.instances-empty-desc',
        defaultMessage: 'Click "Add Instance" to deploy a Vanilla, Paper, Fabric or Forge server.',
    },
    instanceActionFailed: {
        id: 'app.vps.instance.action-failed',
        defaultMessage: 'Instance operation failed',
    },
})

const ramPercent = computed(() => {
    if (!metrics.value || !metrics.value.memTotalBytes) return 0
    return Math.round((metrics.value.memUsedBytes / metrics.value.memTotalBytes) * 100)
})

const diskUsedPercent = computed(() => {
    if (!metrics.value || !metrics.value.diskTotalBytes) return 0
    const used = Math.max(0, metrics.value.diskTotalBytes - metrics.value.diskAvailableBytes)
    return Math.round((used / metrics.value.diskTotalBytes) * 100)
})

async function loadInstancesAndRuntimes() {
    try {
        instances.value = await vpsApi.listInstances(nodeId.value)
        runtimes.value = await vpsApi.listJava(nodeId.value)
        if (isConnected.value && runtimes.value.length === 0) {
            runtimes.value = await vpsApi.detectJava(nodeId.value).catch(() => [])
        }
    } catch {
        // Handled on explicit actions
    }
}

async function pollMetricsOnce() {
    if (!isConnected.value || pollingMetrics.value) return
    pollingMetrics.value = true
    try {
        await fetchNodeMetrics(nodeId.value)
        await Promise.all(
            instances.value.map(async (inst) => {
                try {
                    instanceMetrics[inst.id] = await vpsApi.getInstanceMetrics(inst.id)
                } catch {
                    // Ignore transient per-instance metric failure
                }
            }),
        )
    } catch {
        // Keep last snapshot on transient hiccup
    } finally {
        pollingMetrics.value = false
    }
}

function startPolling() {
    stopPolling()
    pollTimer = setInterval(() => {
        void pollMetricsOnce()
    }, 5000)
}

function stopPolling() {
    if (pollTimer) {
        clearInterval(pollTimer)
        pollTimer = null
    }
}

async function handleToggleConnect() {
    if (!node.value) return
    try {
        if (isConnected.value) {
            stopPolling()
            await disconnectNode(node.value.id)
        } else {
            await connectNode(node.value.id)
            await loadInstancesAndRuntimes()
            void pollMetricsOnce()
            startPolling()
        }
    } catch (error) {
        if (!isConnected.value && isHostKeyMismatchError(error)) {
            try {
                const probe = await vpsApi.probeHostKey(node.value.host, node.value.port)
                if (probe.status !== 'trusted') {
                    hostKeyModal.value?.show(probe)
                    return
                }
            } catch {
                // Fall through to error toast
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
    if (!node.value) {
        hostKeyModal.value?.hide()
        return
    }
    try {
        await vpsApi.trustHostKey(
            probe.host,
            probe.port,
            probe.keyAlgorithm,
            probe.fingerprintSha256,
            replaceMismatch,
        )
        hostKeyModal.value?.hide()
        await connectNode(node.value.id)
        await loadInstancesAndRuntimes()
        void pollMetricsOnce()
        startPolling()
    } catch (error) {
        hostKeyModal.value?.hide()
        addNotification({
            type: 'error',
            title: formatMessage(messages.connectFailed),
            text: errorText(error),
        })
    }
}

async function handleToggleInstance(inst: VpsInstanceData) {
    const running = instanceMetrics[inst.id]?.status === 'running'
    const warningText = getUncontrollableWarningText(
        instanceMetrics[inst.id],
        inst.workDir,
        running ? 'stop' : 'start',
        formatMessage,
    )
    if (warningText) {
        addNotification({
            type: 'warning',
            title: formatMessage(vpsPermissionMessages.noPermissionTitle),
            text: warningText,
        })
        return
    }
    busyInstanceIds[inst.id] = true
    try {
        if (running) {
            await vpsApi.stopInstance(inst.id)
        } else {
            await vpsApi.startInstance(inst.id)
        }
        setTimeout(() => void pollMetricsOnce(), 1200)
    } catch (error) {
        addNotification({
            type: 'error',
            title: formatMessage(messages.instanceActionFailed),
            text: formatVpsActionError(error, formatMessage),
        })
    } finally {
        busyInstanceIds[inst.id] = false
    }
}

function openInstance(inst: VpsInstanceData) {
    void router.push(
        `/multiplayer/remote/nodes/${encodeURIComponent(nodeId.value)}/instances/${encodeURIComponent(inst.id)}`,
    )
}

function handleInstanceCreated(created: VpsInstanceData) {
    instances.value = [...instances.value, created]
    void pollMetricsOnce()
}

function handleInstancesImported(imported: VpsInstanceData[]) {
    instances.value = [...imported, ...instances.value]
    void refresh()
    void pollMetricsOnce()
}

const deletingNode = ref(false)
const hostKeyModal = ref<InstanceType<typeof VpsHostKeyModal> | null>(null)

function handleNodeUpdated(updated: VpsNodeData) {
    upsertLocalNode(updated)
    if (updated.connectionState !== 'connected') {
        stopPolling()
    }
}

async function handleConfirmDelete() {
    if (!node.value || deletingNode.value) return
    deletingNode.value = true
    stopPolling()
    try {
        await deleteNode(node.value.id)
        deleteModal.value?.hide()
        void router.replace('/multiplayer/remote')
    } catch (error) {
        addNotification({
            type: 'error',
            title: errorText(error),
        })
        if (isConnected.value) startPolling()
    } finally {
        deletingNode.value = false
    }
}

onMounted(async () => {
    if (nodes.value.length === 0) await refresh().catch(() => {})
    await loadInstancesAndRuntimes()
    if (isConnected.value) {
        void pollMetricsOnce()
        startPolling()
    }
})

onUnmounted(() => {
    stopPolling()
})
</script>

<template>
    <div class="flex min-h-0 w-full flex-1 flex-col gap-4">
        <div class="flex flex-wrap items-center justify-between gap-3">
            <Button type="quiet" @click="router.push('/multiplayer/remote')">
                <ArrowLeftIcon />
                {{ formatMessage(messages.back) }}
            </Button>

            <div v-if="node" class="flex flex-wrap items-center gap-2">
                <Button v-if="isConnected" type="quiet" @click="javaModal?.show(runtimes)">
                    <WrenchIcon />
                    {{ formatMessage(messages.javaManager) }}
                </Button>
                <Button
                    v-if="isConnected"
                    type="quiet"
                    :loading="pollingMetrics"
                    @click="pollMetricsOnce"
                >
                    <RefreshCwIcon />
                    {{ formatMessage(messages.refreshMetrics) }}
                </Button>
                <Button
                    :type="isConnected ? 'outlined' : 'colored'"
                    :color="isConnected ? undefined : 'brand'"
                    :loading="!!busyNodeIds[node.id]"
                    @click="handleToggleConnect"
                >
                    <PlugIcon />
                    {{
                        isConnected
                            ? formatMessage(messages.disconnect)
                            : formatMessage(messages.connect)
                    }}
                </Button>
                <!-- Scan / Add Instances -->
                <Button
                    type="outlined"
                    :disabled="!isConnected"
                    @click="scanInstancesModal?.show()"
                >
                    <FolderSearchIcon />
                    {{ formatMessage(messages.scanInstances) }}
                </Button>
                <Button
                    type="colored"
                    color="brand"
                    :disabled="!isConnected"
                    @click="addInstanceModal?.show()"
                >
                    <PlusIcon />
                    {{ formatMessage(messages.addInstance) }}
                </Button>
                <Button type="quiet" @click="editNodeModal?.show()">
                    <SettingsIcon />
                    {{ formatMessage(messages.editNode) }}
                </Button>
                <Button type="quiet" color="red" @click="deleteModal?.show()">
                    <TrashIcon />
                    {{ formatMessage(messages.deleteNode) }}
                </Button>
            </div>
        </div>

        <EmptyState v-if="!node" type="error" :heading="formatMessage(messages.notFound)" />

        <template v-else>
            <!-- Node header summary -->
            <div
                class="flex flex-wrap items-center justify-between gap-4 rounded-xl border border-solid border-surface-4 bg-surface-2 p-4"
            >
                <div class="flex items-center gap-3">
                    <div
                        class="flex size-12 items-center justify-center rounded-xl bg-surface-3 text-[var(--color-text-primary)]"
                    >
                        <GlobeIcon class="size-6" />
                    </div>
                    <div class="flex flex-col gap-0.5">
                        <h2 class="m-0 text-xl font-semibold text-[var(--color-text-primary)]">
                            {{ node.name }}
                        </h2>
                        <span class="font-mono text-xs text-[var(--color-text-tertiary)]">
                            {{ node.username }}@{{ node.host }}:{{ node.port }}
                        </span>
                    </div>
                </div>
                <div class="flex flex-wrap items-center gap-2">
                    <TagItem v-if="node.osPrettyName" as="span">{{ node.osPrettyName }}</TagItem>
                    <TagItem v-if="node.arch" as="span">{{ node.arch }}</TagItem>
                    <TagItem v-if="node.libc" as="span">{{ node.libc }}</TagItem>
                    <TagItem v-if="node.keepaliveBackend !== 'none'" as="span">
                        {{ node.keepaliveBackend }}
                    </TagItem>
                </div>
            </div>

            <Admonition
                v-if="node.keepaliveBackend === 'none'"
                type="warning"
                :header="formatMessage(messages.keepaliveMissingHeader)"
            >
                {{ formatMessage(messages.keepaliveMissingBody) }}
            </Admonition>

            <Admonition
                v-if="metrics?.diskLowWarning"
                type="critical"
                :header="formatMessage(messages.diskLowHeader, { mount: metrics.diskMount })"
            >
                {{
                    formatMessage(messages.diskLowBody, {
                        available: formatBytes(metrics.diskAvailableBytes),
                        total: formatBytes(metrics.diskTotalBytes),
                    })
                }}
            </Admonition>

            <!-- Hardware Telemetry Grid -->
            <div
                v-if="isConnected && metrics"
                class="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-4"
            >
                <div
                    class="flex flex-col gap-2 rounded-xl border border-solid border-surface-4 bg-surface-2 p-4"
                >
                    <div
                        class="flex items-center justify-between text-xs text-[var(--color-text-tertiary)]"
                    >
                        <span class="inline-flex items-center gap-1.5 font-medium">
                            <CpuIcon class="size-4" />
                            {{ formatMessage(messages.cpuCard) }}
                        </span>
                        <span
                            class="font-mono text-sm font-semibold text-[var(--color-text-primary)]"
                        >
                            {{ Math.round(metrics.cpuTotalPercent) }}%
                        </span>
                    </div>
                    <ProgressBar
                        :progress="Math.round(metrics.cpuTotalPercent)"
                        :max="100"
                        :color="metrics.cpuMaxCorePercent >= 90 ? 'red' : 'brand'"
                    />
                    <span class="text-xs text-[var(--color-text-tertiary)]">
                        {{
                            formatMessage(messages.cpuPeakCore, {
                                pct: Math.round(metrics.cpuMaxCorePercent),
                                cores: metrics.cpuCoreCount,
                            })
                        }}
                    </span>
                </div>

                <div
                    class="flex flex-col gap-2 rounded-xl border border-solid border-surface-4 bg-surface-2 p-4"
                >
                    <div
                        class="flex items-center justify-between text-xs text-[var(--color-text-tertiary)]"
                    >
                        <span class="font-medium">{{ formatMessage(messages.ramCard) }}</span>
                        <span
                            class="font-mono text-sm font-semibold text-[var(--color-text-primary)]"
                        >
                            {{ formatBytes(metrics.memUsedBytes) }} /
                            {{ formatBytes(metrics.memTotalBytes) }}
                        </span>
                    </div>
                    <ProgressBar
                        :progress="ramPercent"
                        :max="100"
                        :color="ramPercent >= 90 ? 'red' : 'brand'"
                    />
                    <span class="text-xs text-[var(--color-text-tertiary)]">
                        {{
                            formatMessage(messages.swapLabel, {
                                used: formatBytes(metrics.swapUsedBytes),
                                total: formatBytes(metrics.swapTotalBytes),
                            })
                        }}
                    </span>
                </div>

                <div
                    class="flex flex-col gap-2 rounded-xl border border-solid border-surface-4 bg-surface-2 p-4"
                >
                    <div
                        class="flex items-center justify-between text-xs text-[var(--color-text-tertiary)]"
                    >
                        <span class="font-medium">
                            {{ formatMessage(messages.diskCard, { mount: metrics.diskMount }) }}
                        </span>
                        <span
                            class="font-mono text-sm font-semibold text-[var(--color-text-primary)]"
                        >
                            {{ diskUsedPercent }}%
                        </span>
                    </div>
                    <ProgressBar
                        :progress="diskUsedPercent"
                        :max="100"
                        :color="metrics.diskLowWarning ? 'red' : 'brand'"
                    />
                    <span class="text-xs text-[var(--color-text-tertiary)]">
                        {{
                            formatMessage(messages.diskFree, {
                                available: formatBytes(metrics.diskAvailableBytes),
                                total: formatBytes(metrics.diskTotalBytes),
                            })
                        }}
                    </span>
                </div>

                <div
                    class="flex flex-col justify-between gap-2 rounded-xl border border-solid border-surface-4 bg-surface-2 p-4"
                >
                    <span class="text-xs font-medium text-[var(--color-text-tertiary)]">
                        {{ formatMessage(messages.netCard) }}
                    </span>
                    <span
                        class="font-mono text-base font-semibold text-[var(--color-text-primary)]"
                    >
                        {{
                            formatMessage(messages.netDownUp, {
                                rx: formatBytes(metrics.netRxBytesPerSec),
                                tx: formatBytes(metrics.netTxBytesPerSec),
                            })
                        }}
                    </span>
                </div>
            </div>

            <EmptyState
                v-else-if="!isConnected"
                type="empty"
                :heading="formatMessage(messages.connectHintHeading)"
                :description="formatMessage(messages.connectHintDescription)"
            >
                <template #actions>
                    <Button
                        type="colored"
                        color="brand"
                        :loading="!!busyNodeIds[node.id]"
                        @click="handleToggleConnect"
                    >
                        <PlugIcon />
                        {{ formatMessage(messages.connect) }}
                    </Button>
                </template>
            </EmptyState>

            <!-- Server Instances Card Grid -->
            <section v-if="isConnected" class="flex flex-col gap-3">
                <div class="flex items-center justify-between">
                    <h3
                        class="m-0 inline-flex items-center gap-2 text-lg font-semibold text-[var(--color-text-primary)]"
                    >
                        <ServerIcon class="size-5" />
                        {{ formatMessage(messages.instancesHeading) }}
                    </h3>
                </div>

                <EmptyState
                    v-if="instances.length === 0"
                    type="empty"
                    :heading="formatMessage(messages.instancesEmptyHeading)"
                    :description="formatMessage(messages.instancesEmptyDesc)"
                >
                    <template #actions>
                        <div class="flex flex-wrap items-center justify-center gap-2">
                            <Button type="outlined" @click="scanInstancesModal?.show()">
                                <FolderSearchIcon />
                                {{ formatMessage(messages.scanInstances) }}
                            </Button>
                            <Button type="colored" color="brand" @click="addInstanceModal?.show()">
                                <PlusIcon />
                                {{ formatMessage(messages.addInstance) }}
                            </Button>
                        </div>
                    </template>
                </EmptyState>

                <div
                    v-else
                    class="grid w-full auto-rows-fr grid-cols-[repeat(auto-fill,minmax(min(100%,21rem),1fr))] gap-4"
                >
                    <VpsInstanceCard
                        v-for="inst in instances"
                        :key="inst.id"
                        :instance="inst"
                        :metrics="instanceMetrics[inst.id]"
                        :busy="!!busyInstanceIds[inst.id]"
                        @open="openInstance(inst)"
                        @start-stop="handleToggleInstance(inst)"
                    />
                </div>
            </section>
        </template>

        <VpsJavaManagerModal
            v-if="node"
            ref="javaModal"
            :node-id="node.id"
            :os-pretty-name="node.osPrettyName"
            @updated="runtimes = $event"
        />

        <AddVpsInstanceModal
            v-if="node"
            ref="addInstanceModal"
            :node-id="node.id"
            :runtimes="runtimes"
            :max-memory-mb="
                metrics?.memTotalBytes
                    ? Math.floor(metrics.memTotalBytes / (1024 * 1024))
                    : undefined
            "
            @created="handleInstanceCreated"
            @runtimes-updated="runtimes = $event"
        />

        <ScanVpsInstancesModal
            v-if="node"
            ref="scanInstancesModal"
            :node-id="node.id"
            :runtimes="runtimes"
            @imported="handleInstancesImported"
        />

        <EditVpsNodeModal
            v-if="node"
            ref="editNodeModal"
            :node="node"
            @updated="handleNodeUpdated"
        />

        <NewModal
            ref="deleteModal"
            :header="formatMessage(messages.deleteConfirmHeader)"
            fade="danger"
            max-width="480px"
            :closable="!deletingNode"
            :close-on-click-outside="!deletingNode"
            :disable-close="deletingNode"
        >
            <p class="m-0 text-sm text-[var(--color-text-default)]">
                {{ formatMessage(messages.deleteConfirmBody) }}
            </p>
            <template #actions>
                <div class="flex justify-end gap-2">
                    <Button type="outlined" :disabled="deletingNode" @click="deleteModal?.hide()">
                        <XIcon />
                        {{ formatMessage(commonMessages.cancelButton) }}
                    </Button>
                    <Button
                        type="colored"
                        color="red"
                        :loading="deletingNode"
                        :disabled="deletingNode"
                        @click="handleConfirmDelete"
                    >
                        <TrashIcon />
                        {{ formatMessage(commonMessages.deleteLabel) }}
                    </Button>
                </div>
            </template>
        </NewModal>

        <VpsHostKeyModal ref="hostKeyModal" @trust="handleHostKeyTrusted" />
    </div>
</template>
