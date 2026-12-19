<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import { ShieldAlertIcon, ShieldCheckIcon, XIcon } from '@modrinth/assets'
import {
    Admonition,
    Button,
    Checkbox,
    commonMessages,
    CopyCode,
    defineMessages,
    NewModal,
    useVIntl,
} from '@modrinth/ui'
import { computed, ref } from 'vue'

import type { VpsHostKeyProbeResult } from '@/helpers/vps'

const emit = defineEmits<{
    trust: [probe: VpsHostKeyProbeResult, replaceMismatch: boolean]
    cancel: []
}>()

const { formatMessage } = useVIntl()
const modal = ref<InstanceType<typeof NewModal> | null>(null)
const probe = ref<VpsHostKeyProbeResult | null>(null)
const acknowledgeMismatch = ref(false)
const submitting = ref(false)

const messages = defineMessages({
    newHostTitle: {
        id: 'app.vps.host-key.new-title',
        defaultMessage: 'First time connecting to this VPS',
    },
    mismatchTitle: {
        id: 'app.vps.host-key.mismatch-title',
        defaultMessage: 'SSH host key changed — connection blocked',
    },
    newHostNoticeHeader: {
        id: 'app.vps.host-key.new-notice-header',
        defaultMessage: 'First connection to {host}:{port}',
    },
    newHostNoticeBody: {
        id: 'app.vps.host-key.new-notice-body',
        defaultMessage:
            'This is your first time connecting to this server. If you continue, Axolotl will remember its SSH key. If the key changes later, Axolotl will stop the connection and warn you.',
    },
    details: {
        id: 'app.vps.host-key.details',
        defaultMessage: 'SSH key details',
    },
    fingerprintHint: {
        id: 'app.vps.host-key.fingerprint-hint',
        defaultMessage:
            'If your VPS provider or server administrator supplies a fingerprint, you can compare it here.',
    },
    mismatchHeader: {
        id: 'app.vps.host-key.mismatch-header',
        defaultMessage: 'Possible man-in-the-middle attack or server reinstall',
    },
    mismatchBody: {
        id: 'app.vps.host-key.mismatch-body',
        defaultMessage:
            'The host key presented by {host}:{port} does not match the previously trusted fingerprint. Connection has been blocked.',
    },
    algorithm: { id: 'app.vps.host-key.algorithm', defaultMessage: 'Key algorithm' },
    presentedFingerprint: {
        id: 'app.vps.host-key.presented-fingerprint',
        defaultMessage: 'Presented SHA256 fingerprint',
    },
    expectedFingerprint: {
        id: 'app.vps.host-key.expected-fingerprint',
        defaultMessage: 'Previously trusted SHA256 fingerprint',
    },
    confirmMismatchCheckbox: {
        id: 'app.vps.host-key.confirm-mismatch',
        defaultMessage: 'I reinstalled this server and explicitly want to replace the trusted key',
    },
    trustAndContinue: {
        id: 'app.vps.host-key.trust-continue',
        defaultMessage: 'Trust and continue',
    },
    replaceAndContinue: {
        id: 'app.vps.host-key.replace-continue',
        defaultMessage: 'Replace trusted key',
    },
})

const isMismatch = computed(() => probe.value?.status === 'mismatch')

function show(result: VpsHostKeyProbeResult) {
    probe.value = result
    acknowledgeMismatch.value = false
    submitting.value = false
    modal.value?.show()
}

function hide() {
    modal.value?.hide()
}

function handleCancel() {
    hide()
    emit('cancel')
}

function handleTrust() {
    if (!probe.value || submitting.value) return
    if (isMismatch.value && !acknowledgeMismatch.value) return
    submitting.value = true
    emit('trust', probe.value, isMismatch.value)
}

defineExpose({ show, hide })
</script>

<template>
    <NewModal
        ref="modal"
        :header="
            isMismatch
                ? formatMessage(messages.mismatchTitle)
                : formatMessage(messages.newHostTitle)
        "
        :fade="isMismatch ? 'danger' : 'warning'"
        width="min(38rem, calc(95vw - 4rem))"
        max-width="38rem"
        :closable="!submitting"
        :close-on-click-outside="!submitting"
        :disable-close="submitting"
    >
        <div v-if="probe" class="flex flex-col gap-4">
            <Admonition
                :type="isMismatch ? 'critical' : 'warning'"
                :header="
                    isMismatch
                        ? formatMessage(messages.mismatchHeader)
                        : formatMessage(messages.newHostNoticeHeader, {
                              host: probe.host,
                              port: probe.port,
                          })
                "
            >
                {{
                    isMismatch
                        ? formatMessage(messages.mismatchBody, {
                              host: probe.host,
                              port: probe.port,
                          })
                        : formatMessage(messages.newHostNoticeBody)
                }}
            </Admonition>

            <component :is="isMismatch ? 'div' : 'details'">
                <summary v-if="!isMismatch" class="cursor-pointer text-sm font-medium">
                    {{ formatMessage(messages.details) }}
                </summary>
                <div class="flex flex-col gap-4" :class="{ 'mt-3': !isMismatch }">
                    <p v-if="!isMismatch" class="m-0 text-sm">
                        {{ formatMessage(messages.fingerprintHint) }}
                    </p>
                    <div class="flex flex-col gap-1">
                        <span class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                            formatMessage(messages.algorithm)
                        }}</span>
                        <span class="font-mono text-sm text-[var(--color-text-primary)]">{{
                            probe.keyAlgorithm
                        }}</span>
                    </div>
                    <div class="flex flex-col gap-1">
                        <span class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                            formatMessage(messages.presentedFingerprint)
                        }}</span>
                        <CopyCode :text="probe.fingerprintSha256" />
                    </div>
                </div>
            </component>

            <div v-if="isMismatch && probe.expectedFingerprintSha256" class="flex flex-col gap-1">
                <span class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                    formatMessage(messages.expectedFingerprint)
                }}</span>
                <CopyCode :text="probe.expectedFingerprintSha256" />
            </div>

            <Checkbox
                v-if="isMismatch"
                v-model="acknowledgeMismatch"
                :label="formatMessage(messages.confirmMismatchCheckbox)"
            />
        </div>

        <template #actions>
            <div class="flex justify-end gap-2">
                <Button type="outlined" :disabled="submitting" @click="handleCancel">
                    <XIcon />
                    {{ formatMessage(commonMessages.cancelButton) }}
                </Button>
                <Button
                    type="colored"
                    :color="isMismatch ? 'red' : 'brand'"
                    :disabled="submitting || (isMismatch && !acknowledgeMismatch)"
                    :loading="submitting"
                    @click="handleTrust"
                >
                    <ShieldAlertIcon v-if="isMismatch" />
                    <ShieldCheckIcon v-else />
                    {{
                        isMismatch
                            ? formatMessage(messages.replaceAndContinue)
                            : formatMessage(messages.trustAndContinue)
                    }}
                </Button>
            </div>
        </template>
    </NewModal>
</template>
