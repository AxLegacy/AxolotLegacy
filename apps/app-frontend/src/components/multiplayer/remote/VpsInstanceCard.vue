<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import { PlayIcon, StopCircleIcon, TerminalSquareIcon, UsersIcon } from '@modrinth/assets'
import type { ServerTypeId } from '@modrinth/server'
import {
    Avatar,
    Button,
    defineMessages,
    ProgressBar,
    TagItem,
    useFormatBytes,
    useVIntl,
} from '@modrinth/ui'
import { computed } from 'vue'

import grassBlockIcon from '@/assets/instance-icons/grass-block.webp'
import ServerIcon from '@/components/multiplayer/servers/ServerIcon.vue'
import type { VpsInstanceData, VpsInstanceMetrics } from '@/helpers/vps'

const props = defineProps<{
    instance: VpsInstanceData
    metrics?: VpsInstanceMetrics
    busy?: boolean
}>()

const emit = defineEmits<{
    open: []
    startStop: []
}>()

const { formatMessage } = useVIntl()
const formatBytes = useFormatBytes()

const messages = defineMessages({
    running: { id: 'app.vps.instance.status.running', defaultMessage: 'Running' },
    stopped: { id: 'app.vps.instance.status.stopped', defaultMessage: 'Stopped' },
    crashed: { id: 'app.vps.instance.status.crashed', defaultMessage: 'Crashed' },
    oomKilled: { id: 'app.vps.instance.status.oom', defaultMessage: 'OOM Killed' },
    vanillaLabel: { id: 'app.vps.instance.vanilla-version', defaultMessage: 'Vanilla {version}' },
    memoryLabel: { id: 'app.vps.instance.memory-label', defaultMessage: 'Memory' },
    playersLabel: {
        id: 'app.vps.instance.players',
        defaultMessage: '{online} / {max} players',
    },
    playersOffline: { id: 'app.vps.instance.players-offline', defaultMessage: 'Offline' },
    start: { id: 'app.servers.action.start', defaultMessage: 'Start' },
    stop: { id: 'app.servers.action.stop', defaultMessage: 'Stop' },
    console: { id: 'app.servers.detail.console', defaultMessage: 'Console' },
    readonlyExternalTag: {
        id: 'app.vps.instance.readonly-external-tag',
        defaultMessage: 'Read-only',
    },
})

const isRunning = computed(() => props.metrics?.status === 'running')

const statusText = computed(() => {
    switch (props.metrics?.status) {
        case 'running':
            return formatMessage(messages.running)
        case 'oom_killed':
            return formatMessage(messages.oomKilled)
        case 'crashed':
            return formatMessage(messages.crashed)
        default:
            return formatMessage(messages.stopped)
    }
})

const statusColorClass = computed(() => {
    switch (props.metrics?.status) {
        case 'running':
            return 'text-[var(--color-green)]'
        case 'oom_killed':
        case 'crashed':
            return 'text-[var(--color-red)]'
        default:
            return 'text-[var(--color-text-tertiary)]'
    }
})

const statusDotClass = computed(() => {
    switch (props.metrics?.status) {
        case 'running':
            return 'bg-[var(--color-green)]'
        case 'oom_killed':
        case 'crashed':
            return 'bg-[var(--color-red)]'
        default:
            return 'bg-surface-5'
    }
})

const versionSubtitle = computed(() => {
    const type = props.instance.serverType
    if (type === 'vanilla') {
        return formatMessage(messages.vanillaLabel, { version: props.instance.gameVersion })
    }
    const labelMap: Record<string, string> = {
        fabric: 'Fabric',
        forge: 'Forge',
        neoforge: 'NeoForge',
        paper: 'Paper',
        purpur: 'Purpur',
        quilt: 'Quilt',
    }
    const label = labelMap[type.toLowerCase()] ?? type
    return props.instance.loaderVersion
        ? `${props.instance.gameVersion}-${label}-${props.instance.loaderVersion}`
        : `${props.instance.gameVersion}-${label}`
})

const allocatedBytes = computed(() => props.instance.memoryMb * 1024 * 1024)
const usedBytes = computed(() => (isRunning.value ? (props.metrics?.rssBytes ?? 0) : 0))
const memoryPercent = computed(() => {
    if (!allocatedBytes.value || !isRunning.value) return 0
    return Math.min(100, Math.round((usedBytes.value / allocatedBytes.value) * 100))
})
</script>

<template>
    <article
        class="flex min-w-0 flex-col rounded-xl border border-solid border-surface-4 bg-surface-2 transition-colors hover:border-surface-5"
    >
        <!-- Header: Icon + Name (alias / jar filename) + Version subtitle + Live status -->
        <div class="flex items-start justify-between gap-3 p-4 pb-3">
            <div class="flex min-w-0 flex-1 items-start gap-3">
                <Avatar
                    v-if="instance.serverType === 'vanilla'"
                    :src="grassBlockIcon"
                    size="40px"
                    class="!rounded-lg !border-0 !bg-transparent !shadow-none"
                />
                <ServerIcon
                    v-else
                    :server-type="instance.serverType as ServerTypeId"
                    :server-id="instance.id"
                    size="40px"
                />
                <div class="min-w-0 flex-1">
                    <button
                        type="button"
                        class="block max-w-full cursor-pointer truncate border-0 bg-transparent p-0 text-left text-base font-semibold text-[var(--color-text-primary)] hover:underline"
                        @click="emit('open')"
                    >
                        {{ instance.name }}
                    </button>
                    <p class="m-0 mt-0.5 truncate text-xs text-[var(--color-text-tertiary)]">
                        {{ versionSubtitle }}
                    </p>
                </div>
            </div>

            <span
                class="inline-flex shrink-0 items-center gap-1.5 text-xs font-medium"
                :class="statusColorClass"
            >
                <span class="size-2 rounded-full" :class="statusDotClass" />
                {{ statusText }}
            </span>
        </div>

        <!-- Telemetry: Memory usage ratio & Online players -->
        <div
            class="flex flex-1 flex-col gap-2.5 border-0 border-t border-solid border-surface-4 px-4 py-3"
        >
            <div class="flex flex-col gap-1">
                <div class="flex items-center justify-between text-xs">
                    <span class="text-[var(--color-text-tertiary)]">{{
                        formatMessage(messages.memoryLabel)
                    }}</span>
                    <span class="font-mono font-medium text-[var(--color-text-primary)]">
                        {{ formatBytes(usedBytes) }} / {{ formatBytes(allocatedBytes) }}
                    </span>
                </div>
                <ProgressBar
                    :progress="memoryPercent"
                    :max="100"
                    :color="memoryPercent >= 90 ? 'red' : 'green'"
                />
            </div>

            <div
                class="flex items-center justify-between text-xs text-[var(--color-text-tertiary)]"
            >
                <span class="inline-flex items-center gap-1.5">
                    <UsersIcon class="size-3.5" />
                    <template
                        v-if="
                            isRunning &&
                            metrics?.playersOnline !== undefined &&
                            metrics?.playersMax !== undefined
                        "
                    >
                        {{
                            formatMessage(messages.playersLabel, {
                                online: metrics.playersOnline,
                                max: metrics.playersMax,
                            })
                        }}
                    </template>
                    <template v-else>
                        {{ formatMessage(messages.playersOffline) }}
                    </template>
                </span>
                <span v-if="isRunning && metrics?.pingMs != null" class="font-mono">
                    {{ metrics.pingMs }} ms
                </span>
            </div>
        </div>

        <!-- Footer: Port + Console & Start/Stop actions -->
        <div
            class="flex items-center justify-between gap-2 border-0 border-t border-solid border-surface-4 px-4 py-2.5"
        >
            <div class="flex items-center gap-1.5">
                <TagItem as="span">:{{ instance.port }}</TagItem>
                <TagItem
                    v-if="metrics && (metrics.controllable === false || metrics.writable === false)"
                    as="span"
                >
                    {{ formatMessage(messages.readonlyExternalTag) }}
                </TagItem>
            </div>
            <div class="flex items-center gap-1.5">
                <Button type="quiet" size="sm" @click="emit('open')">
                    <TerminalSquareIcon />
                    {{ formatMessage(messages.console) }}
                </Button>
                <Button
                    :type="isRunning ? 'outlined' : 'colored'"
                    :color="isRunning ? 'red' : 'brand'"
                    size="sm"
                    :loading="busy"
                    @click.stop="emit('startStop')"
                >
                    <StopCircleIcon v-if="isRunning" />
                    <PlayIcon v-else />
                    {{ isRunning ? formatMessage(messages.stop) : formatMessage(messages.start) }}
                </Button>
            </div>
        </div>
    </article>
</template>
