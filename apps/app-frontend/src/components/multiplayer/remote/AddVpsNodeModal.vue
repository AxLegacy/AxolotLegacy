<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import {
    FolderOpenIcon,
    KeyIcon,
    LockIcon,
    PlugIcon,
    ShieldCheckIcon,
    XIcon,
} from '@modrinth/assets'
import {
    Admonition,
    Button,
    Combobox,
    commonMessages,
    CopyCode,
    defineMessages,
    injectFilePicker,
    injectNotificationManager,
    NewModal,
    StyledInput,
    useVIntl,
} from '@modrinth/ui'
import { computed, ref } from 'vue'

import {
    vpsApi,
    type VpsAuthInput,
    type VpsAuthKind,
    type VpsHostKeyProbeResult,
    type VpsKeyInspection,
    type VpsKeypairDraft,
    type VpsNodeData,
} from '@/helpers/vps'
import { formatVpsActionError } from '@/helpers/vps-errors'

import VpsHostKeyModal from './VpsHostKeyModal.vue'
import VpsRootDemoteModal from './VpsRootDemoteModal.vue'

const emit = defineEmits<{
    created: [node: VpsNodeData]
}>()

const { formatMessage } = useVIntl()
const { addNotification } = injectNotificationManager()
const filePicker = injectFilePicker()

const modal = ref<InstanceType<typeof NewModal> | null>(null)
const hostKeyModal = ref<InstanceType<typeof VpsHostKeyModal> | null>(null)
const rootDemoteModal = ref<InstanceType<typeof VpsRootDemoteModal> | null>(null)

const name = ref('')
const host = ref('')
const port = ref('22')
const username = ref('axolotl-manage')
const authKind = ref<VpsAuthKind>('generated_key')

const password = ref('')
const privateKeyPath = ref('')
const keyInspection = ref<VpsKeyInspection | null>(null)
const passphrase = ref('')
const keypairDraft = ref<VpsKeypairDraft | null>(null)

const submitting = ref(false)
const generatingKey = ref(false)
const formError = ref<string | null>(null)

const messages = defineMessages({
    title: { id: 'app.vps.add-node.title', defaultMessage: 'Add remote VPS host' },
    nameLabel: { id: 'app.vps.add-node.name', defaultMessage: 'Display name' },
    namePlaceholder: {
        id: 'app.vps.add-node.name-placeholder',
        defaultMessage: 'e.g. Tokyo Survival VPS',
    },
    hostLabel: { id: 'app.vps.add-node.host', defaultMessage: 'Host / IP address' },
    portLabel: { id: 'app.vps.add-node.port', defaultMessage: 'SSH Port' },
    usernameLabel: { id: 'app.vps.add-node.username', defaultMessage: 'Linux Username' },
    authKindLabel: { id: 'app.vps.add-node.auth-kind', defaultMessage: 'Authentication method' },
    authGeneratedKey: {
        id: 'app.vps.auth.generated-key',
        defaultMessage: 'Generate Ed25519 keypair (Recommended)',
    },
    authImportedKey: {
        id: 'app.vps.auth.imported-key',
        defaultMessage: 'Import private key (.pem / OpenSSH)',
    },
    authSshAgent: {
        id: 'app.vps.auth.ssh-agent',
        defaultMessage: 'System ssh-agent (Zero key exposure)',
    },
    authPassword: {
        id: 'app.vps.auth.password',
        defaultMessage: 'SSH Password (Stored in OS Keyring)',
    },
    passwordLabel: { id: 'app.vps.add-node.password', defaultMessage: 'SSH Password' },
    privateKeyLabel: { id: 'app.vps.add-node.private-key', defaultMessage: 'Private key file' },
    browseKey: { id: 'app.vps.add-node.browse-key', defaultMessage: 'Browse' },
    passphraseLabel: {
        id: 'app.vps.add-node.passphrase',
        defaultMessage: 'Private key passphrase',
    },
    encryptedKeyNotice: {
        id: 'app.vps.add-node.encrypted-key',
        defaultMessage: 'Encrypted {algo} key detected — enter passphrase to unlock.',
    },
    unencryptedKeyNotice: {
        id: 'app.vps.add-node.unencrypted-key',
        defaultMessage: '{algo} key detected ({fingerprint}).',
    },
    generateKeyBtn: {
        id: 'app.vps.add-node.generate-key',
        defaultMessage: 'Generate Ed25519 keypair',
    },
    regenerateKeyBtn: {
        id: 'app.vps.add-node.regenerate-key',
        defaultMessage: 'Regenerate',
    },
    publicKeyLabel: {
        id: 'app.vps.add-node.public-key',
        defaultMessage: 'OpenSSH Public Key',
    },
    deployCmdLabel: {
        id: 'app.vps.add-node.deploy-cmd',
        defaultMessage: 'One-line deploy command (run on VPS as target user)',
    },
    agentNoticeHeader: {
        id: 'app.vps.add-node.agent-header',
        defaultMessage: 'Using native system ssh-agent',
    },
    agentNoticeBody: {
        id: 'app.vps.add-node.agent-body',
        defaultMessage:
            'Axolotl will authenticate directly through your OS ssh-agent without reading or storing any private keys.',
    },
    testAndConnect: {
        id: 'app.vps.add-node.submit',
        defaultMessage: 'Verify & Add Host',
    },
    addedTitle: {
        id: 'app.vps.add-node.success-title',
        defaultMessage: 'Remote host connected',
    },
    invalidPort: {
        id: 'app.vps.add-node.invalid-port',
        defaultMessage: 'Port must be a number between 1 and 65535',
    },
})

const authOptions = computed(() => [
    { value: 'generated_key' as const, label: formatMessage(messages.authGeneratedKey) },
    { value: 'imported_key' as const, label: formatMessage(messages.authImportedKey) },
    { value: 'ssh_agent' as const, label: formatMessage(messages.authSshAgent) },
    { value: 'password' as const, label: formatMessage(messages.authPassword) },
])

const parsedPort = computed(() => {
    const raw = port.value.trim()
    if (!/^\d+$/.test(raw)) return null
    const n = Number(raw)
    return Number.isInteger(n) && n >= 1 && n <= 65535 ? n : null
})

const showPortError = computed(() => port.value.trim().length > 0 && parsedPort.value === null)

const canSubmit = computed(() => {
    if (!name.value.trim() || !host.value.trim() || !username.value.trim() || !parsedPort.value)
        return false
    if (authKind.value === 'password') return password.value.length > 0
    if (authKind.value === 'imported_key') {
        if (!privateKeyPath.value || !keyInspection.value) return false
        if (keyInspection.value.encrypted && !passphrase.value) return false
        return true
    }
    if (authKind.value === 'generated_key') return !!keypairDraft.value
    return true
})

function resetForm() {
    name.value = ''
    host.value = ''
    port.value = '22'
    username.value = 'axolotl-manage'
    authKind.value = 'generated_key'
    password.value = ''
    privateKeyPath.value = ''
    keyInspection.value = null
    passphrase.value = ''
    keypairDraft.value = null
    formError.value = null
    submitting.value = false
}

let modalSessionGen = 0

function discardActiveKeypairDraft() {
    const draftId = keypairDraft.value?.draftKeyId
    keypairDraft.value = null
    if (draftId) {
        void vpsApi.discardKeypairDraft?.(draftId)?.catch(() => {})
    }
}

function handleModalHidden() {
    modalSessionGen += 1
    password.value = ''
    passphrase.value = ''
    keyInspection.value = null
    discardActiveKeypairDraft()
    formError.value = null
    submitting.value = false
}

function show() {
    modalSessionGen += 1
    resetForm()
    modal.value?.show()
}

function hide() {
    if (submitting.value) return
    handleModalHidden()
    modal.value?.hide()
}

async function handleGenerateKeypair() {
    const gen = modalSessionGen
    const previousDraftId = keypairDraft.value?.draftKeyId
    generatingKey.value = true
    formError.value = null
    try {
        const nextDraft = await vpsApi.generateKeypair()
        if (gen !== modalSessionGen) {
            void vpsApi.discardKeypairDraft?.(nextDraft.draftKeyId)?.catch(() => {})
            return
        }
        if (previousDraftId && previousDraftId !== nextDraft.draftKeyId) {
            void vpsApi.discardKeypairDraft?.(previousDraftId)?.catch(() => {})
        }
        keypairDraft.value = nextDraft
    } catch (error) {
        if (gen !== modalSessionGen) return
        formError.value = formatVpsActionError(error, formatMessage)
    } finally {
        generatingKey.value = false
    }
}

async function handleBrowsePrivateKey() {
    const gen = modalSessionGen
    formError.value = null
    try {
        const picked = await filePicker.pickFile?.()
        const selectedPath = picked?.path
        if (!selectedPath || gen !== modalSessionGen) return
        passphrase.value = ''
        const inspection = await vpsApi.inspectPrivateKeyFile(selectedPath)
        if (gen !== modalSessionGen) return
        privateKeyPath.value = selectedPath
        keyInspection.value = inspection
    } catch (error) {
        if (gen !== modalSessionGen) return
        privateKeyPath.value = ''
        keyInspection.value = null
        formError.value = formatVpsActionError(error, formatMessage)
    }
}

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
            return { kind: 'generated_key', draft_key_id: keypairDraft.value!.draftKeyId }
        case 'ssh_agent':
            return { kind: 'ssh_agent' }
    }
}

async function handleSubmit() {
    if (!canSubmit.value || !parsedPort.value || submitting.value) return
    const gen = modalSessionGen
    formError.value = null
    submitting.value = true
    try {
        const probe = await vpsApi.probeHostKey(host.value.trim(), parsedPort.value)
        if (gen !== modalSessionGen) return
        if (probe.status !== 'trusted') {
            submitting.value = false
            hostKeyModal.value?.show(probe)
            return
        }
        await continueAfterHostKeyTrusted()
    } catch (error) {
        if (gen !== modalSessionGen) return
        formError.value = formatVpsActionError(error, formatMessage)
        submitting.value = false
    }
}

async function handleHostKeyTrusted(probe: VpsHostKeyProbeResult, replaceMismatch: boolean) {
    const gen = modalSessionGen
    submitting.value = true
    try {
        await vpsApi.trustHostKey(
            probe.host,
            probe.port,
            probe.keyAlgorithm,
            probe.fingerprintSha256,
            replaceMismatch,
        )
        if (gen !== modalSessionGen) return
        hostKeyModal.value?.hide()
        await continueAfterHostKeyTrusted()
    } catch (error) {
        if (gen !== modalSessionGen) return
        hostKeyModal.value?.hide()
        formError.value = formatVpsActionError(error, formatMessage)
        submitting.value = false
    }
}

async function continueAfterHostKeyTrusted() {
    if (!parsedPort.value) return
    // Step 2: Intercept root login and launch guided auto-demotion wizard.
    if (username.value.trim() === 'root') {
        submitting.value = false
        await rootDemoteModal.value?.show({
            nodeName: name.value.trim(),
            host: host.value.trim(),
            port: parsedPort.value,
            rootAuth: buildAuthInput(),
        })
        return
    }
    await persistNode()
}

async function persistNode() {
    if (!parsedPort.value) return
    submitting.value = true
    formError.value = null
    try {
        const created = await vpsApi.testAndSaveNode({
            name: name.value.trim(),
            host: host.value.trim(),
            port: parsedPort.value,
            username: username.value.trim(),
            auth: buildAuthInput(),
        })
        addNotification({
            type: 'success',
            title: formatMessage(messages.addedTitle),
            text: `${created.username}@${created.host}:${created.port}`,
        })
        submitting.value = false
        hide()
        emit('created', created)
    } catch (error) {
        formError.value = formatVpsActionError(error, formatMessage)
    } finally {
        submitting.value = false
    }
}

function handleDemoted(node: VpsNodeData) {
    hide()
    emit('created', node)
}

defineExpose({ show, hide })
</script>

<template>
    <NewModal
        ref="modal"
        :header="formatMessage(messages.title)"
        width="min(42rem, calc(95vw - 4rem))"
        max-width="42rem"
        scrollable
        :closable="!submitting && !generatingKey"
        :close-on-click-outside="!submitting && !generatingKey"
        :disable-close="submitting || generatingKey"
        :on-hide="handleModalHidden"
    >
        <div class="flex flex-col gap-4">
            <Admonition v-if="formError" type="critical" :header="formError" />

            <div class="flex flex-col gap-1">
                <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                    formatMessage(messages.nameLabel)
                }}</label>
                <StyledInput
                    v-model="name"
                    :placeholder="formatMessage(messages.namePlaceholder)"
                    :disabled="submitting"
                />
            </div>

            <div class="grid grid-cols-1 gap-3 sm:grid-cols-4">
                <div class="flex flex-col gap-1 sm:col-span-2">
                    <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                        formatMessage(messages.hostLabel)
                    }}</label>
                    <StyledInput
                        v-model="host"
                        placeholder="vps.example.com"
                        :disabled="submitting"
                    />
                </div>
                <div class="flex flex-col gap-1">
                    <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                        formatMessage(messages.portLabel)
                    }}</label>
                    <StyledInput v-model="port" placeholder="22" :disabled="submitting" />
                    <span v-if="showPortError" class="text-xs text-[var(--color-red)]">
                        {{ formatMessage(messages.invalidPort) }}
                    </span>
                </div>
                <div class="flex flex-col gap-1">
                    <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                        formatMessage(messages.usernameLabel)
                    }}</label>
                    <StyledInput
                        v-model="username"
                        placeholder="axolotl-manage"
                        :disabled="submitting"
                    />
                </div>
            </div>

            <div class="flex flex-col gap-1">
                <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                    formatMessage(messages.authKindLabel)
                }}</label>
                <Combobox v-model="authKind" :options="authOptions" :disabled="submitting" />
            </div>

            <!-- Generated Ed25519 keypair -->
            <div
                v-if="authKind === 'generated_key'"
                class="flex flex-col gap-3 rounded-xl border border-solid border-surface-4 bg-surface-3 p-3"
            >
                <div class="flex items-center justify-between gap-2">
                    <span class="text-sm font-medium text-[var(--color-text-primary)]">
                        Ed25519
                    </span>
                    <Button
                        type="outlined"
                        size="sm"
                        :loading="generatingKey"
                        :disabled="submitting"
                        @click="handleGenerateKeypair"
                    >
                        <KeyIcon />
                        {{
                            keypairDraft
                                ? formatMessage(messages.regenerateKeyBtn)
                                : formatMessage(messages.generateKeyBtn)
                        }}
                    </Button>
                </div>

                <template v-if="keypairDraft">
                    <div class="flex flex-col gap-1">
                        <span class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                            formatMessage(messages.publicKeyLabel)
                        }}</span>
                        <CopyCode :text="keypairDraft.publicKeyOpenssh" />
                    </div>
                    <div class="flex flex-col gap-1">
                        <span class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                            formatMessage(messages.deployCmdLabel)
                        }}</span>
                        <CopyCode :text="keypairDraft.deployCommand" />
                    </div>
                </template>
            </div>

            <!-- Imported private key -->
            <div v-else-if="authKind === 'imported_key'" class="flex flex-col gap-3">
                <div class="flex items-end gap-2">
                    <div class="flex flex-1 flex-col gap-1">
                        <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                            formatMessage(messages.privateKeyLabel)
                        }}</label>
                        <StyledInput
                            v-model="privateKeyPath"
                            readonly
                            placeholder="/path/to/id_ed25519 or server.pem"
                        />
                    </div>
                    <Button type="outlined" :disabled="submitting" @click="handleBrowsePrivateKey">
                        <FolderOpenIcon />
                        {{ formatMessage(messages.browseKey) }}
                    </Button>
                </div>

                <Admonition
                    v-if="keyInspection?.encrypted"
                    type="warning"
                    :header="
                        formatMessage(messages.encryptedKeyNotice, {
                            algo: keyInspection.keyAlgorithm,
                        })
                    "
                />
                <Admonition
                    v-else-if="keyInspection"
                    type="info"
                    :header="
                        formatMessage(messages.unencryptedKeyNotice, {
                            algo: keyInspection.keyAlgorithm,
                            fingerprint: keyInspection.fingerprintSha256 ?? '',
                        })
                    "
                />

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

            <!-- System ssh-agent -->
            <Admonition
                v-else-if="authKind === 'ssh_agent'"
                type="info"
                :header="formatMessage(messages.agentNoticeHeader)"
            >
                {{ formatMessage(messages.agentNoticeBody) }}
            </Admonition>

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
                    <PlugIcon v-if="!submitting" />
                    <ShieldCheckIcon v-else />
                    {{ formatMessage(messages.testAndConnect) }}
                </Button>
            </div>
        </template>
    </NewModal>

    <VpsHostKeyModal ref="hostKeyModal" @trust="handleHostKeyTrusted" />
    <VpsRootDemoteModal
        ref="rootDemoteModal"
        @demoted="handleDemoted"
        @continue-as-root="persistNode"
    />
</template>
