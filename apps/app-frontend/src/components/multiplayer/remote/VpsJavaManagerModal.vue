<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import { DownloadIcon, RefreshCwIcon } from '@modrinth/assets'
import {
    Admonition,
    Button,
    Checkbox,
    Combobox,
    defineMessages,
    EmptyState,
    injectNotificationManager,
    NewModal,
    ProgressBar,
    StyledInput,
    TagItem,
    useFormatBytes,
    useVIntl,
} from '@modrinth/ui'
import { computed, onUnmounted, ref, watch } from 'vue'

import { createServerDownloadBridge } from '@/composables/server-download-bridge'
import { errorText } from '@/helpers/error-text'
import {
    listenVpsJavaProgress,
    parseVpsDiskSpaceError,
    vpsApi,
    type VpsJavaInstallProgressEvent,
    type VpsJavaRuntime,
    type VpsJavaVendor,
} from '@/helpers/vps'
import { formatVpsActionError } from '@/helpers/vps-errors'
import { injectDownloadManager } from '@/providers/download-manager'

const props = defineProps<{
    nodeId: string
    osPrettyName?: string
}>()

const emit = defineEmits<{
    updated: [runtimes: VpsJavaRuntime[]]
}>()

const { formatMessage } = useVIntl()
const formatBytes = useFormatBytes()
const { addNotification } = injectNotificationManager()

let downloadManager: ReturnType<typeof injectDownloadManager> | null = null
try {
    downloadManager = injectDownloadManager()
} catch {
    // Fallback if rendered outside DownloadManager provider
}

const modal = ref<InstanceType<typeof NewModal> | null>(null)
const spaceConfirmModal = ref<InstanceType<typeof NewModal> | null>(null)
const spaceCheckFailureReason = ref<'MKDIR_FAILED' | 'DF_FAILED' | 'PARSE_FAILED' | null>(null)
const runtimes = ref<VpsJavaRuntime[]>([])
const detecting = ref(false)
const installing = ref(false)
const errorMessage = ref<string | null>(null)
const installProgress = ref<VpsJavaInstallProgressEvent | null>(null)
let unlistenProgress: (() => void) | null = null

const installVendor = ref<VpsJavaVendor>('temurin')
const installMajor = ref<number>(21)
const mirrorUrl = ref('')
const preferLocalUpload = ref(false)

const messages = defineMessages({
    title: { id: 'app.vps.java.title', defaultMessage: 'Remote Java Runtimes' },
    detect: { id: 'app.vps.java.detect', defaultMessage: 'Scan host Java' },
    installSection: {
        id: 'app.vps.java.install-section',
        defaultMessage: 'Install isolated JDK into ~/.axolotl/runtimes/',
    },
    vendor: { id: 'app.vps.java.vendor', defaultMessage: 'Distribution' },
    version: { id: 'app.vps.java.version', defaultMessage: 'Java Version' },
    mirrorPlaceholder: {
        id: 'app.vps.java.mirror-placeholder',
        defaultMessage: 'Optional HTTPS mirror URL for the latest official archive',
    },
    localUploadFallback: {
        id: 'app.vps.java.local-upload',
        defaultMessage: 'Download locally and upload via SFTP (for restricted VPS networks)',
    },
    installBtn: { id: 'app.vps.java.install-btn', defaultMessage: 'Install isolated Java' },
    managedTag: { id: 'app.vps.java.managed-tag', defaultMessage: 'Isolated' },
    systemTag: { id: 'app.vps.java.system-tag', defaultMessage: 'System' },
    emptyHeading: { id: 'app.vps.java.empty-heading', defaultMessage: 'No Java runtimes detected' },
    emptyDesc: {
        id: 'app.vps.java.empty-desc',
        defaultMessage: 'Scan the host or install an isolated Java runtime below without root.',
    },
    installedSuccess: {
        id: 'app.vps.java.installed-success',
        defaultMessage: 'Installed Java {version}',
    },
    dragonwellOsWarningHeader: {
        id: 'app.vps.java.dragonwell-os-warning-header',
        defaultMessage: 'Not running Alibaba Cloud Linux 3',
    },
    dragonwellOsWarningBody: {
        id: 'app.vps.java.dragonwell-os-warning-body',
        defaultMessage:
            'Alibaba Dragonwell is primarily optimized for Alibaba Cloud Linux 3. Your host OS ({os}) is a different distribution; Eclipse Temurin, Azul Zulu, or Amazon Corretto is usually recommended instead.',
    },
    semeruWarningHeader: {
        id: 'app.vps.java.semeru-warning-header',
        defaultMessage: 'OpenJ9 compatibility notice',
    },
    semeruWarningBody: {
        id: 'app.vps.java.semeru-warning-body',
        defaultMessage:
            'IBM Semeru (OpenJ9) uses less memory and suits low-spec VPS hosts, but has weaker compatibility with some Minecraft mods and plugins. If you encounter crashes, switch to a HotSpot distribution such as Eclipse Temurin or Azul Zulu.',
    },
    stageResolving: {
        id: 'app.vps.java.stage.resolving',
        defaultMessage: 'Resolving download URL...',
    },
    stageCheckingSpace: {
        id: 'app.vps.java.stage.checking-space',
        defaultMessage: 'Checking free disk space on the VPS...',
    },
    stageDownloading: {
        id: 'app.vps.java.stage.downloading',
        defaultMessage: 'Downloading JDK...',
    },
    stageUploading: {
        id: 'app.vps.java.stage.uploading',
        defaultMessage: 'Uploading JDK via SFTP...',
    },
    stageExtracting: {
        id: 'app.vps.java.stage.extracting',
        defaultMessage: 'Extracting & verifying JDK...',
    },
    spaceUnknownTitle: {
        id: 'app.vps.java.space-unknown.title',
        defaultMessage: 'Unable to confirm free VPS disk space',
    },
    spaceUnknownBody: {
        id: 'app.vps.java.space-unknown.body',
        defaultMessage:
            'Unable to confirm free disk space on the VPS. Continuing the installation may fail if disk space runs out.',
    },
    spaceReasonMkdir: {
        id: 'app.vps.java.space-reason.mkdir',
        defaultMessage: 'Reason: failed to create ~/.axolotl/runtimes directory on the VPS.',
    },
    spaceReasonDf: {
        id: 'app.vps.java.space-reason.df',
        defaultMessage: 'Reason: failed to execute df on ~/.axolotl/runtimes.',
    },
    spaceReasonParse: {
        id: 'app.vps.java.space-reason.parse',
        defaultMessage: 'Reason: could not parse available disk space from df output.',
    },
    retrySpaceCheck: {
        id: 'app.vps.java.space-unknown.retry',
        defaultMessage: 'Retry check',
    },
    continueInstall: {
        id: 'app.vps.java.space-unknown.continue',
        defaultMessage: 'Continue installation',
    },
    insufficientSpaceError: {
        id: 'app.vps.java.space-insufficient',
        defaultMessage:
            'Insufficient VPS disk space for the JDK: {available} MiB available, approximately {required} MiB required.',
    },
})

const vendorOptions = [
    { value: 'temurin' as const, label: 'Eclipse Temurin (Adoptium)' },
    { value: 'zulu' as const, label: 'Azul Zulu' },
    { value: 'dragonwell' as const, label: 'Alibaba Dragonwell' },
    { value: 'corretto' as const, label: 'Amazon Corretto (AWS)' },
    { value: 'graalvm' as const, label: 'Oracle GraalVM' },
    { value: 'semeru' as const, label: 'IBM Semeru (OpenJ9)' },
]

const supportedMajorsByVendor: Record<VpsJavaVendor, number[]> = {
    temurin: [25, 21, 17, 11, 8],
    zulu: [25, 21, 17, 11, 8],
    dragonwell: [25, 21, 17, 11, 8],
    corretto: [25, 21, 17, 11, 8],
    graalvm: [25, 21, 17],
    semeru: [25, 21, 17, 11, 8],
}

const majorOptions = computed(() =>
    supportedMajorsByVendor[installVendor.value].map((v) => ({
        value: v,
        label: `Java ${v}`,
    })),
)

const showDragonwellOsWarning = computed(() => {
    if (installVendor.value !== 'dragonwell') return false
    const os = (props.osPrettyName ?? '').toLocaleLowerCase()
    return !os.includes('alibaba cloud linux 3')
})

watch(installVendor, (vendor) => {
    const supported = supportedMajorsByVendor[vendor]
    if (!supported.includes(installMajor.value)) {
        installMajor.value = supported[0] ?? 21
    }
})

async function show(initial?: VpsJavaRuntime[]) {
    errorMessage.value = null
    if (initial) runtimes.value = initial
    modal.value?.show()
    if (!runtimes.value.length) {
        await handleDetect()
    }
}

function hide() {
    modal.value?.hide()
}

async function handleDetect() {
    detecting.value = true
    errorMessage.value = null
    try {
        runtimes.value = await vpsApi.detectJava(props.nodeId)
        emit('updated', runtimes.value)
    } catch (error) {
        errorMessage.value = formatVpsActionError(error, formatMessage)
    } finally {
        detecting.value = false
    }
}

const progressPercent = computed(() => {
    const p = installProgress.value
    if (!p || !p.totalBytes || p.totalBytes <= 0) return 0
    return Math.min(100, Math.round((p.downloadedBytes / p.totalBytes) * 100))
})

const progressStageLabel = computed(() => {
    switch (installProgress.value?.stage) {
        case 'checking_space':
            return formatMessage(messages.stageCheckingSpace)
        case 'downloading':
            return formatMessage(messages.stageDownloading)
        case 'uploading':
            return formatMessage(messages.stageUploading)
        case 'extracting':
            return formatMessage(messages.stageExtracting)
        default:
            return formatMessage(messages.stageResolving)
    }
})

const spaceFailureReasonLabel = computed(() => {
    switch (spaceCheckFailureReason.value) {
        case 'MKDIR_FAILED':
            return formatMessage(messages.spaceReasonMkdir)
        case 'DF_FAILED':
            return formatMessage(messages.spaceReasonDf)
        case 'PARSE_FAILED':
            return formatMessage(messages.spaceReasonParse)
        default:
            return ''
    }
})

function handleRetrySpaceCheck() {
    spaceConfirmModal.value?.hide()
    void handleInstall(false)
}

function handleContinueWithoutSpaceCheck() {
    spaceConfirmModal.value?.hide()
    void handleInstall(true)
}

async function handleInstall(ignoreSpaceCheckFailure = false) {
    if (installing.value) return
    installing.value = true
    errorMessage.value = null
    installProgress.value = null

    const snapNodeId = props.nodeId
    const snapVendor = installVendor.value
    const snapMajor = installMajor.value
    const snapMirrorUrl = mirrorUrl.value.trim() || undefined
    const snapPreferLocalUpload = preferLocalUpload.value

    const vendorLabel = vendorOptions.find((o) => o.value === snapVendor)?.label ?? snapVendor
    const jobId = `vps-jdk-${snapNodeId}-${snapVendor}-${snapMajor}-${Date.now()}`
    const bridge = downloadManager
        ? createServerDownloadBridge(downloadManager, jobId, {
              title: `JDK ${snapMajor} (${vendorLabel}) · VPS`,
              icon: null,
              provider: 'minecraft',
          })
        : null

    let lastDownloaded = 0
    let lastTotal: number | null = null

    try {
        unlistenProgress?.()
        unlistenProgress = null
        unlistenProgress = await listenVpsJavaProgress((ev) => {
            if (
                ev.nodeId !== snapNodeId ||
                ev.vendor !== snapVendor ||
                ev.majorVersion !== snapMajor
            ) {
                return
            }
            installProgress.value = ev
            const total = ev.totalBytes ?? null
            lastDownloaded = ev.downloadedBytes
            lastTotal = total
            const speed = ev.speedBytesPerSec ?? null
            const eta =
                speed && speed > 0 && total && total > ev.downloadedBytes
                    ? Math.round((total - ev.downloadedBytes) / speed)
                    : null
            bridge?.update({ downloaded: ev.downloadedBytes, total }, speed, eta)
        })

        const installed = await vpsApi.installJava({
            nodeId: snapNodeId,
            vendor: snapVendor,
            majorVersion: snapMajor,
            mirrorUrl: snapMirrorUrl,
            preferLocalUpload: snapPreferLocalUpload,
            ignoreSpaceCheckFailure,
        })
        bridge?.complete(true, {
            downloaded: lastTotal ?? lastDownloaded,
            total: lastTotal,
        })
        runtimes.value = await vpsApi.listJava(snapNodeId)
        emit('updated', runtimes.value)
        addNotification({
            type: 'success',
            title: formatMessage(messages.installedSuccess, { version: installed.version }),
            text: installed.javaPath,
        })
    } catch (error) {
        bridge?.complete(false, { downloaded: lastDownloaded, total: lastTotal })
        const raw = errorText(error)
        const parsed = parseVpsDiskSpaceError(raw)
        if (parsed?.kind === 'check_failed') {
            spaceCheckFailureReason.value = parsed.reason
            spaceConfirmModal.value?.show()
        } else if (parsed?.kind === 'insufficient') {
            errorMessage.value = formatMessage(messages.insufficientSpaceError, {
                available: parsed.availableMib,
                required: parsed.requiredMib,
            })
        } else {
            errorMessage.value = formatVpsActionError(error, formatMessage)
        }
    } finally {
        unlistenProgress?.()
        unlistenProgress = null
        installing.value = false
        installProgress.value = null
    }
}

onUnmounted(() => {
    unlistenProgress?.()
})

defineExpose({ show, hide })
</script>

<template>
    <NewModal
        ref="modal"
        :header="formatMessage(messages.title)"
        width="min(42rem, calc(95vw - 4rem))"
        max-width="42rem"
        scrollable
    >
        <div class="flex flex-col gap-4">
            <Admonition v-if="errorMessage" type="critical" :header="errorMessage" />

            <div class="flex items-center justify-between">
                <span class="text-sm font-medium text-[var(--color-text-primary)]">
                    {{ runtimes.length }} Java
                </span>
                <Button type="outlined" size="sm" :loading="detecting" @click="handleDetect">
                    <RefreshCwIcon />
                    {{ formatMessage(messages.detect) }}
                </Button>
            </div>

            <EmptyState
                v-if="runtimes.length === 0 && !detecting"
                type="empty"
                :heading="formatMessage(messages.emptyHeading)"
                :description="formatMessage(messages.emptyDesc)"
            />

            <div v-else class="flex flex-col gap-2">
                <div
                    v-for="rt in runtimes"
                    :key="rt.javaPath"
                    class="flex items-center justify-between gap-3 rounded-xl border border-solid border-surface-4 bg-surface-3 px-3 py-2.5"
                >
                    <div class="min-w-0 flex-1">
                        <div class="flex items-center gap-2">
                            <span class="text-sm font-semibold text-[var(--color-text-primary)]">
                                Java {{ rt.majorVersion }} ({{ rt.version }})
                            </span>
                            <TagItem as="span">
                                {{
                                    rt.managedByAxolotl
                                        ? formatMessage(messages.managedTag)
                                        : formatMessage(messages.systemTag)
                                }}
                            </TagItem>
                            <TagItem v-if="rt.vendor" as="span">{{ rt.vendor }}</TagItem>
                        </div>
                        <span
                            class="mt-0.5 block truncate font-mono text-xs text-[var(--color-text-tertiary)]"
                        >
                            {{ rt.javaPath }}
                        </span>
                    </div>
                </div>
            </div>

            <!-- Isolated JRE installer -->
            <div
                class="flex flex-col gap-3 rounded-xl border border-solid border-surface-4 bg-surface-3 p-3.5"
            >
                <span class="text-sm font-semibold text-[var(--color-text-primary)]">
                    {{ formatMessage(messages.installSection) }}
                </span>
                <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
                    <div class="flex flex-col gap-1">
                        <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                            formatMessage(messages.vendor)
                        }}</label>
                        <Combobox
                            v-model="installVendor"
                            :options="vendorOptions"
                            :disabled="installing"
                        />
                    </div>
                    <div class="flex flex-col gap-1">
                        <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                            formatMessage(messages.version)
                        }}</label>
                        <Combobox
                            v-model="installMajor"
                            :options="majorOptions"
                            :disabled="installing"
                        />
                    </div>
                </div>
                <Admonition
                    v-if="showDragonwellOsWarning"
                    type="warning"
                    :header="formatMessage(messages.dragonwellOsWarningHeader)"
                >
                    {{
                        formatMessage(messages.dragonwellOsWarningBody, {
                            os: osPrettyName || 'Linux',
                        })
                    }}
                </Admonition>
                <Admonition
                    v-else-if="installVendor === 'semeru'"
                    type="warning"
                    :header="formatMessage(messages.semeruWarningHeader)"
                >
                    {{ formatMessage(messages.semeruWarningBody) }}
                </Admonition>
                <StyledInput
                    v-model="mirrorUrl"
                    :placeholder="formatMessage(messages.mirrorPlaceholder)"
                    :disabled="installing"
                />
                <Checkbox
                    v-model="preferLocalUpload"
                    :label="formatMessage(messages.localUploadFallback)"
                />
                <div
                    v-if="installing && installProgress"
                    class="flex flex-col gap-1.5 rounded-lg bg-surface-2 p-2.5"
                >
                    <div class="flex items-center justify-between gap-2 text-xs">
                        <span class="text-[var(--color-text-primary)]">
                            {{ progressStageLabel }}
                        </span>
                        <span class="font-mono text-[var(--color-text-tertiary)]">
                            <template v-if="installProgress.totalBytes">
                                {{ formatBytes(installProgress.downloadedBytes) }} /
                                {{ formatBytes(installProgress.totalBytes) }}
                                ({{ progressPercent }}%)
                            </template>
                            <template v-else-if="installProgress.downloadedBytes > 0">
                                {{ formatBytes(installProgress.downloadedBytes) }}
                            </template>
                            <template v-if="installProgress.speedBytesPerSec">
                                · {{ formatBytes(installProgress.speedBytesPerSec) }}/s
                            </template>
                        </span>
                    </div>
                    <ProgressBar
                        :progress="
                            installProgress.stage === 'extracting'
                                ? 100
                                : installProgress.totalBytes
                                  ? progressPercent
                                  : 0
                        "
                        :max="100"
                        color="brand"
                    />
                </div>
                <div class="flex justify-end">
                    <Button
                        type="colored"
                        color="brand"
                        size="sm"
                        :loading="installing"
                        @click="handleInstall(false)"
                    >
                        <DownloadIcon />
                        {{ formatMessage(messages.installBtn) }}
                    </Button>
                </div>
            </div>
        </div>
    </NewModal>

    <NewModal
        ref="spaceConfirmModal"
        :header="formatMessage(messages.spaceUnknownTitle)"
        fade="warning"
        width="min(34rem, calc(95vw - 4rem))"
        max-width="34rem"
    >
        <div class="flex flex-col gap-3">
            <Admonition type="warning" :header="formatMessage(messages.spaceUnknownBody)">
                <span v-if="spaceFailureReasonLabel">{{ spaceFailureReasonLabel }}</span>
            </Admonition>
        </div>
        <template #actions>
            <div class="flex justify-end gap-2">
                <Button type="outlined" @click="handleRetrySpaceCheck">
                    <RefreshCwIcon />
                    {{ formatMessage(messages.retrySpaceCheck) }}
                </Button>
                <Button type="colored" color="orange" @click="handleContinueWithoutSpaceCheck">
                    <DownloadIcon />
                    {{ formatMessage(messages.continueInstall) }}
                </Button>
            </div>
        </template>
    </NewModal>
</template>
