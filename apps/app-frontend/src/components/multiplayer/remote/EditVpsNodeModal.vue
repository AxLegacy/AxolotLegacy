<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import {
    FolderOpenIcon,
    KeyIcon,
    LockIcon,
    SaveIcon,
    ShieldCheckIcon,
    XIcon,
} from '@modrinth/assets'
import {
    Admonition,
    Button,
    Checkbox,
    Combobox,
    commonMessages,
    CopyCode,
    defineMessages,
    injectNotificationManager,
    NewModal,
    StyledInput,
    useVIntl,
} from '@modrinth/ui'
import { open } from '@tauri-apps/plugin-dialog'
import { computed, onUnmounted, ref } from 'vue'

import {
    vpsApi,
    type VpsAuthInput,
    type VpsAuthKind,
    type VpsKeyInspection,
    type VpsKeypairDraft,
    type VpsNodeData,
} from '@/helpers/vps'
import { formatVpsActionError } from '@/helpers/vps-errors'

import VpsHostKeyModal from './VpsHostKeyModal.vue'

const props = defineProps<{
    node: VpsNodeData
}>()

const emit = defineEmits<{
    updated: [node: VpsNodeData]
}>()

const { formatMessage } = useVIntl()
const { addNotification } = injectNotificationManager()

const modal = ref<InstanceType<typeof NewModal> | null>(null)
const hostKeyModal = ref<InstanceType<typeof VpsHostKeyModal> | null>(null)

const name = ref('')
const host = ref('')
const port = ref('22')
const username = ref('')
const rotateAuth = ref(false)
const authKind = ref<VpsAuthKind>('generated_key')

const password = ref('')
const privateKeyPath = ref('')
const passphrase = ref('')
const keyInspection = ref<VpsKeyInspection | null>(null)
const keyInspectionError = ref<string | null>(null)
const draftKeypair = ref<VpsKeypairDraft | null>(null)
const generatingKey = ref(false)

const submitting = ref(false)
const formError = ref<string | null>(null)
let modalGeneration = 0
let keyInspectSeq = 0

const messages = defineMessages({
    title: {
        id: 'app.vps.edit-node.title',
        defaultMessage: 'Edit VPS host',
    },
    nameLabel: { id: 'app.vps.add-node.name', defaultMessage: 'Display Name' },
    hostLabel: { id: 'app.vps.add-node.host', defaultMessage: 'Host / IP Address' },
    portLabel: { id: 'app.vps.add-node.port', defaultMessage: 'SSH Port' },
    usernameLabel: { id: 'app.vps.add-node.username', defaultMessage: 'SSH Username' },
    invalidPort: {
        id: 'app.vps.add-node.invalid-port',
        defaultMessage: 'SSH port must be a whole number between 1 and 65535.',
    },
    rotateCredentials: {
        id: 'app.vps.edit-node.rotate-credentials',
        defaultMessage: 'Update SSH authentication / rotate credentials',
    },
    keepCredentialsHint: {
        id: 'app.vps.edit-node.keep-credentials-hint',
        defaultMessage:
            'Existing credentials stored in your OS keyring will be kept and managed server instances will be preserved.',
    },
    connectionVerifyHint: {
        id: 'app.vps.edit-node.connection-verify-hint',
        defaultMessage:
            'Changing host, port, username, or credentials will verify SSH connectivity before saving.',
    },
    authLabel: { id: 'app.vps.add-node.auth-kind', defaultMessage: 'Authentication method' },
    authGenerated: {
        id: 'app.vps.auth.generated-key',
        defaultMessage: 'Generate Ed25519 keypair (Recommended)',
    },
    authImported: {
        id: 'app.vps.auth.imported-key',
        defaultMessage: 'Import private key (.pem / OpenSSH)',
    },
    authAgent: {
        id: 'app.vps.auth.ssh-agent',
        defaultMessage: 'System ssh-agent (Zero key exposure)',
    },
    authPassword: {
        id: 'app.vps.auth.password',
        defaultMessage: 'SSH Password (Stored in OS Keyring)',
    },
    generateKeyBtn: {
        id: 'app.vps.add-node.generate-key',
        defaultMessage: 'Generate Ed25519 keypair',
    },
    deployKeyHint: {
        id: 'app.vps.add-node.deploy-cmd',
        defaultMessage: 'One-line deploy command (run on VPS as target user)',
    },
    pickKeyBtn: { id: 'app.vps.add-node.browse-key', defaultMessage: 'Browse' },
    passphraseLabel: {
        id: 'app.vps.add-node.passphrase',
        defaultMessage: 'Private key passphrase',
    },
    passwordLabel: { id: 'app.vps.add-node.password', defaultMessage: 'SSH Password' },
    agentHint: {
        id: 'app.vps.add-node.agent-body',
        defaultMessage:
            'Axolotl will authenticate directly through your OS ssh-agent without reading or storing any private keys.',
    },
    keyInspectOk: {
        id: 'app.vps.add-node.unencrypted-key',
        defaultMessage: '{algo} key detected ({fingerprint}).',
    },
    savedToast: {
        id: 'app.vps.edit-node.saved',
        defaultMessage: 'VPS host settings updated',
    },
})

const authOptions = computed(() => [
    { value: 'generated_key' as const, label: formatMessage(messages.authGenerated) },
    { value: 'imported_key' as const, label: formatMessage(messages.authImported) },
    { value: 'ssh_agent' as const, label: formatMessage(messages.authAgent) },
    { value: 'password' as const, label: formatMessage(messages.authPassword) },
])

const parsedPort = computed(() => {
    const trimmed = port.value.trim()
    if (!/^\d+$/.test(trimmed)) return null
    const n = Number.parseInt(trimmed, 10)
    return Number.isInteger(n) && n >= 1 && n <= 65535 ? n : null
})

const connectionChanged = computed(
    () =>
        host.value.trim() !== props.node.host ||
        parsedPort.value !== props.node.port ||
        username.value.trim() !== props.node.username ||
        rotateAuth.value,
)

const canSubmit = computed(() => {
    if (!name.value.trim() || !host.value.trim() || !username.value.trim() || !parsedPort.value) {
        return false
    }
    if (!rotateAuth.value) return true
    switch (authKind.value) {
        case 'password':
            return password.value.length > 0
        case 'imported_key':
            return (
                privateKeyPath.value.length > 0 &&
                !keyInspectionError.value &&
                keyInspection.value !== null &&
                (!keyInspection.value.encrypted || passphrase.value.length > 0)
            )
        case 'generated_key':
            return !!draftKeypair.value
        case 'ssh_agent':
            return true
        default:
            return false
    }
})

function buildAuthInput(): VpsAuthInput {
    switch (authKind.value) {
        case 'password':
            return { kind: 'password', password: password.value }
        case 'imported_key':
            return {
                kind: 'imported_key',
                private_key_path: privateKeyPath.value,
                passphrase: passphrase.value || undefined,
            }
        case 'generated_key':
            return { kind: 'generated_key', draft_key_id: draftKeypair.value!.draftKeyId }
        case 'ssh_agent':
            return { kind: 'ssh_agent' }
    }
}

function discardDraftKeypair() {
    const draft = draftKeypair.value
    draftKeypair.value = null
    if (draft) {
        void vpsApi.discardKeypairDraft(draft.draftKeyId).catch(() => {})
    }
}

async function handleGenerateKeypair() {
    const gen = modalGeneration
    generatingKey.value = true
    formError.value = null
    try {
        discardDraftKeypair()
        const draft = await vpsApi.generateKeypair(username.value.trim() || undefined)
        if (gen !== modalGeneration) {
            void vpsApi.discardKeypairDraft(draft.draftKeyId).catch(() => {})
            return
        }
        draftKeypair.value = draft
    } catch (error) {
        if (gen === modalGeneration) {
            formError.value = formatVpsActionError(error, formatMessage)
        }
    } finally {
        if (gen === modalGeneration) {
            generatingKey.value = false
        }
    }
}

async function handlePickPrivateKey() {
    const selected = await open({ multiple: false, directory: false })
    if (typeof selected !== 'string' || !selected) return
    privateKeyPath.value = selected
    keyInspection.value = null
    keyInspectionError.value = null
    const seq = ++keyInspectSeq
    try {
        const inspected = await vpsApi.inspectPrivateKeyFile(selected)
        if (seq !== keyInspectSeq) return
        keyInspection.value = inspected
    } catch (error) {
        if (seq !== keyInspectSeq) return
        keyInspectionError.value = formatVpsActionError(error, formatMessage)
    }
}

async function persistUpdate(gen: number) {
    if (!parsedPort.value) return
    submitting.value = true
    formError.value = null
    try {
        const updated = await vpsApi.updateNode({
            nodeId: props.node.id,
            name: name.value.trim(),
            host: host.value.trim(),
            port: parsedPort.value,
            username: username.value.trim(),
            auth: rotateAuth.value ? buildAuthInput() : undefined,
        })
        if (gen !== modalGeneration) return
        draftKeypair.value = null
        password.value = ''
        passphrase.value = ''
        addNotification({
            type: 'success',
            title: formatMessage(messages.savedToast),
            text: updated.name,
        })
        emit('updated', updated)
        modal.value?.hide()
    } catch (error) {
        if (gen === modalGeneration) {
            formError.value = formatVpsActionError(error, formatMessage)
        }
    } finally {
        if (gen === modalGeneration) {
            submitting.value = false
        }
    }
}

async function handleSubmit() {
    if (!canSubmit.value || !parsedPort.value || submitting.value) return
    const gen = modalGeneration
    formError.value = null

    if (!connectionChanged.value) {
        await persistUpdate(gen)
        return
    }

    submitting.value = true
    try {
        const probe = await vpsApi.probeHostKey(host.value.trim(), parsedPort.value)
        if (gen !== modalGeneration) return
        if (probe.status === 'untrusted' || probe.status === 'mismatch') {
            submitting.value = false
            hostKeyModal.value?.show(probe)
            return
        }
    } catch (error) {
        if (gen === modalGeneration) {
            formError.value = formatVpsActionError(error, formatMessage)
            submitting.value = false
        }
        return
    }

    await persistUpdate(gen)
}

async function handleHostKeyTrusted() {
    await persistUpdate(modalGeneration)
}

function handleModalHidden() {
    modalGeneration += 1
    keyInspectSeq += 1
    discardDraftKeypair()
    password.value = ''
    passphrase.value = ''
    keyInspection.value = null
    keyInspectionError.value = null
    formError.value = null
    submitting.value = false
    generatingKey.value = false
}

function show() {
    modalGeneration += 1
    keyInspectSeq += 1
    discardDraftKeypair()
    name.value = props.node.name
    host.value = props.node.host
    port.value = String(props.node.port)
    username.value = props.node.username
    rotateAuth.value = false
    authKind.value = props.node.authKind
    password.value = ''
    privateKeyPath.value = ''
    passphrase.value = ''
    keyInspection.value = null
    keyInspectionError.value = null
    formError.value = null
    submitting.value = false
    generatingKey.value = false
    modal.value?.show()
}

function hide() {
    modal.value?.hide()
}

onUnmounted(() => {
    discardDraftKeypair()
    password.value = ''
    passphrase.value = ''
})

defineExpose({ show, hide })
</script>

<template>
    <NewModal
        ref="modal"
        :header="formatMessage(messages.title)"
        max-width="580px"
        scrollable
        :closable="!submitting && !generatingKey"
        :close-on-click-outside="!submitting && !generatingKey"
        :disable-close="submitting || generatingKey"
        :on-hide="handleModalHidden"
    >
        <div class="flex flex-col gap-4">
            <Admonition v-if="formError" type="critical" :header="formError" />

            <div class="grid grid-cols-1 gap-3 sm:grid-cols-3">
                <div class="flex flex-col gap-1 sm:col-span-2">
                    <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                        formatMessage(messages.nameLabel)
                    }}</label>
                    <StyledInput v-model="name" :disabled="submitting" />
                </div>
                <div class="flex flex-col gap-1">
                    <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                        formatMessage(messages.portLabel)
                    }}</label>
                    <StyledInput v-model="port" placeholder="22" :disabled="submitting" />
                    <span
                        v-if="port.trim() && parsedPort === null"
                        class="text-xs text-[var(--color-red)]"
                    >
                        {{ formatMessage(messages.invalidPort) }}
                    </span>
                </div>
            </div>

            <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div class="flex flex-col gap-1">
                    <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                        formatMessage(messages.hostLabel)
                    }}</label>
                    <StyledInput v-model="host" :disabled="submitting" />
                </div>
                <div class="flex flex-col gap-1">
                    <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                        formatMessage(messages.usernameLabel)
                    }}</label>
                    <StyledInput v-model="username" :disabled="submitting" />
                </div>
            </div>

            <div
                class="flex flex-col gap-2 rounded-xl border border-solid border-surface-4 bg-surface-2 p-3"
            >
                <Checkbox
                    v-model="rotateAuth"
                    :disabled="submitting"
                    :label="formatMessage(messages.rotateCredentials)"
                />
                <span class="text-xs text-[var(--color-text-tertiary)]">
                    {{
                        connectionChanged
                            ? formatMessage(messages.connectionVerifyHint)
                            : formatMessage(messages.keepCredentialsHint)
                    }}
                </span>
            </div>

            <template v-if="rotateAuth">
                <div class="flex flex-col gap-1">
                    <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                        formatMessage(messages.authLabel)
                    }}</label>
                    <Combobox v-model="authKind" :options="authOptions" :disabled="submitting" />
                </div>

                <!-- Generated Ed25519 Key -->
                <div
                    v-if="authKind === 'generated_key'"
                    class="flex flex-col gap-3 rounded-xl border border-solid border-surface-4 bg-surface-2 p-3"
                >
                    <div class="flex items-center justify-between gap-2">
                        <span class="text-xs text-[var(--color-text-tertiary)]">
                            {{ formatMessage(messages.deployKeyHint) }}
                        </span>
                        <Button
                            type="outlined"
                            size="sm"
                            :loading="generatingKey"
                            :disabled="submitting"
                            @click="handleGenerateKeypair"
                        >
                            <KeyIcon />
                            {{ formatMessage(messages.generateKeyBtn) }}
                        </Button>
                    </div>
                    <template v-if="draftKeypair">
                        <CopyCode :text="draftKeypair.deployCommand" />
                        <span class="font-mono text-xs text-[var(--color-text-tertiary)]">
                            {{ draftKeypair.fingerprintSha256 }}
                        </span>
                    </template>
                </div>

                <!-- Imported Private Key -->
                <div
                    v-else-if="authKind === 'imported_key'"
                    class="flex flex-col gap-3 rounded-xl border border-solid border-surface-4 bg-surface-2 p-3"
                >
                    <div class="flex items-center gap-2">
                        <Button
                            type="outlined"
                            :disabled="submitting"
                            @click="handlePickPrivateKey"
                        >
                            <FolderOpenIcon />
                            {{ formatMessage(messages.pickKeyBtn) }}
                        </Button>
                        <span class="truncate font-mono text-xs text-[var(--color-text-tertiary)]">
                            {{ privateKeyPath || '—' }}
                        </span>
                    </div>
                    <Admonition
                        v-if="keyInspectionError"
                        type="critical"
                        :header="keyInspectionError"
                    />
                    <div
                        v-else-if="keyInspection"
                        class="flex items-center gap-2 text-xs text-[var(--color-green)]"
                    >
                        <ShieldCheckIcon class="size-4 shrink-0" />
                        <span>
                            {{
                                formatMessage(messages.keyInspectOk, {
                                    algo: keyInspection.keyAlgorithm,
                                    fingerprint: keyInspection.fingerprintSha256 ?? '',
                                })
                            }}
                        </span>
                    </div>
                    <div v-if="keyInspection?.encrypted" class="flex flex-col gap-1">
                        <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                            formatMessage(messages.passphraseLabel)
                        }}</label>
                        <StyledInput
                            v-model="passphrase"
                            type="password"
                            :icon="LockIcon"
                            :disabled="submitting"
                        />
                    </div>
                </div>

                <!-- SSH Agent -->
                <Admonition
                    v-else-if="authKind === 'ssh_agent'"
                    type="info"
                    :header="formatMessage(messages.agentHint)"
                />

                <!-- Password -->
                <div v-else-if="authKind === 'password'" class="flex flex-col gap-1">
                    <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                        formatMessage(messages.passwordLabel)
                    }}</label>
                    <StyledInput
                        v-model="password"
                        type="password"
                        :icon="LockIcon"
                        :disabled="submitting"
                    />
                </div>
            </template>
        </div>

        <template #actions>
            <div class="flex justify-end gap-2">
                <Button type="outlined" :disabled="submitting" @click="hide">
                    <XIcon />
                    {{ formatMessage(commonMessages.cancelButton) }}
                </Button>
                <Button
                    type="colored"
                    color="brand"
                    :loading="submitting"
                    :disabled="!canSubmit"
                    @click="handleSubmit"
                >
                    <SaveIcon />
                    {{ formatMessage(commonMessages.saveButton) }}
                </Button>
            </div>
        </template>
    </NewModal>

    <VpsHostKeyModal ref="hostKeyModal" @trust="handleHostKeyTrusted" />
</template>
