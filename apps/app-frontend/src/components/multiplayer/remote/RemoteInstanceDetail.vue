<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import {
    ArrowLeftIcon,
    CheckIcon,
    CompassIcon,
    CopyIcon,
    PackageIcon,
    PencilIcon,
    PlayIcon,
    RotateClockwiseIcon,
    SettingsIcon,
    StopCircleIcon,
    TerminalSquareIcon,
    TrashIcon,
    UsersIcon,
    XIcon,
} from '@modrinth/assets'
import type { ServerTypeId } from '@modrinth/server'
import {
    Admonition,
    Avatar,
    Button,
    commonMessages,
    type ConsoleConnectionState,
    ConsolePageLayout,
    createConsoleState,
    defineMessages,
    EmptyState,
    injectNotificationManager,
    NavTabs,
    NewModal,
    ProgressBar,
    provideConsoleManager,
    StyledInput,
    TagItem,
    useFormatBytes,
    useVIntl,
} from '@modrinth/ui'
import { save } from '@tauri-apps/plugin-dialog'
import { writeTextFile } from '@tauri-apps/plugin-fs'
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'

import grassBlockIcon from '@/assets/instance-icons/grass-block.webp'
import ServerIcon from '@/components/multiplayer/servers/ServerIcon.vue'
import { errorText } from '@/helpers/error-text'
import {
    listenVpsConsoleLog,
    vpsApi,
    type VpsHostKeyProbeResult,
    type VpsInstanceData,
    type VpsInstanceMetrics,
    type VpsNodeData,
    type VpsPortCheckResult,
} from '@/helpers/vps'
import {
    formatVpsActionError,
    getUncontrollableWarningText,
    isHostKeyMismatchError,
    vpsPermissionMessages,
} from '@/helpers/vps-errors'

import VpsCommunityPanel from './VpsCommunityPanel.vue'
import VpsHostKeyModal from './VpsHostKeyModal.vue'
import VpsInstanceSettingsModal from './VpsInstanceSettingsModal.vue'
import VpsPropertiesPanel from './VpsPropertiesPanel.vue'
import VpsResourcesPanel from './VpsResourcesPanel.vue'

const route = useRoute()
const router = useRouter()
const { formatMessage } = useVIntl()
const formatBytes = useFormatBytes()
const { addNotification } = injectNotificationManager()

const nodeId = computed(() => route.params.nodeId as string)
const instanceId = computed(() => route.params.instanceId as string)

const node = ref<VpsNodeData | null>(null)
const instance = ref<VpsInstanceData | null>(null)
const metrics = ref<VpsInstanceMetrics | null>(null)
const portCheck = ref<VpsPortCheckResult | null>(null)
const loadingInitial = ref(true)
const actionBusy = ref(false)
const copiedAddress = ref(false)

const renameModal = ref<InstanceType<typeof NewModal> | null>(null)
const renameValue = ref('')
const settingsModal = ref<InstanceType<typeof VpsInstanceSettingsModal> | null>(null)
const deleteModal = ref<InstanceType<typeof NewModal> | null>(null)
const hostKeyModal = ref<InstanceType<typeof VpsHostKeyModal> | null>(null)
const removeMode = ref<'unmanage' | 'destroy'>('unmanage')
const destroyConfirmInput = ref('')
const removingInstance = ref(false)
const activeTab = ref(0)

// Console state backed by shared ConsolePageLayout + unified live SFTP tail stream.
// Live updates always go to liveConsoleState (latest 600 lines) while paginated
// history pages render into an isolated historyConsoleState so background live
// logs never displace the page the user is reading.
const MAX_LIVE_CONSOLE_LINES = 600
const liveConsoleState = createConsoleState(MAX_LIVE_CONSOLE_LINES)
const historyConsoleState = createConsoleState(MAX_LIVE_CONSOLE_LINES)
const consoleLoading = ref(true)
const connectionState = ref<ConsoleConnectionState>('connected')
const connectionMessage = ref<string | undefined>(undefined)

interface HistoryPageCursor {
    startOffset: number
    endOffset: number
    hasMoreHistory: boolean
}

const historyPages = ref<HistoryPageCursor[]>([])
const liveHasMoreHistory = ref(false)
const loadingHistory = ref(false)

const viewingHistory = computed(() => historyPages.value.length > 0)
const historyPageNumber = computed(() => historyPages.value.length)
const displayedLogLines = computed(() => {
    // ConsoleState mutates a shallow ref in place. Publish a new array even
    // when the live window is full and its length stays at 600.
    const state = viewingHistory.value ? historyConsoleState : liveConsoleState
    return state.output.value.slice()
})
const hasMoreHistory = computed(() =>
    viewingHistory.value
        ? (historyPages.value[historyPages.value.length - 1]?.hasMoreHistory ?? false)
        : liveHasMoreHistory.value,
)

let liveStartOffset = 0
let liveEndOffset = 0
let streamActive = false
let consoleLease: { instanceId: string; token: string } | null = null
let disposed = false
let pollTimer: ReturnType<typeof setInterval> | null = null
let fallbackTimer: ReturnType<typeof setInterval> | null = null
let portCheckTimer: ReturnType<typeof setTimeout> | null = null
let metricsFollowupTimer: ReturnType<typeof setTimeout> | null = null
let unlistenConsole: (() => void) | null = null

function clearPendingActionTimers() {
    if (portCheckTimer) {
        clearTimeout(portCheckTimer)
        portCheckTimer = null
    }
    if (metricsFollowupTimer) {
        clearTimeout(metricsFollowupTimer)
        metricsFollowupTimer = null
    }
}

const messages = defineMessages({
    back: { id: 'app.vps.instance.back', defaultMessage: 'Back to Host' },
    notFound: {
        id: 'app.vps.instance.not-found',
        defaultMessage: 'This remote server instance was not found.',
    },
    start: { id: 'app.servers.action.start', defaultMessage: 'Start' },
    stop: { id: 'app.servers.action.stop', defaultMessage: 'Stop' },
    restart: { id: 'app.vps.instance.restart', defaultMessage: 'Restart' },
    forceKill: { id: 'app.vps.instance.force-kill', defaultMessage: 'Force Kill' },
    rename: { id: 'app.vps.instance.rename', defaultMessage: 'Edit alias' },
    renameLabel: { id: 'app.vps.instance.rename-label', defaultMessage: 'Custom alias' },
    deleteTitle: {
        id: 'app.vps.instance.delete-title',
        defaultMessage: 'Unmanage or destroy remote instance',
    },
    unmanageTitle: {
        id: 'app.vps.instance.unmanage-title',
        defaultMessage: 'Unmanage instance (keep VPS files)',
    },
    unmanageDesc: {
        id: 'app.vps.instance.unmanage-desc',
        defaultMessage:
            'Only removes this instance from Axolotl. Running processes and all files on the VPS remain untouched, and you can re-import it anytime via "Scan Existing".',
    },
    unmanageBtn: {
        id: 'app.vps.instance.unmanage-btn',
        defaultMessage: 'Unmanage',
    },
    unmanagedToast: {
        id: 'app.vps.instance.unmanaged-toast',
        defaultMessage: 'Removed instance from Axolotl management (VPS files preserved)',
    },
    destroyTitle: {
        id: 'app.vps.instance.destroy-title',
        defaultMessage: 'Destroy instance (stop & permanently delete)',
    },
    destroyDesc: {
        id: 'app.vps.instance.destroy-desc',
        defaultMessage:
            'Stops the server process and permanently deletes the remote directory "{workDir}" on the VPS (including worlds, mods, and configs). This cannot be undone.',
    },
    destroyConfirmLabel: {
        id: 'app.vps.instance.destroy-confirm-label',
        defaultMessage: 'Type "{name}" to confirm permanent destruction',
    },
    destroyBtn: {
        id: 'app.vps.instance.destroy-btn',
        defaultMessage: 'Destroy Permanently',
    },
    destroyedToast: {
        id: 'app.vps.instance.destroyed-toast',
        defaultMessage: 'Remote instance permanently destroyed',
    },
    portUnreachableHeader: {
        id: 'app.vps.instance.port-unreachable-header',
        defaultMessage: 'Port {port} is not reachable from the internet',
    },
    portUnreachableBody: {
        id: 'app.vps.instance.port-unreachable-body',
        defaultMessage:
            'The server process is running, but external connections to {host}:{port} timed out. Check your VPS firewall (ufw / firewalld) and cloud provider security group rules.',
    },
    recheckPort: { id: 'app.vps.instance.recheck-port', defaultMessage: 'Recheck port' },
    externalReadonlyHeader: {
        id: 'app.vps.instance.external-readonly-header',
        defaultMessage: 'Externally managed server (read-only monitoring)',
    },
    externalReadonlyBodyUnit: {
        id: 'app.vps.instance.external-readonly-body-unit',
        defaultMessage:
            'Running via systemd service "{unit}" under another Linux user. Live metrics and logs are readable, while power controls, console commands, and file writes require permission from that account or root.',
    },
    externalReadonlyBody: {
        id: 'app.vps.instance.external-readonly-body',
        defaultMessage:
            'This server directory or running process belongs to another Linux user. Live status and logs are readable, while power controls, console commands, and file writes are unavailable for the current SSH account.',
    },
    oomBannerHeader: {
        id: 'app.vps.instance.oom-header',
        defaultMessage: 'Server stopped with exit code 137 (likely Out-Of-Memory)',
    },
    oomBannerBody: {
        id: 'app.vps.instance.oom-body',
        defaultMessage:
            'Linux OOM killer terminated the server process. Lower -Xmx memory allocation or upgrade VPS RAM.',
    },
    adjustMemoryBtn: {
        id: 'app.vps.instance.oom-adjust-memory',
        defaultMessage: 'Adjust memory',
    },
    runtimeSettings: {
        id: 'app.vps.instance.runtime-settings',
        defaultMessage: 'Runtime settings',
    },
    commandNotRunning: {
        id: 'app.vps.instance.command-not-running',
        defaultMessage: 'Start the server to send console commands',
    },
    exportedTitle: {
        id: 'app.vps.console.exported',
        defaultMessage: 'Sanitized console log saved',
    },
    consoleTab: { id: 'app.servers.detail.console', defaultMessage: 'Console' },
    propertiesTab: { id: 'app.vps.instance.tab.properties', defaultMessage: 'server.properties' },
    resourcesTab: { id: 'app.vps.instance.tab.resources', defaultMessage: 'Instance Resources' },
    communityTab: { id: 'app.vps.instance.tab.community', defaultMessage: 'Community Resources' },
    cardStatus: { id: 'app.vps.instance.card.status', defaultMessage: 'Status' },
    cardAddress: { id: 'app.vps.instance.card.address', defaultMessage: 'Server Address' },
    cardMemory: { id: 'app.vps.instance.card.memory', defaultMessage: 'Memory Usage' },
    cardPlayers: { id: 'app.vps.instance.card.players', defaultMessage: 'Players' },
    statusRunning: { id: 'app.vps.instance.status.running', defaultMessage: 'Running' },
    statusStopped: { id: 'app.vps.instance.status.stopped', defaultMessage: 'Stopped' },
    statusCrashed: { id: 'app.vps.instance.status.crashed', defaultMessage: 'Crashed' },
    statusOom: { id: 'app.vps.instance.status.oom', defaultMessage: 'OOM Killed' },
    copyAddress: { id: 'app.vps.instance.copy-address', defaultMessage: 'Copy address' },
    liveStreamTag: { id: 'app.vps.console.live-stream', defaultMessage: 'Live' },
})

const tabLinks = computed(() => [
    { label: formatMessage(messages.consoleTab), href: 'console', icon: TerminalSquareIcon },
    { label: formatMessage(messages.propertiesTab), href: 'properties', icon: SettingsIcon },
    { label: formatMessage(messages.resourcesTab), href: 'resources', icon: PackageIcon },
    { label: formatMessage(messages.communityTab), href: 'community', icon: CompassIcon },
])

const isRunning = computed(() => metrics.value?.status === 'running')

const serverAddress = computed(() => {
    if (!instance.value) return ''
    const host = node.value?.host ?? '127.0.0.1'
    return `${host}:${instance.value.port}`
})

const statusLabel = computed(() => {
    switch (metrics.value?.status) {
        case 'running':
            return formatMessage(messages.statusRunning)
        case 'oom_killed':
            return formatMessage(messages.statusOom)
        case 'crashed':
            return formatMessage(messages.statusCrashed)
        default:
            return formatMessage(messages.statusStopped)
    }
})

const statusDotClass = computed(() => {
    switch (metrics.value?.status) {
        case 'running':
            return 'bg-[var(--color-green)]'
        case 'oom_killed':
        case 'crashed':
            return 'bg-[var(--color-red)]'
        default:
            return 'bg-[var(--color-text-tertiary)]'
    }
})

const memoryPercent = computed(() => {
    const m = metrics.value
    if (!m || m.allocatedBytes <= 0) return 0
    return Math.min(100, Math.round((m.rssBytes / m.allocatedBytes) * 100))
})

const versionSubtitle = computed(() => {
    if (!instance.value) return ''
    const type = instance.value.serverType
    const ver = instance.value.gameVersion
    const loader = instance.value.loaderVersion
    return loader ? `${ver}-${type}-${loader}` : `${type} ${ver}`
})

const quickCommands = [
    { label: 'list', command: 'list' },
    { label: 'save-all', command: 'save-all' },
    { label: 'whitelist list', command: 'whitelist list' },
    { label: 'stop', command: 'stop', color: 'red' as const },
]

async function copyAddress() {
    if (!serverAddress.value) return
    try {
        await navigator.clipboard.writeText(serverAddress.value)
        copiedAddress.value = true
        setTimeout(() => {
            copiedAddress.value = false
        }, 1600)
    } catch {
        // Ignore clipboard errors in restricted contexts
    }
}

async function loadInitialConsoleFallback(lease: NonNullable<typeof consoleLease>) {
    consoleLoading.value = true
    try {
        const chunk = await vpsApi.consoleReadTail(lease.instanceId, MAX_LIVE_CONSOLE_LINES)
        if (consoleLease !== lease) return
        liveConsoleState.clear()
        if (chunk.lines.length > 0) {
            await liveConsoleState.addLegacyLog(chunk.lines.join('\n'))
        }
        liveStartOffset = chunk.startOffset
        liveEndOffset = chunk.endOffset
        liveHasMoreHistory.value = chunk.hasMoreHistory
        connectionState.value = 'connected'
        connectionMessage.value = undefined
    } catch (error) {
        if (consoleLease === lease) {
            connectionState.value = 'disconnected'
            connectionMessage.value = errorText(error)
        }
    } finally {
        if (consoleLease === lease) {
            consoleLoading.value = false
            fallbackTimer ??= setInterval(() => void pollFallback(), 500)
        }
    }
}

async function openConsole() {
    if (disposed || activeTab.value !== 0 || !instance.value) return
    releaseConsole()
    const lease = { instanceId: instanceId.value, token: crypto.randomUUID() }
    consoleLease = lease
    consoleLoading.value = true

    try {
        // Register the event listener BEFORE subscribing so the initial 600-line
        // snapshot and all subsequent incremental deltas arrive in exact order
        // with zero gap.
        const unlisten = await listenVpsConsoleLog((event) => {
            if (consoleLease !== lease || event.instanceId !== lease.instanceId) return
            if (event.ended) {
                streamActive = false
                void loadInitialConsoleFallback(lease)
                return
            }
            if (event.reset) {
                liveConsoleState.clear()
            }
            if (event.lines.length > 0) {
                void liveConsoleState.addLegacyLog(event.lines.join('\n'))
            }
            if (event.startOffset !== undefined) {
                liveStartOffset = event.startOffset
            }
            if (event.endOffset !== undefined) {
                liveEndOffset = event.endOffset
            }
            if (event.hasMoreHistory !== undefined) {
                liveHasMoreHistory.value = event.hasMoreHistory
            }
            consoleLoading.value = false
            connectionState.value = 'connected'
            connectionMessage.value = undefined
        })
        if (consoleLease !== lease) {
            unlisten()
            return
        }
        unlistenConsole = unlisten
        streamActive = true
        await vpsApi.consoleStreamStart(lease.instanceId, lease.token)
        if (consoleLease !== lease) {
            await vpsApi.consoleStreamStop(lease.instanceId, lease.token)
        }
    } catch {
        if (consoleLease === lease) {
            streamActive = false
            await loadInitialConsoleFallback(lease)
        }
    }
}

function handleReturnToLive() {
    historyPages.value = []
    historyConsoleState.clear()
}

function releaseConsole() {
    if (fallbackTimer !== null) clearInterval(fallbackTimer)
    fallbackTimer = null
    const lease = consoleLease
    consoleLease = null
    streamActive = false
    unlistenConsole?.()
    unlistenConsole = null
    historyPages.value = []
    historyConsoleState.clear()
    if (lease) void vpsApi.consoleStreamStop(lease.instanceId, lease.token).catch(() => {})
}

watch(activeTab, (tab) => {
    if (tab === 0) void openConsole()
    else releaseConsole()
})

let pollInFlight = false
let routeGeneration = 0

async function pollMetrics() {
    if (disposed || pollInFlight) return
    pollInFlight = true
    const gen = routeGeneration
    const targetId = instanceId.value
    try {
        const m = await vpsApi.getInstanceMetrics(targetId)
        if (disposed || gen !== routeGeneration || instanceId.value !== targetId) return
        metrics.value = m
        if (fallbackTimer === null) {
            connectionState.value = 'connected'
            connectionMessage.value = undefined
        }
    } catch (error) {
        if (disposed || gen !== routeGeneration) return
        connectionState.value = 'disconnected'
        connectionMessage.value = errorText(error)
    } finally {
        pollInFlight = false
    }
}

let fallbackInFlight = false

async function pollFallback() {
    const lease = consoleLease
    if (!lease || disposed || streamActive || consoleLoading.value || fallbackInFlight) return
    fallbackInFlight = true
    const offset = liveEndOffset
    try {
        const delta = await vpsApi.consolePollDelta(lease.instanceId, offset)
        if (consoleLease !== lease || liveEndOffset !== offset || streamActive) return
        if (delta.reset) {
            liveConsoleState.clear()
            liveStartOffset = delta.startOffset
            liveHasMoreHistory.value = delta.hasMoreHistory
        } else if (delta.endOffset < offset) {
            return
        }
        if (delta.lines.length > 0) {
            void liveConsoleState.addLegacyLog(delta.lines.join('\n'))
        }
        liveEndOffset = delta.endOffset
        connectionState.value = 'connected'
        connectionMessage.value = undefined
    } catch (error) {
        if (consoleLease !== lease) return
        connectionState.value = 'disconnected'
        connectionMessage.value = errorText(error)
    } finally {
        fallbackInFlight = false
    }
}

async function handleLoadOlderLogs() {
    const lease = consoleLease
    const currentCursor = viewingHistory.value
        ? historyPages.value[historyPages.value.length - 1]
        : null
    const beforeOffset = currentCursor ? currentCursor.startOffset : liveStartOffset
    if (loadingHistory.value || beforeOffset <= 0) return

    loadingHistory.value = true
    try {
        const chunk = await vpsApi.consoleLoadOlder(instanceId.value, beforeOffset)
        if (disposed || consoleLease !== lease) return
        if (chunk.lines.length === 0) {
            if (currentCursor) {
                historyPages.value = [
                    ...historyPages.value.slice(0, -1),
                    { ...currentCursor, hasMoreHistory: false },
                ]
            } else {
                liveHasMoreHistory.value = false
            }
            return
        }

        // Display the fetched history page first, and ONLY advance the
        // pagination cursor once the page has actually been rendered.
        historyConsoleState.clear()
        await historyConsoleState.addLegacyLog(chunk.lines.join('\n'))
        if (disposed || consoleLease !== lease || historyConsoleState.output.value.length === 0) {
            return
        }
        historyPages.value = [
            ...historyPages.value,
            {
                startOffset: chunk.startOffset,
                endOffset: chunk.endOffset,
                hasMoreHistory: chunk.hasMoreHistory,
            },
        ]
    } catch (error) {
        addNotification({ type: 'error', title: errorText(error) })
    } finally {
        loadingHistory.value = false
    }
}

async function handleLoadNewerLogs() {
    const lease = consoleLease
    if (loadingHistory.value || historyPages.value.length === 0) return
    if (historyPages.value.length === 1) {
        handleReturnToLive()
        return
    }

    const newerPage = historyPages.value[historyPages.value.length - 2]
    loadingHistory.value = true
    try {
        const chunk = await vpsApi.consoleLoadOlder(instanceId.value, newerPage.endOffset)
        if (disposed || consoleLease !== lease) return
        if (chunk.lines.length === 0) {
            handleReturnToLive()
            return
        }

        historyConsoleState.clear()
        await historyConsoleState.addLegacyLog(chunk.lines.join('\n'))
        if (disposed || consoleLease !== lease || historyConsoleState.output.value.length === 0) {
            return
        }
        historyPages.value = [
            ...historyPages.value.slice(0, -2),
            {
                startOffset: chunk.startOffset,
                endOffset: chunk.endOffset,
                hasMoreHistory: chunk.hasMoreHistory,
            },
        ]
    } catch (error) {
        addNotification({ type: 'error', title: errorText(error) })
    } finally {
        loadingHistory.value = false
    }
}

async function handleSendCommand(cmd: string) {
    if (isRunning.value && metrics.value?.externallyManaged) {
        addNotification({
            type: 'warning',
            title: formatMessage(vpsPermissionMessages.noPermissionTitle),
            text: formatMessage(vpsPermissionMessages.externalConsoleReadonly),
        })
        return
    }
    try {
        await vpsApi.consoleSendCommand(instanceId.value, cmd)
        if (!streamActive) {
            setTimeout(() => void pollFallback(), 100)
        }
    } catch (error) {
        addNotification({
            type: 'error',
            title: formatVpsActionError(error, formatMessage),
        })
    }
}

async function handleExportSanitizedLog() {
    try {
        const text = await vpsApi.consoleExportSanitized(instanceId.value)
        const filePath = await save({
            defaultPath: `${instance.value?.id ?? 'vps'}-console-sanitized.log`,
        })
        if (filePath) {
            await writeTextFile(filePath, text)
            addNotification({
                type: 'success',
                title: formatMessage(messages.exportedTitle),
            })
        }
    } catch (error) {
        addNotification({ type: 'error', title: errorText(error) })
    }
}

async function handleReconnect() {
    connectionState.value = 'reconnecting'
    try {
        await vpsApi.connectNode(nodeId.value)
        await openConsole()
        await pollMetrics()
    } catch (error) {
        if (node.value && isHostKeyMismatchError(error)) {
            try {
                const probe = await vpsApi.probeHostKey(node.value.host, node.value.port)
                if (probe.status !== 'trusted') {
                    connectionState.value = 'disconnected'
                    connectionMessage.value = errorText(error)
                    hostKeyModal.value?.show(probe)
                    return
                }
            } catch {
                // Fall through to standard disconnected state
            }
        }
        connectionState.value = 'disconnected'
        connectionMessage.value = errorText(error)
    }
}

async function handleHostKeyTrusted(probe: VpsHostKeyProbeResult, replaceMismatch: boolean) {
    try {
        await vpsApi.trustHostKey(
            probe.host,
            probe.port,
            probe.keyAlgorithm,
            probe.fingerprintSha256,
            replaceMismatch,
        )
        hostKeyModal.value?.hide()
        await handleReconnect()
    } catch (error) {
        hostKeyModal.value?.hide()
        connectionState.value = 'disconnected'
        connectionMessage.value = errorText(error)
        addNotification({ type: 'error', title: errorText(error) })
    }
}

provideConsoleManager({
    logLines: displayedLogLines,
    readonly: false,
    showCommandInput: true,
    sendCommand: (cmd) => void handleSendCommand(cmd),
    disableCommandInput: computed(
        () => !isRunning.value || Boolean(metrics.value?.externallyManaged),
    ),
    disableCommandInputTooltip: computed(() =>
        isRunning.value && metrics.value?.externallyManaged
            ? formatMessage(vpsPermissionMessages.externalConsoleReadonly)
            : formatMessage(messages.commandNotRunning),
    ),
    quickCommands,
    connectionState,
    connectionMessage,
    onReconnect: handleReconnect,
    hasMoreHistory,
    loadingHistory,
    onLoadOlderLogs: handleLoadOlderLogs,
    viewingHistory,
    historyPageNumber,
    onLoadNewerLogs: handleLoadNewerLogs,
    onReturnToLive: handleReturnToLive,
    loading: consoleLoading,
    emptyStateType: 'server',
    clearDisabled: viewingHistory,
    onClear: () => {
        if (!viewingHistory.value) liveConsoleState.clear()
    },
    onExportLog: handleExportSanitizedLog,
    prepareShareContent: () => vpsApi.consoleExportSanitized(instanceId.value),
})

async function checkPort() {
    const gen = routeGeneration
    const targetInstanceId = instanceId.value
    if (!isRunning.value) {
        portCheck.value = null
        return
    }
    try {
        const result = await vpsApi.checkInstancePort(targetInstanceId)
        if (disposed || gen !== routeGeneration) return
        portCheck.value = result
    } catch {
        if (disposed || gen !== routeGeneration) return
        portCheck.value = null
    }
}

async function handleStartStop() {
    if (instance.value) {
        const warningText = getUncontrollableWarningText(
            metrics.value,
            instance.value.workDir,
            isRunning.value ? 'stop' : 'start',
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
    }
    actionBusy.value = true
    try {
        if (isRunning.value) {
            await vpsApi.stopInstance(instanceId.value)
            portCheck.value = null
        } else {
            await vpsApi.startInstance(instanceId.value)
            if (portCheckTimer) clearTimeout(portCheckTimer)
            portCheckTimer = setTimeout(() => {
                portCheckTimer = null
                if (!disposed) void checkPort()
            }, 8000)
        }
        if (metricsFollowupTimer) clearTimeout(metricsFollowupTimer)
        metricsFollowupTimer = setTimeout(() => {
            metricsFollowupTimer = null
            if (!disposed) void pollMetrics()
        }, 1000)
    } catch (error) {
        addNotification({ type: 'error', title: formatVpsActionError(error, formatMessage) })
    } finally {
        actionBusy.value = false
    }
}

async function handleRestart() {
    if (instance.value) {
        const warningText = getUncontrollableWarningText(
            metrics.value,
            instance.value.workDir,
            'restart',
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
    }
    actionBusy.value = true
    try {
        await vpsApi.restartInstance(instanceId.value)
        if (portCheckTimer) clearTimeout(portCheckTimer)
        portCheckTimer = setTimeout(() => {
            portCheckTimer = null
            if (!disposed) void checkPort()
        }, 8000)
        if (metricsFollowupTimer) clearTimeout(metricsFollowupTimer)
        metricsFollowupTimer = setTimeout(() => {
            metricsFollowupTimer = null
            if (!disposed) void pollMetrics()
        }, 1200)
    } catch (error) {
        addNotification({ type: 'error', title: formatVpsActionError(error, formatMessage) })
    } finally {
        actionBusy.value = false
    }
}

async function handleForceKill() {
    if (instance.value) {
        const warningText = getUncontrollableWarningText(
            metrics.value,
            instance.value.workDir,
            'kill',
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
    }
    actionBusy.value = true
    try {
        await vpsApi.killInstance(instanceId.value)
        portCheck.value = null
        setTimeout(() => void pollMetrics(), 800)
    } catch (error) {
        addNotification({ type: 'error', title: formatVpsActionError(error, formatMessage) })
    } finally {
        actionBusy.value = false
    }
}

const renameTargetId = ref<string | null>(null)
const removeTarget = ref<{ id: string; name: string; workDir: string } | null>(null)

function openSettings() {
    if (!instance.value) return
    settingsModal.value?.show()
}

function handleSettingsUpdated(updated: VpsInstanceData) {
    if (instance.value?.id !== updated.id) return
    const portChanged = instance.value.port !== updated.port
    instance.value = updated
    if (portChanged) {
        portCheck.value = null
    }
}

function openRename() {
    if (!instance.value) return
    renameTargetId.value = instance.value.id
    renameValue.value = instance.value.name
    renameModal.value?.show()
}

async function confirmRename() {
    const targetId = renameTargetId.value
    if (!targetId || targetId !== instanceId.value || !renameValue.value.trim()) return
    try {
        const updated = await vpsApi.updateInstance({
            instanceId: targetId,
            name: renameValue.value.trim(),
        })
        if (instanceId.value === targetId) {
            instance.value = updated
        }
        renameTargetId.value = null
        renameModal.value?.hide()
    } catch (error) {
        addNotification({ type: 'error', title: errorText(error) })
    }
}

function openRemoveModal() {
    if (!instance.value) return
    removeTarget.value = {
        id: instance.value.id,
        name: instance.value.name,
        workDir: instance.value.workDir,
    }
    removeMode.value = 'unmanage'
    destroyConfirmInput.value = ''
    deleteModal.value?.show()
}

function handleRemoveModalHidden() {
    removeTarget.value = null
    destroyConfirmInput.value = ''
}

const canConfirmDestroy = computed(
    () =>
        removeMode.value === 'destroy' &&
        !!removeTarget.value &&
        removeTarget.value.id === instanceId.value &&
        destroyConfirmInput.value.trim() === removeTarget.value.name,
)

async function confirmRemoveInstance() {
    const target = removeTarget.value
    if (removingInstance.value || !target || target.id !== instanceId.value) return
    if (removeMode.value === 'destroy' && !canConfirmDestroy.value) return
    removingInstance.value = true
    try {
        releaseConsole()
        if (removeMode.value === 'destroy') {
            await vpsApi.destroyInstance(target.id)
            addNotification({
                type: 'success',
                title: formatMessage(messages.destroyedToast),
            })
        } else {
            await vpsApi.unmanageInstance(target.id)
            addNotification({
                type: 'success',
                title: formatMessage(messages.unmanagedToast),
            })
        }
        removeTarget.value = null
        deleteModal.value?.hide()
        void router.replace(`/multiplayer/remote/nodes/${encodeURIComponent(nodeId.value)}`)
    } catch (error) {
        addNotification({ type: 'error', title: errorText(error) })
    } finally {
        removingInstance.value = false
    }
}

async function loadInstanceForCurrentRoute() {
    const gen = ++routeGeneration
    const targetNodeId = nodeId.value
    const targetInstanceId = instanceId.value
    loadingInitial.value = true
    instance.value = null
    metrics.value = null
    portCheck.value = null
    removeTarget.value = null
    renameTargetId.value = null
    renameModal.value?.hide()
    settingsModal.value?.hide()
    deleteModal.value?.hide()
    clearPendingActionTimers()
    releaseConsole()
    liveConsoleState.clear()
    try {
        const [inst, nodeData, m] = await Promise.all([
            vpsApi.getInstance(targetInstanceId),
            vpsApi.getNode(targetNodeId).catch(() => null),
            vpsApi.getInstanceMetrics(targetInstanceId).catch(() => null),
        ])
        if (disposed || gen !== routeGeneration) return
        instance.value = inst
        node.value = nodeData
        metrics.value = m
    } finally {
        if (gen === routeGeneration) {
            loadingInitial.value = false
        }
    }
    if (disposed || gen !== routeGeneration) return
    if (activeTab.value === 0) void openConsole()
    if (isRunning.value) void checkPort()
}

watch([nodeId, instanceId], () => {
    void loadInstanceForCurrentRoute()
})

onMounted(async () => {
    await loadInstanceForCurrentRoute()
    if (disposed) return
    pollTimer = setInterval(() => void pollMetrics(), 2500)
})

onUnmounted(() => {
    disposed = true
    if (pollTimer) clearInterval(pollTimer)
    clearPendingActionTimers()
    releaseConsole()
    liveConsoleState.clear()
    historyConsoleState.clear()
})
</script>

<template>
    <div class="multiplayer-fixed-render flex min-h-0 w-full flex-1 flex-col gap-3">
        <!-- Header & Power Controls -->
        <div class="flex flex-wrap items-center justify-between gap-3">
            <div class="flex items-center gap-3">
                <Button
                    type="quiet"
                    @click="router.push(`/multiplayer/remote/nodes/${encodeURIComponent(nodeId)}`)"
                >
                    <ArrowLeftIcon />
                    {{ formatMessage(messages.back) }}
                </Button>

                <template v-if="instance">
                    <Avatar
                        v-if="instance.serverType === 'vanilla'"
                        :src="grassBlockIcon"
                        size="36px"
                        class="!rounded-lg !border-0 !bg-transparent !shadow-none"
                    />
                    <ServerIcon
                        v-else
                        :server-type="instance.serverType as ServerTypeId"
                        :server-id="instance.id"
                        size="36px"
                    />
                    <div class="flex flex-col">
                        <div class="flex items-center gap-1.5">
                            <h2 class="m-0 text-lg font-semibold text-[var(--color-text-primary)]">
                                {{ instance.name }}
                            </h2>
                            <Button
                                type="quiet"
                                size="sm"
                                icon-only
                                :aria-label="formatMessage(messages.rename)"
                                @click="openRename"
                            >
                                <PencilIcon />
                            </Button>
                        </div>
                        <span class="text-xs text-[var(--color-text-tertiary)]">
                            {{ versionSubtitle }}
                        </span>
                    </div>
                </template>
            </div>

            <div v-if="instance" class="flex flex-wrap items-center gap-2">
                <Button
                    :type="isRunning ? 'outlined' : 'colored'"
                    :color="isRunning ? 'red' : 'brand'"
                    :loading="actionBusy"
                    @click="handleStartStop"
                >
                    <StopCircleIcon v-if="isRunning" />
                    <PlayIcon v-else />
                    {{ isRunning ? formatMessage(messages.stop) : formatMessage(messages.start) }}
                </Button>
                <Button
                    v-if="isRunning"
                    type="outlined"
                    :disabled="actionBusy"
                    @click="handleRestart"
                >
                    <RotateClockwiseIcon />
                    {{ formatMessage(messages.restart) }}
                </Button>
                <Button
                    v-if="isRunning"
                    type="quiet"
                    color="red"
                    :disabled="actionBusy"
                    @click="handleForceKill"
                >
                    {{ formatMessage(messages.forceKill) }}
                </Button>
                <Button type="outlined" @click="openSettings">
                    <SettingsIcon />
                    {{ formatMessage(messages.runtimeSettings) }}
                </Button>
                <Button type="quiet" color="red" @click="openRemoveModal">
                    <TrashIcon />
                </Button>
            </div>
        </div>

        <EmptyState
            v-if="!loadingInitial && !instance"
            type="error"
            :heading="formatMessage(messages.notFound)"
        />

        <template v-else>
            <Admonition
                v-if="
                    metrics &&
                    ((isRunning && metrics.controllable === false) ||
                        (!isRunning && metrics.writable === false))
                "
                type="info"
                :header="formatMessage(messages.externalReadonlyHeader)"
            >
                {{
                    metrics.externalUnit
                        ? formatMessage(messages.externalReadonlyBodyUnit, {
                              unit: metrics.externalUnit,
                          })
                        : formatMessage(messages.externalReadonlyBody)
                }}
            </Admonition>

            <NavTabs
                mode="local"
                :active-index="activeTab"
                :links="tabLinks"
                @tab-click="activeTab = $event"
            />

            <!-- Tab 0: Simpfun-style Console Dashboard + Live Streaming Terminal -->
            <div v-show="activeTab === 0" class="flex min-h-0 flex-1 flex-col gap-3">
                <div v-if="instance" class="grid grid-cols-1 gap-2.5 sm:grid-cols-2 xl:grid-cols-4">
                    <!-- Status card -->
                    <div
                        class="flex flex-col justify-between gap-1 rounded-xl border border-solid border-surface-4 bg-surface-2 px-3.5 py-2.5"
                    >
                        <span class="text-xs text-[var(--color-text-tertiary)]">
                            {{ formatMessage(messages.cardStatus) }}
                        </span>
                        <div class="flex items-center justify-between gap-2">
                            <span
                                class="inline-flex items-center gap-2 text-sm font-semibold text-[var(--color-text-primary)]"
                            >
                                <span class="size-2.5 rounded-full" :class="statusDotClass" />
                                {{ statusLabel }}
                            </span>
                            <TagItem v-if="isRunning && connectionState === 'connected'" as="span">
                                {{ formatMessage(messages.liveStreamTag) }}
                            </TagItem>
                        </div>
                    </div>

                    <!-- Server address card -->
                    <div
                        class="flex flex-col justify-between gap-1 rounded-xl border border-solid border-surface-4 bg-surface-2 px-3.5 py-2.5"
                    >
                        <span class="text-xs text-[var(--color-text-tertiary)]">
                            {{ formatMessage(messages.cardAddress) }}
                        </span>
                        <div class="flex items-center justify-between gap-2">
                            <span
                                class="truncate font-mono text-sm font-semibold text-[var(--color-text-primary)]"
                            >
                                {{ serverAddress }}
                            </span>
                            <Button
                                type="quiet"
                                size="sm"
                                icon-only
                                :aria-label="formatMessage(messages.copyAddress)"
                                @click="copyAddress"
                            >
                                <CheckIcon v-if="copiedAddress" />
                                <CopyIcon v-else />
                            </Button>
                        </div>
                    </div>

                    <!-- Memory usage card -->
                    <div
                        class="flex flex-col justify-between gap-1.5 rounded-xl border border-solid border-surface-4 bg-surface-2 px-3.5 py-2.5"
                    >
                        <div class="flex items-center justify-between gap-2 text-xs">
                            <span class="text-[var(--color-text-tertiary)]">
                                {{ formatMessage(messages.cardMemory) }}
                            </span>
                            <span class="font-mono text-[var(--color-text-primary)]">
                                <template v-if="metrics">
                                    {{ formatBytes(metrics.rssBytes) }} /
                                    {{ formatBytes(metrics.allocatedBytes) }}
                                </template>
                                <template v-else>—</template>
                            </span>
                        </div>
                        <ProgressBar
                            :progress="memoryPercent"
                            :max="100"
                            :color="memoryPercent >= 85 ? 'red' : 'green'"
                        />
                    </div>

                    <!-- Players card -->
                    <div
                        class="flex flex-col justify-between gap-1 rounded-xl border border-solid border-surface-4 bg-surface-2 px-3.5 py-2.5"
                    >
                        <span class="text-xs text-[var(--color-text-tertiary)]">
                            {{ formatMessage(messages.cardPlayers) }}
                        </span>
                        <div class="flex items-center justify-between gap-2">
                            <span
                                class="inline-flex items-center gap-1.5 font-mono text-sm font-semibold text-[var(--color-text-primary)]"
                            >
                                <UsersIcon class="size-4 text-[var(--color-text-tertiary)]" />
                                <template v-if="metrics?.playersOnline !== undefined">
                                    {{ metrics.playersOnline }} / {{ metrics.playersMax ?? '?' }}
                                </template>
                                <template v-else-if="portCheck?.playersOnline !== undefined">
                                    {{ portCheck.playersOnline }} /
                                    {{ portCheck.playersMax ?? '?' }}
                                </template>
                                <template v-else>—</template>
                            </span>
                            <span
                                v-if="portCheck?.latencyMs !== undefined"
                                class="font-mono text-xs text-[var(--color-text-tertiary)]"
                            >
                                {{ portCheck.latencyMs }} ms
                            </span>
                        </div>
                    </div>
                </div>

                <ConsolePageLayout>
                    <template #banner>
                        <Admonition
                            v-if="metrics?.status === 'oom_killed'"
                            type="critical"
                            :header="formatMessage(messages.oomBannerHeader)"
                        >
                            <div class="flex flex-wrap items-center justify-between gap-2">
                                <span>{{ formatMessage(messages.oomBannerBody) }}</span>
                                <Button type="outlined" size="sm" @click="openSettings">
                                    <SettingsIcon />
                                    {{ formatMessage(messages.adjustMemoryBtn) }}
                                </Button>
                            </div>
                        </Admonition>
                        <Admonition
                            v-else-if="isRunning && portCheck && !portCheck.reachable"
                            type="warning"
                            :header="
                                formatMessage(messages.portUnreachableHeader, {
                                    port: portCheck.port,
                                })
                            "
                        >
                            <div class="flex flex-wrap items-center justify-between gap-2">
                                <span>
                                    {{
                                        formatMessage(messages.portUnreachableBody, {
                                            host: portCheck.host,
                                            port: portCheck.port,
                                        })
                                    }}
                                </span>
                                <Button type="outlined" size="sm" @click="checkPort">
                                    {{ formatMessage(messages.recheckPort) }}
                                </Button>
                            </div>
                        </Admonition>
                    </template>
                </ConsolePageLayout>
            </div>

            <!-- Tab 1: server.properties Visual & Raw Editor -->
            <div v-if="activeTab === 1" class="min-h-0 flex-1 overflow-y-auto pr-1">
                <VpsPropertiesPanel
                    :instance-id="instanceId"
                    :work-dir="instance?.workDir"
                    :is-running="isRunning"
                    @updated="instance = $event"
                />
            </div>

            <!-- Tab 2: Instance Resources (Mods, Data Packs, Worlds & All Files via SFTP) -->
            <div
                v-if="activeTab === 2 && instance"
                class="flex min-h-0 flex-1 flex-col overflow-y-auto pr-1"
            >
                <VpsResourcesPanel
                    :instance="instance"
                    :is-running="isRunning"
                    @updated="instance = $event"
                />
            </div>

            <!-- Tab 3: Community Resource Acquisition (reuses Discover Content) -->
            <div v-if="activeTab === 3 && instance" class="min-h-0 flex-1 overflow-y-auto pr-1">
                <VpsCommunityPanel :instance="instance" />
            </div>
        </template>

        <NewModal ref="renameModal" :header="formatMessage(messages.rename)" max-width="440px">
            <div class="flex flex-col gap-1">
                <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                    formatMessage(messages.renameLabel)
                }}</label>
                <StyledInput v-model="renameValue" @keydown.enter="confirmRename" />
            </div>
            <template #actions>
                <div class="flex justify-end gap-2">
                    <Button type="outlined" @click="renameModal?.hide()">
                        <XIcon />
                        {{ formatMessage(commonMessages.cancelButton) }}
                    </Button>
                    <Button type="colored" color="brand" @click="confirmRename">
                        {{ formatMessage(commonMessages.saveButton) }}
                    </Button>
                </div>
            </template>
        </NewModal>

        <NewModal
            ref="deleteModal"
            :header="formatMessage(messages.deleteTitle)"
            :fade="removeMode === 'destroy' ? 'danger' : 'standard'"
            max-width="520px"
            :closable="!removingInstance"
            :close-on-click-outside="!removingInstance"
            :disable-close="removingInstance"
            :on-hide="handleRemoveModalHidden"
        >
            <div class="flex flex-col gap-3">
                <button
                    type="button"
                    class="flex flex-col gap-1 rounded-xl border border-solid p-3.5 text-left transition-colors hover:cursor-pointer"
                    :class="
                        removeMode === 'unmanage'
                            ? 'border-brand bg-surface-3'
                            : 'border-surface-4 bg-surface-2 hover:bg-surface-3'
                    "
                    @click="removeMode = 'unmanage'"
                >
                    <span class="text-sm font-semibold text-[var(--color-text-primary)]">
                        {{ formatMessage(messages.unmanageTitle) }}
                    </span>
                    <span class="text-xs leading-relaxed text-[var(--color-text-tertiary)]">
                        {{ formatMessage(messages.unmanageDesc) }}
                    </span>
                </button>

                <button
                    type="button"
                    class="flex flex-col gap-1 rounded-xl border border-solid p-3.5 text-left transition-colors hover:cursor-pointer"
                    :class="
                        removeMode === 'destroy'
                            ? 'border-[var(--color-red)] bg-surface-3'
                            : 'border-surface-4 bg-surface-2 hover:bg-surface-3'
                    "
                    @click="removeMode = 'destroy'"
                >
                    <span class="text-sm font-semibold text-[var(--color-red)]">
                        {{ formatMessage(messages.destroyTitle) }}
                    </span>
                    <span class="text-xs leading-relaxed text-[var(--color-text-tertiary)]">
                        {{
                            formatMessage(messages.destroyDesc, {
                                workDir: removeTarget?.workDir ?? instance?.workDir ?? '',
                            })
                        }}
                    </span>
                </button>

                <div
                    v-if="removeMode === 'destroy' && removeTarget"
                    class="flex flex-col gap-1.5 pt-1"
                >
                    <label class="text-xs font-medium text-[var(--color-text-tertiary)]">
                        {{
                            formatMessage(messages.destroyConfirmLabel, { name: removeTarget.name })
                        }}
                    </label>
                    <StyledInput
                        v-model="destroyConfirmInput"
                        :placeholder="removeTarget.name"
                        :disabled="removingInstance"
                        @keydown.enter="confirmRemoveInstance"
                    />
                </div>
            </div>

            <template #actions>
                <div class="flex justify-end gap-2">
                    <Button
                        type="outlined"
                        :disabled="removingInstance"
                        @click="deleteModal?.hide()"
                    >
                        <XIcon />
                        {{ formatMessage(commonMessages.cancelButton) }}
                    </Button>
                    <Button
                        v-if="removeMode === 'unmanage'"
                        type="colored"
                        color="brand"
                        :loading="removingInstance"
                        @click="confirmRemoveInstance"
                    >
                        {{ formatMessage(messages.unmanageBtn) }}
                    </Button>
                    <Button
                        v-else
                        type="colored"
                        color="red"
                        :loading="removingInstance"
                        :disabled="!canConfirmDestroy"
                        @click="confirmRemoveInstance"
                    >
                        <TrashIcon />
                        {{ formatMessage(messages.destroyBtn) }}
                    </Button>
                </div>
            </template>
        </NewModal>

        <VpsInstanceSettingsModal
            v-if="instance"
            ref="settingsModal"
            :node-id="nodeId"
            :instance="instance"
            :is-running="isRunning"
            @updated="handleSettingsUpdated"
        />

        <VpsHostKeyModal ref="hostKeyModal" @trust="handleHostKeyTrusted" />
    </div>
</template>
