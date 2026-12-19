<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import { DownloadIcon, RefreshCwIcon } from '@modrinth/assets'
import {
    Admonition,
    Button,
    commonMessages,
    defineMessages,
    injectNotificationManager,
    MultiStageModal,
    NewModal,
    useVIntl,
} from '@modrinth/ui'
import { computed, onBeforeUnmount, ref, toRef, useTemplateRef, watch } from 'vue'
import type { ComponentExposed } from 'vue-component-type-helpers'

import {
    type CreateServerFlowContextValue,
    provideCreateServerFlow,
} from '@/components/multiplayer/servers/create-server-flow'
import type { LocalServerPack } from '@/helpers/servers'
import type { PackRepairSummary, VpsInstanceData, VpsJavaRuntime } from '@/helpers/vps'

import {
    createVpsCreateServerFlowContext,
    provideVpsCreateServerFlow,
} from './create-vps-server-flow'

const props = defineProps<{
    pack?: LocalServerPack
    nodeId: string
    runtimes: VpsJavaRuntime[]
    maxMemoryMb?: number
}>()

const emit = defineEmits<{
    created: [instance: VpsInstanceData]
    runtimesUpdated: [runtimes: VpsJavaRuntime[]]
}>()

const { formatMessage } = useVIntl()
const { addNotification } = injectNotificationManager()

const modal = useTemplateRef<ComponentExposed<typeof MultiStageModal>>('modal')
const spaceConfirmModal = ref<InstanceType<typeof NewModal> | null>(null)

const fallbackModal = ref<InstanceType<typeof NewModal> | null>(null)
const fallbackError = ref('')
const repair = ref<PackRepairSummary>()
let resolveFallback: ((accepted: boolean) => void) | undefined

function finishFallback(accepted: boolean) {
    const resolve = resolveFallback
    resolveFallback = undefined
    resolve?.(accepted)
}

function acceptLocalDownload() {
    finishFallback(true)
    fallbackModal.value?.hide()
}

function confirmLocalDownload(error: string, summary?: PackRepairSummary): Promise<boolean> {
    const dialog = fallbackModal.value
    if (!dialog) return Promise.resolve(false)
    repair.value = summary
    fallbackError.value = error
    return new Promise((resolve) => {
        resolveFallback = resolve
        dialog.show()
    })
}

onBeforeUnmount(() => finishFallback(false))

const ctx = createVpsCreateServerFlowContext({
    confirmLocalDownload,
    modal,
    nodeId: toRef(props, 'nodeId'),
    pack: props.pack,
    runtimes: toRef(props, 'runtimes'),
    hostMaxMemoryMb: toRef(props, 'maxMemoryMb'),
    onRuntimesUpdated: (updated) => emit('runtimesUpdated', updated),
})
// The VPS flow context is a superset of the base CreateServerFlowContext so
// shared stages (TypeStage / InstallStage) work identically to local servers.
provideCreateServerFlow(ctx as unknown as CreateServerFlowContextValue)
provideVpsCreateServerFlow(ctx)

const messages = defineMessages({
    repairTitle: {
        id: 'app.vps.create-instance.repair-title',
        defaultMessage: 'Some modpack files failed to download',
    },
    repairBody: {
        id: 'app.vps.create-instance.repair-body',
        defaultMessage:
            'The VPS verified {verified} of {total} files. Download only the remaining {missing} on this computer and upload them to the same server? Up to 8 affected paths are shown below.',
    },
    repairAccept: {
        id: 'app.vps.create-instance.repair-accept',
        defaultMessage: 'Upload missing files',
    },
    fallbackTitle: {
        id: 'app.vps.create-instance.fallback-title',
        defaultMessage: 'Modpack installation on the VPS failed',
    },
    fallbackBody: {
        id: 'app.vps.create-instance.fallback-body',
        defaultMessage:
            'Download the server pack and installer on this computer and upload them to the VPS? This may use significant upload bandwidth. The installer still runs on the VPS and may need internet access.',
    },
    fallbackAccept: {
        id: 'app.vps.create-instance.fallback-accept',
        defaultMessage: 'Download locally and upload',
    },
    downloadInBackground: {
        id: 'app.servers.wizard.download-in-background',
        defaultMessage: 'Download in background',
    },
    createdTitle: {
        id: 'app.vps.create-instance.created',
        defaultMessage: 'Server instance created',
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
})

const wizardShown = ref(false)
const wasHiddenDuringInstall = ref(false)
const creationReported = ref(false)

const cancelButton = computed(() => {
    if (ctx.installPhase.value === 'done') {
        return null
    }
    return {
        label: ctx.formatMessage(
            ctx.installPhase.value === 'preparing' || ctx.installPhase.value === 'downloading'
                ? messages.downloadInBackground
                : commonMessages.cancelButton,
        ),
        disabled: ctx.installPhase.value === 'first-run',
        onClick: () => modal.value?.hide(),
    }
})

const spaceFailureReasonLabel = computed(() => {
    switch (ctx.spaceCheckFailureReason.value) {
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

function reportCreated(created: VpsInstanceData) {
    if (creationReported.value) return
    creationReported.value = true
    addNotification({
        type: 'success',
        title: formatMessage(messages.createdTitle),
        text: created.name,
    })
    emit('created', created)
}

watch(ctx.showSpaceConfirmModal, (visible) => {
    if (visible) {
        spaceConfirmModal.value?.show()
    } else {
        spaceConfirmModal.value?.hide()
    }
})

watch(
    () => ctx.installPhase.value,
    (phase) => {
        if (phase === 'error' && resolveFallback) fallbackModal.value?.hide()
        if (!wasHiddenDuringInstall.value || creationReported.value) return
        if (phase === 'done' && ctx.createdInstance.value) {
            reportCreated(ctx.createdInstance.value)
        }
    },
)

function handleRetryQuickJavaSpaceCheck() {
    ctx.showSpaceConfirmModal.value = false
    void ctx.quickInstallJava(false)
}

function handleContinueQuickJavaWithoutSpaceCheck() {
    ctx.showSpaceConfirmModal.value = false
    void ctx.quickInstallJava(true)
}

function show() {
    finishFallback(false)
    fallbackModal.value?.hide()
    wizardShown.value = true
    wasHiddenDuringInstall.value = false
    creationReported.value = false
    ctx.reset()
    modal.value?.setStage(0)
    modal.value?.show()
}

function hide() {
    modal.value?.hide()
}

function handleHide() {
    const wasShown = wizardShown.value
    wizardShown.value = false
    if (
        wasShown &&
        !wasHiddenDuringInstall.value &&
        ctx.createdInstance.value &&
        ctx.installPhase.value === 'done'
    ) {
        reportCreated(ctx.createdInstance.value)
    } else {
        wasHiddenDuringInstall.value = true
    }
}

defineExpose({ show, hide })
</script>

<template>
    <MultiStageModal
        ref="modal"
        :stages="props.pack ? ctx.stageConfigs.slice(1) : ctx.stageConfigs"
        :context="ctx"
        :back-button-enabled="
            (flowCtx) =>
                flowCtx.installPhase.value !== 'preparing' &&
                flowCtx.installPhase.value !== 'downloading' &&
                flowCtx.installPhase.value !== 'first-run'
        "
        :cancel-button="cancelButton"
        @hide="handleHide"
    />

    <NewModal
        ref="fallbackModal"
        :header="formatMessage(repair ? messages.repairTitle : messages.fallbackTitle)"
        fade="warning"
        width="min(34rem, calc(95vw - 4rem))"
        @hide="finishFallback(false)"
    >
        <div class="flex flex-col gap-3">
            <p class="m-0">
                {{
                    repair
                        ? formatMessage(messages.repairBody, {
                              verified: repair.total - repair.missing,
                              total: repair.total,
                              missing: repair.missing,
                          })
                        : formatMessage(messages.fallbackBody)
                }}
            </p>
            <pre class="m-0 max-h-40 overflow-auto whitespace-pre-wrap break-words text-sm">{{
                fallbackError
            }}</pre>
        </div>
        <template #actions>
            <div class="flex justify-end gap-2">
                <Button type="outlined" @click="fallbackModal?.hide()">
                    {{ formatMessage(commonMessages.cancelButton) }}
                </Button>
                <Button type="colored" color="brand" @click="acceptLocalDownload">
                    <DownloadIcon />
                    {{ formatMessage(repair ? messages.repairAccept : messages.fallbackAccept) }}
                </Button>
            </div>
        </template>
    </NewModal>

    <NewModal
        ref="spaceConfirmModal"
        :header="formatMessage(messages.spaceUnknownTitle)"
        fade="warning"
        width="min(34rem, calc(95vw - 4rem))"
        max-width="34rem"
        @hide="ctx.showSpaceConfirmModal.value = false"
    >
        <div class="flex flex-col gap-3">
            <Admonition type="warning" :header="formatMessage(messages.spaceUnknownBody)">
                <span v-if="spaceFailureReasonLabel">{{ spaceFailureReasonLabel }}</span>
            </Admonition>
        </div>
        <template #actions>
            <div class="flex justify-end gap-2">
                <Button type="outlined" @click="handleRetryQuickJavaSpaceCheck">
                    <RefreshCwIcon />
                    {{ formatMessage(messages.retrySpaceCheck) }}
                </Button>
                <Button
                    type="colored"
                    color="orange"
                    @click="handleContinueQuickJavaWithoutSpaceCheck"
                >
                    <DownloadIcon />
                    {{ formatMessage(messages.continueInstall) }}
                </Button>
            </div>
        </template>
    </NewModal>
</template>
