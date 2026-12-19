<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import { ShieldAlertIcon, ShieldCheckIcon, XIcon } from '@modrinth/assets'
import {
    Admonition,
    Button,
    Combobox,
    commonMessages,
    defineMessages,
    injectNotificationManager,
    LoadingIndicator,
    NewModal,
    StyledInput,
    useVIntl,
} from '@modrinth/ui'
import { computed, ref } from 'vue'

import {
    vpsApi,
    type VpsAuthInput,
    type VpsNodeData,
    type VpsRootDemoteAuthMode,
    type VpsRootDemotePreflight,
} from '@/helpers/vps'
import { formatVpsActionError } from '@/helpers/vps-errors'

const emit = defineEmits<{
    demoted: [node: VpsNodeData]
    continueAsRoot: []
}>()

const { formatMessage } = useVIntl()
const { addNotification } = injectNotificationManager()

const modal = ref<InstanceType<typeof NewModal> | null>(null)
const targetUsername = ref('axolotl-manage')
const authMode = ref<VpsRootDemoteAuthMode>('random_password')
const nodeName = ref('')
const host = ref('')
const port = ref(22)
const rootAuth = ref<VpsAuthInput | null>(null)

const checking = ref(false)
const executing = ref(false)
const preflight = ref<VpsRootDemotePreflight | null>(null)
const preflightError = ref<string | null>(null)

const messages = defineMessages({
    title: {
        id: 'app.vps.root-demote.title',
        defaultMessage: 'Switch to a standard user',
    },
    riskHeader: {
        id: 'app.vps.root-demote.risk-header',
        defaultMessage: 'Running Minecraft servers as root is strongly discouraged',
    },
    riskBody: {
        id: 'app.vps.root-demote.risk-body',
        defaultMessage:
            'root has full system privileges. You can let Axolotl automatically create a dedicated restricted user solely for managing game servers, and wipe the current root credentials as soon as setup finishes.',
    },
    usernameLabel: {
        id: 'app.vps.root-demote.username-label',
        defaultMessage: 'Restricted Linux username',
    },
    usernameHint: {
        id: 'app.vps.root-demote.username-hint',
        defaultMessage:
            "Lowercase letters, digits, '_' or '-', starting with a letter or '_' (max 32 chars).",
    },
    authModeLabel: {
        id: 'app.vps.root-demote.auth-mode-label',
        defaultMessage: 'New user authentication',
    },
    authModeRandomPassword: {
        id: 'app.vps.root-demote.auth-mode-random-password',
        defaultMessage: '16-character complex random password (stored in OS Keyring)',
    },
    authModeEd25519: {
        id: 'app.vps.root-demote.auth-mode-ed25519',
        defaultMessage: 'Ed25519 SSH keypair (passwordless, recommended)',
    },
    passwordDisabledNotice: {
        id: 'app.vps.root-demote.password-disabled-notice',
        defaultMessage:
            'This server disables SSH password login (PasswordAuthentication no). Switched automatically to Ed25519 keypair mode.',
    },
    checkSshd: {
        id: 'app.vps.root-demote.check-sshd',
        defaultMessage: 'Verify & check sshd',
    },
    allowRestrictionHeader: {
        id: 'app.vps.root-demote.allow-restriction-header',
        defaultMessage: 'sshd AllowUsers / AllowGroups restriction detected',
    },
    allowRestrictionBody: {
        id: 'app.vps.root-demote.allow-restriction-body',
        defaultMessage:
            'Axolotl never edits /etc/ssh/sshd_config automatically. Please add "{username}" to AllowUsers/AllowGroups on the server before retrying, or continue manually.',
    },
    usernameTaken: {
        id: 'app.vps.root-demote.username-taken',
        defaultMessage:
            'This username already exists on the VPS. Enter an unused username and check again.',
    },
    createAndSwitch: {
        id: 'app.vps.root-demote.create-and-switch',
        defaultMessage: 'Create user & switch credentials',
    },
    continueRootRisky: {
        id: 'app.vps.root-demote.continue-root',
        defaultMessage: 'Keep using root (not recommended)',
    },
    successTitle: {
        id: 'app.vps.root-demote.success-title',
        defaultMessage: 'Switched to restricted user {username}',
    },
    successBody: {
        id: 'app.vps.root-demote.success-body',
        defaultMessage:
            'Root session disconnected and wiped. Future connections will use {username} automatically.',
    },
    sshdUnverifiedNotice: {
        id: 'app.vps.root-demote.sshd-unverified',
        defaultMessage:
            'Could not read effective sshd configuration (PasswordAuthentication / AllowUsers status is unknown). Ed25519 key mode is recommended.',
    },
})

let preflightSeq = 0

const authModeOptions = computed(() => [
    {
        value: 'random_password' as const,
        label: formatMessage(messages.authModeRandomPassword),
        disabled: preflight.value ? preflight.value.passwordAuthEnabled === false : false,
    },
    {
        value: 'ed25519_key' as const,
        label: formatMessage(messages.authModeEd25519),
    },
])

const canExecute = computed(
    () =>
        !checking.value &&
        !executing.value &&
        !!preflight.value?.canProceedWithoutSshdEdit &&
        !preflight.value.userAlreadyExists &&
        preflight.value.host === host.value &&
        preflight.value.port === port.value &&
        preflight.value.targetUsername === targetUsername.value.trim() &&
        !(authMode.value === 'random_password' && preflight.value.passwordAuthEnabled === false),
)

function handleModalHidden() {
    preflightSeq += 1
    checking.value = false
    rootAuth.value = null
    preflight.value = null
    preflightError.value = null
}

async function show(params: {
    nodeName: string
    host: string
    port: number
    rootAuth: VpsAuthInput
}) {
    preflightSeq += 1
    nodeName.value = params.nodeName
    host.value = params.host
    port.value = params.port
    rootAuth.value = params.rootAuth
    targetUsername.value = 'axolotl-manage'
    authMode.value = 'random_password'
    preflight.value = null
    preflightError.value = null
    executing.value = false
    modal.value?.show()
    await runPreflight()
}

function hide() {
    if (executing.value) return
    handleModalHidden()
    modal.value?.hide()
}

async function runPreflight() {
    if (!rootAuth.value) return
    const seq = ++preflightSeq
    const reqHost = host.value
    const reqPort = port.value
    const reqUser = targetUsername.value.trim()
    checking.value = true
    preflightError.value = null
    try {
        const result = await vpsApi.rootDemotePreflight(reqHost, reqPort, rootAuth.value, reqUser)
        if (
            seq !== preflightSeq ||
            host.value !== reqHost ||
            port.value !== reqPort ||
            targetUsername.value.trim() !== reqUser
        ) {
            return
        }
        preflight.value = result
        if (result.passwordAuthEnabled !== true && authMode.value === 'random_password') {
            authMode.value = 'ed25519_key'
        }
    } catch (error) {
        if (seq !== preflightSeq) return
        preflight.value = null
        preflightError.value = formatVpsActionError(error, formatMessage)
    } finally {
        if (seq === preflightSeq) {
            checking.value = false
        }
    }
}

async function executeDemotion() {
    if (!rootAuth.value || !canExecute.value) return
    const reqHost = host.value
    const reqPort = port.value
    const reqUser = targetUsername.value.trim()
    if (
        !preflight.value ||
        preflight.value.host !== reqHost ||
        preflight.value.port !== reqPort ||
        preflight.value.targetUsername !== reqUser
    ) {
        return
    }
    executing.value = true
    preflightError.value = null
    try {
        const result = await vpsApi.rootDemoteExecute(
            nodeName.value,
            reqHost,
            reqPort,
            rootAuth.value,
            reqUser,
            authMode.value,
        )
        addNotification({
            type: 'success',
            title: formatMessage(messages.successTitle, { username: result.targetUsername }),
            text: formatMessage(messages.successBody, { username: result.targetUsername }),
        })
        executing.value = false
        hide()
        emit('demoted', result.node)
    } catch (error) {
        preflightError.value = formatVpsActionError(error, formatMessage)
    } finally {
        executing.value = false
    }
}

function handleContinueAsRoot() {
    hide()
    emit('continueAsRoot')
}

defineExpose({ show, hide })
</script>

<template>
    <NewModal
        ref="modal"
        :header="formatMessage(messages.title)"
        fade="warning"
        width="min(38rem, calc(95vw - 4rem))"
        max-width="38rem"
        :closable="!executing"
        :close-on-click-outside="!executing"
        :disable-close="executing"
        :on-hide="handleModalHidden"
    >
        <div class="flex flex-col gap-4">
            <Admonition type="warning" :header="formatMessage(messages.riskHeader)">
                {{ formatMessage(messages.riskBody) }}
            </Admonition>

            <div class="flex flex-col gap-1">
                <div class="flex items-end gap-2">
                    <div class="flex flex-1 flex-col gap-1">
                        <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                            formatMessage(messages.usernameLabel)
                        }}</label>
                        <StyledInput
                            v-model="targetUsername"
                            :disabled="executing || checking"
                            placeholder="axolotl-manage"
                        />
                    </div>
                    <Button
                        type="outlined"
                        :loading="checking"
                        :disabled="executing"
                        @click="runPreflight"
                    >
                        {{ formatMessage(messages.checkSshd) }}
                    </Button>
                </div>
                <span class="text-xs text-[var(--color-text-tertiary)]">
                    {{ formatMessage(messages.usernameHint) }}
                </span>
            </div>

            <div class="flex flex-col gap-1">
                <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                    formatMessage(messages.authModeLabel)
                }}</label>
                <Combobox
                    v-model="authMode"
                    :options="authModeOptions"
                    :disabled="executing || checking"
                />
            </div>

            <div v-if="checking" class="flex items-center justify-center py-4">
                <LoadingIndicator />
            </div>

            <Admonition v-else-if="preflightError" type="critical" :header="preflightError" />

            <Admonition
                v-else-if="preflight && preflight.passwordAuthEnabled === false"
                type="info"
                :header="formatMessage(messages.passwordDisabledNotice)"
            />
            <Admonition
                v-else-if="preflight && preflight.passwordAuthEnabled == null"
                type="warning"
                :header="formatMessage(messages.sshdUnverifiedNotice)"
            />

            <Admonition
                v-if="
                    !checking &&
                    preflight?.userAlreadyExists &&
                    preflight.targetUsername === targetUsername.trim()
                "
                type="warning"
                :header="formatMessage(messages.usernameTaken)"
            />
            <Admonition
                v-if="!checking && preflight && !preflight.canProceedWithoutSshdEdit"
                type="critical"
                :header="formatMessage(messages.allowRestrictionHeader)"
            >
                <p class="m-0">
                    {{
                        formatMessage(messages.allowRestrictionBody, {
                            username: preflight.targetUsername,
                        })
                    }}
                </p>
                <div
                    v-if="preflight.allowUsersLine || preflight.allowGroupsLine"
                    class="mt-2 rounded-lg bg-surface-3 p-2 font-mono text-xs text-[var(--color-text-primary)]"
                >
                    <div v-if="preflight.allowUsersLine" class="whitespace-pre-wrap">
                        AllowUsers {{ preflight.allowUsersLine }}
                    </div>
                    <div v-if="preflight.allowGroupsLine" class="whitespace-pre-wrap">
                        AllowGroups {{ preflight.allowGroupsLine }}
                    </div>
                </div>
            </Admonition>
        </div>

        <template #actions>
            <div class="flex flex-wrap items-center justify-between gap-2">
                <Button type="quiet" :disabled="executing" @click="handleContinueAsRoot">
                    <ShieldAlertIcon />
                    {{ formatMessage(messages.continueRootRisky) }}
                </Button>
                <div class="flex gap-2">
                    <Button type="outlined" :disabled="executing" @click="hide">
                        <XIcon />
                        {{ formatMessage(commonMessages.cancelButton) }}
                    </Button>
                    <Button
                        type="colored"
                        color="brand"
                        :loading="executing"
                        :disabled="!canExecute"
                        @click="executeDemotion"
                    >
                        <ShieldCheckIcon />
                        {{ formatMessage(messages.createAndSwitch) }}
                    </Button>
                </div>
            </div>
        </template>
    </NewModal>
</template>
