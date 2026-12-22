<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import {
    CheckIcon,
    CopyIcon,
    CpuIcon,
    GlobeIcon,
    PlugIcon,
    ServerStackIcon,
    WrenchIcon,
} from '@modrinth/assets'
import {
    Button,
    defineMessages,
    ProgressBar,
    TagItem,
    useFormatBytes,
    useVIntl,
} from '@modrinth/ui'
import { computed, ref } from 'vue'

import type { VpsNodeData, VpsNodeMetrics } from '@/helpers/vps'

const props = defineProps<{
    node: VpsNodeData
    metrics?: VpsNodeMetrics
    busy?: boolean
}>()

const emit = defineEmits<{
    open: []
    toggleConnect: []
}>()

const { formatMessage } = useVIntl()
const formatBytes = useFormatBytes()
const copiedAddress = ref(false)

const messages = defineMessages({
    manage: { id: 'app.vps.card.manage-btn', defaultMessage: 'Manage' },
    manageAria: { id: 'app.vps.card.manage', defaultMessage: 'Manage {name}' },
    connected: { id: 'app.vps.status.connected', defaultMessage: 'Connected' },
    connecting: { id: 'app.vps.status.connecting', defaultMessage: 'Connecting...' },
    disconnected: { id: 'app.vps.status.disconnected', defaultMessage: 'Disconnected' },
    connect: { id: 'app.vps.action.connect', defaultMessage: 'Connect' },
    disconnect: { id: 'app.vps.action.disconnect', defaultMessage: 'Disconnect' },
    copyAddress: { id: 'app.vps.card.copy-address', defaultMessage: 'Copy SSH address' },
    instances: {
        id: 'app.vps.card.instances',
        defaultMessage: '{count, plural, =0 {No instances} one {# instance} other {# instances}}',
    },
    specsLine: {
        id: 'app.vps.card.specs',
        defaultMessage: '{cores} vCPU · {ram}',
    },
    cpuLabel: { id: 'app.vps.card.cpu-label', defaultMessage: 'CPU' },
    ramLabel: { id: 'app.vps.card.ram-label', defaultMessage: 'Memory' },
    netRates: { id: 'app.vps.metrics.net-rates', defaultMessage: '↑ {tx}/s  |  ↓ {rx}/s' },
    disconnectedTelemetry: {
        id: 'app.vps.card.disconnected-telemetry',
        defaultMessage: 'Connect over SSH to view live CPU, memory and network usage',
    },
})

const isConnected = computed(() => props.node.connectionState === 'connected')

const cpuPercent = computed(() =>
    props.metrics ? Math.round(props.metrics.cpuTotalPercent * 10) / 10 : 0,
)

const ramPercent = computed(() => {
    if (!props.metrics || !props.metrics.memTotalBytes) return 0
    return Math.round((props.metrics.memUsedBytes / props.metrics.memTotalBytes) * 100)
})

const statusLabel = computed(() => {
    switch (props.node.connectionState) {
        case 'connected':
            return formatMessage(messages.connected)
        case 'connecting':
        case 'reconnecting':
            return formatMessage(messages.connecting)
        default:
            return formatMessage(messages.disconnected)
    }
})

async function copyAddress() {
    try {
        await navigator.clipboard.writeText(`${props.node.host}:${props.node.port}`)
        copiedAddress.value = true
        setTimeout(() => {
            copiedAddress.value = false
        }, 1600)
    } catch {
        // Ignore clipboard denial
    }
}
</script>

<template>
    <article
        class="group flex min-w-0 flex-col rounded-xl border border-solid border-surface-4 bg-surface-2 transition-colors hover:border-surface-5"
    >
        <!-- Header: Title, SSH address + copy, live status & Manage button -->
        <div class="flex items-start justify-between gap-3 p-4 pb-3">
            <div class="flex min-w-0 flex-1 items-start gap-3">
                <div
                    class="flex size-10 shrink-0 items-center justify-center rounded-lg bg-surface-3 text-[var(--color-text-primary)]"
                >
                    <GlobeIcon class="size-5" />
                </div>
                <div class="min-w-0 flex-1">
                    <button
                        type="button"
                        class="block max-w-full cursor-pointer truncate border-0 bg-transparent p-0 text-left text-base font-semibold text-[var(--color-text-primary)] hover:underline"
                        :aria-label="formatMessage(messages.manageAria, { name: node.name })"
                        @click="emit('open')"
                    >
                        {{ node.name }}
                    </button>
                    <div class="mt-0.5 flex items-center gap-1.5">
                        <span class="truncate font-mono text-xs text-[var(--color-text-tertiary)]">
                            {{ node.username }}@{{ node.host }}:{{ node.port }}
                        </span>
                        <button
                            v-tooltip="formatMessage(messages.copyAddress)"
                            type="button"
                            class="inline-flex shrink-0 cursor-pointer items-center justify-center rounded border-0 bg-transparent p-0.5 text-[var(--color-text-tertiary)] transition-colors hover:text-[var(--color-text-primary)]"
                            :aria-label="formatMessage(messages.copyAddress)"
                            @click.stop="copyAddress"
                        >
                            <CheckIcon v-if="copiedAddress" class="size-3.5 text-brand" />
                            <CopyIcon v-else class="size-3.5" />
                        </button>
                    </div>
                </div>
            </div>

            <div class="flex shrink-0 flex-col items-end gap-2">
                <span
                    class="inline-flex items-center gap-1.5 text-xs font-medium"
                    :class="
                        isConnected
                            ? 'text-[var(--color-green)]'
                            : 'text-[var(--color-text-tertiary)]'
                    "
                >
                    <span
                        class="size-2 rounded-full"
                        :class="isConnected ? 'bg-[var(--color-green)]' : 'bg-surface-5'"
                    />
                    {{ statusLabel }}
                </span>
                <Button type="outlined" size="sm" @click="emit('open')">
                    <WrenchIcon />
                    {{ formatMessage(messages.manage) }}
                </Button>
            </div>
        </div>

        <!-- Specs & environment band -->
        <div
            class="flex flex-wrap items-center gap-2 border-0 border-t border-solid border-surface-4 px-4 py-2.5 text-xs text-[var(--color-text-tertiary)]"
        >
            <span
                v-if="metrics"
                class="inline-flex items-center gap-1 font-medium text-[var(--color-text-default)]"
            >
                <CpuIcon class="size-3.5" />
                {{
                    formatMessage(messages.specsLine, {
                        cores: metrics.cpuCoreCount,
                        ram: formatBytes(metrics.memTotalBytes),
                    })
                }}
            </span>
            <TagItem v-if="node.arch" as="span">{{ node.arch }}</TagItem>
            <TagItem v-if="node.libc" as="span">{{ node.libc }}</TagItem>
            <span class="ml-auto inline-flex items-center gap-1">
                <ServerStackIcon class="size-3.5" />
                {{ formatMessage(messages.instances, { count: node.instanceCount }) }}
            </span>
        </div>

        <!-- Live telemetry band (separate CPU & Memory bars + Network line) -->
        <div
            class="flex flex-1 flex-col justify-center gap-2.5 border-0 border-t border-solid border-surface-4 px-4 py-3"
        >
            <template v-if="isConnected && metrics">
                <div class="flex flex-col gap-1">
                    <div class="flex items-center justify-between text-xs">
                        <span class="text-[var(--color-text-tertiary)]">{{
                            formatMessage(messages.cpuLabel)
                        }}</span>
                        <span class="font-mono font-medium text-[var(--color-text-primary)]">
                            {{ cpuPercent }}%
                        </span>
                    </div>
                    <ProgressBar
                        :progress="Math.round(metrics.cpuTotalPercent)"
                        :max="100"
                        :color="metrics.cpuMaxCorePercent >= 90 ? 'red' : 'green'"
                    />
                </div>

                <div class="flex flex-col gap-1">
                    <div class="flex items-center justify-between text-xs">
                        <span class="text-[var(--color-text-tertiary)]">{{
                            formatMessage(messages.ramLabel)
                        }}</span>
                        <span class="font-mono font-medium text-[var(--color-text-primary)]">
                            {{ formatBytes(metrics.memUsedBytes) }} /
                            {{ formatBytes(metrics.memTotalBytes) }}
                        </span>
                    </div>
                    <ProgressBar
                        :progress="ramPercent"
                        :max="100"
                        :color="ramPercent >= 90 ? 'red' : 'green'"
                    />
                </div>

                <div class="font-mono text-xs text-[var(--color-text-tertiary)]">
                    {{
                        formatMessage(messages.netRates, {
                            tx: formatBytes(metrics.netTxBytesPerSec),
                            rx: formatBytes(metrics.netRxBytesPerSec),
                        })
                    }}
                </div>
            </template>
            <span v-else class="text-xs text-[var(--color-text-tertiary)]">
                {{ formatMessage(messages.disconnectedTelemetry) }}
            </span>
        </div>

        <!-- Footer: OS + keepalive + connect/disconnect action -->
        <div
            class="flex items-center justify-between gap-2 border-0 border-t border-solid border-surface-4 px-4 py-2.5"
        >
            <div class="flex min-w-0 items-center gap-2">
                <span class="truncate text-xs text-[var(--color-text-tertiary)]">
                    {{ node.osPrettyName || 'Linux' }}
                </span>
                <TagItem v-if="node.keepaliveBackend !== 'none'" as="span">
                    {{ node.keepaliveBackend }}
                </TagItem>
            </div>
            <Button
                :type="isConnected ? 'quiet' : 'outlined'"
                size="sm"
                :loading="busy"
                @click.stop="emit('toggleConnect')"
            >
                <PlugIcon />
                {{
                    isConnected
                        ? formatMessage(messages.disconnect)
                        : formatMessage(messages.connect)
                }}
            </Button>
        </div>
    </article>
</template>
