<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import {
    CheckIcon,
    GridIcon,
    KeyIcon,
    PlugIcon,
    PlusIcon,
    RefreshCwIcon,
    SearchIcon,
    SpinnerIcon,
    TrashIcon,
} from '@modrinth/assets'
import {
    Admonition,
    Button,
    Combobox,
    ConfirmModal,
    defineMessages,
    injectNotificationManager,
    StyledInput,
    Toggle,
    useVIntl,
} from '@modrinth/ui'
import { openUrl } from '@tauri-apps/plugin-opener'
import { useLocalStorage } from '@vueuse/core'
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'

import providerDescriptionsEn from '@/data/lobehub-provider-descriptions/en-US.json'
import providerDescriptionsZh from '@/data/lobehub-provider-descriptions/zh-CN.json'
import {
    type AIProtocol,
    type AIProviderConfig,
    type AIProviderDefinition,
    type AIState,
    beginOpenAIAuth,
    cancelOpenAIAuth,
    createAICustomProvider,
    disconnectOpenAIAuth,
    fetchAIModels,
    getAICatalog,
    getAIState,
    getOpenAIAuthStatus,
    type OpenAIAuthStatus,
    pollOpenAIAuth,
    removeAICustomProvider,
    removeAIModel,
    setAIProviderKey,
    sharedAIState,
    testAIProvider,
    updateAIModel,
    updateAIProvider,
    updateAISettings,
} from '@/helpers/ai'

import AIIcon from './AIIcon.vue'

const { formatMessage, locale } = useVIntl()
const { handleError } = injectNotificationManager()
const router = useRouter()
const translationHintDismissed = useLocalStorage('axolotl:ai-translation-hint-dismissed', false)
const emptyState: AIState = {
    settings: { enabled: true },
    catalog_source: '',
    providers: [],
}
const catalog = ref<AIProviderDefinition[]>([])
const state = computed(() => sharedAIState.value ?? emptyState)
const loading = ref(true)
const search = ref('')
const selectedId = ref('')
const apiKey = ref('')
const authStatus = ref<OpenAIAuthStatus | null>(null)
const authPending = ref(false)
let authFlow: string | null = null
let authGeneration = 0
async function cancelAuth() {
    authGeneration++
    const flow = authFlow
    authFlow = null
    authPending.value = false
    if (flow) await cancelOpenAIAuth(flow).catch(handleError)
}
onBeforeUnmount(() => {
    void cancelAuth()
})
watch(selectedId, async (id) => {
    await cancelAuth()
    if (id === 'openai-chatgpt') {
        try {
            authStatus.value = await getOpenAIAuthStatus()
        } catch (error) {
            handleError(error)
        }
    }
})
async function connectChatGPT() {
    if (authPending.value) return
    authPending.value = true
    const generation = ++authGeneration
    try {
        const flow = await beginOpenAIAuth()
        if (generation !== authGeneration) {
            await cancelOpenAIAuth(flow.flow_id)
            return
        }
        authFlow = flow.flow_id
        await openUrl(flow.authorization_url)
        while (generation === authGeneration) {
            const result = await pollOpenAIAuth(flow.flow_id)
            if (generation !== authGeneration) return
            if (result.status === 'failed')
                throw new Error(result.message || formatMessage(messages.authFailed))
            if (result.status === 'connected') {
                authFlow = null
                authStatus.value = await getOpenAIAuthStatus()
                await reloadState()
                if (authStatus.value.sharing) {
                    await fetchAIModels('openai-chatgpt')
                    await reloadState()
                }
                return
            }
            await new Promise((resolve) => setTimeout(resolve, 1000))
        }
    } catch (error) {
        handleError(error)
    } finally {
        if (generation === authGeneration) await cancelAuth()
    }
}
async function disconnectChatGPT() {
    await cancelAuth()
    busy.value = true
    try {
        await disconnectOpenAIAuth()
    } catch (error) {
        handleError(error)
    } finally {
        // A failed remote revocation can still complete the local sign-out.
        try {
            authStatus.value = await getOpenAIAuthStatus()
            await reloadState()
        } catch (error) {
            handleError(error)
        }
        busy.value = false
    }
}
const customModelId = ref('')
const customModelName = ref('')
const modelSearch = ref('')
const status = ref('')
const busy = ref(false)
const masterBusy = ref(false)

const messages = defineMessages({
    title: { id: 'app.ai-settings.title', defaultMessage: 'AI providers' },
    description: {
        id: 'app.ai-settings.description',
        defaultMessage: 'Configure text models once, then use them across launcher features.',
    },
    lookingForTranslation: {
        id: 'app.ai-settings.looking-for-translation',
        defaultMessage: 'Looking for content translation?',
    },
    lookingForTranslationDescription: {
        id: 'app.ai-settings.looking-for-translation.description',
        defaultMessage:
            'Translating project titles and descriptions is configured under Language & translation. AI providers here can power that feature when you pick the AI translation service.',
    },
    openLanguageTranslation: {
        id: 'app.ai-settings.open-language-translation',
        defaultMessage: 'Open Language & translation',
    },
    dismissTranslationHint: {
        id: 'app.ai-settings.dismiss-translation-hint',
        defaultMessage: 'Don’t show again',
    },
    masterSwitch: { id: 'app.ai-settings.master-switch', defaultMessage: 'Enable AI features' },
    masterSwitchDescription: {
        id: 'app.ai-settings.master-switch-description',
        defaultMessage:
            'When disabled, AI actions and provider choices are hidden across the launcher.',
    },
    search: { id: 'app.ai-settings.search', defaultMessage: 'Search providers' },
    allProviders: { id: 'app.ai-settings.all-providers', defaultMessage: 'All' },
    enabledProviders: {
        id: 'app.ai-settings.enabled-providers',
        defaultMessage: 'Enabled providers',
    },
    disabledProviders: {
        id: 'app.ai-settings.disabled-providers',
        defaultMessage: 'Disabled providers',
    },
    configuredModels: {
        id: 'app.ai-settings.configured-models',
        defaultMessage: '{count, plural, one {# text model} other {# text models}}',
    },
    noProviders: { id: 'app.ai-settings.no-providers', defaultMessage: 'No providers found.' },
    enabled: { id: 'app.ai-settings.enabled', defaultMessage: 'Enabled' },
    disabled: { id: 'app.ai-settings.disabled', defaultMessage: 'Disabled' },
    authConnect: { id: 'app.ai-settings.auth-connect', defaultMessage: 'Continue with ChatGPT' },
    authDisconnect: { id: 'app.ai-settings.auth-disconnect', defaultMessage: 'Disconnect account' },
    authCancel: { id: 'app.ai-settings.auth-cancel', defaultMessage: 'Cancel sign-in' },
    authUsage: { id: 'app.ai-settings.auth-usage', defaultMessage: 'Manage usage' },
    authSharing: { id: 'app.ai-settings.auth-sharing', defaultMessage: 'Using your ChatGPT plan' },
    authNoSharing: {
        id: 'app.ai-settings.auth-no-sharing',
        defaultMessage:
            'ChatGPT plan usage has not been authorized. Reconnect to review permissions.',
    },
    authFailed: {
        id: 'app.ai-settings.auth-failed',
        defaultMessage: 'ChatGPT sign-in failed. Please try again.',
    },
    addProvider: { id: 'app.ai-settings.add-provider', defaultMessage: 'Add custom provider' },
    customProvider: { id: 'app.ai-settings.custom-provider', defaultMessage: 'Custom provider' },
    customName: { id: 'app.ai-settings.custom-name', defaultMessage: 'Display name (optional)' },
    customNamePlaceholder: {
        id: 'app.ai-settings.custom-name-placeholder',
        defaultMessage: 'e.g. Ollama, OpenRouter, My Gateway',
    },
    protocol: { id: 'app.ai-settings.protocol', defaultMessage: 'API protocol' },
    protocolOpenai: {
        id: 'app.ai-settings.protocol.openai',
        defaultMessage: 'OpenAI compatible',
    },
    protocolAnthropic: {
        id: 'app.ai-settings.protocol.anthropic',
        defaultMessage: 'Anthropic Messages',
    },
    protocolGoogle: {
        id: 'app.ai-settings.protocol.google',
        defaultMessage: 'Google Gemini',
    },
    providerEndpoint: { id: 'app.ai-settings.endpoint', defaultMessage: 'API endpoint' },
    apiKey: { id: 'app.ai-settings.api-key', defaultMessage: 'API key' },
    apiKeyConfigured: {
        id: 'app.ai-settings.api-key-configured',
        defaultMessage: 'A key is stored securely in the operating system credential store.',
    },
    apiKeyOptional: {
        id: 'app.ai-settings.api-key-optional',
        defaultMessage: 'No key is stored. Local providers can work without one.',
    },
    apiKeyRequiredHint: {
        id: 'app.ai-settings.api-key-required-hint',
        defaultMessage:
            'No key is stored yet. Enter an API key from this provider to enable requests.',
    },
    saveKey: { id: 'app.ai-settings.save-key', defaultMessage: 'Save key' },
    clearKey: { id: 'app.ai-settings.clear-key', defaultMessage: 'Clear key' },
    saveProvider: { id: 'app.ai-settings.save-provider', defaultMessage: 'Save provider' },
    saved: { id: 'app.ai-settings.saved', defaultMessage: 'Provider settings saved.' },
    models: { id: 'app.ai-settings.models', defaultMessage: 'Text models' },
    modelId: { id: 'app.ai-settings.model-id', defaultMessage: 'Model ID' },
    modelName: { id: 'app.ai-settings.model-name', defaultMessage: 'Display name (optional)' },
    addModel: { id: 'app.ai-settings.add-model', defaultMessage: 'Add model' },
    removeProvider: {
        id: 'app.ai-settings.remove-provider',
        defaultMessage: 'Remove custom provider',
    },
    confirmRemoveProvider: {
        id: 'app.ai-settings.confirm-remove-provider',
        defaultMessage: 'Remove {name} and its saved API key and models?',
    },
    removeModel: { id: 'app.ai-settings.remove-model', defaultMessage: 'Remove model' },
    refreshModels: { id: 'app.ai-settings.refresh-models', defaultMessage: 'Fetch models' },
    refreshingModels: { id: 'app.ai-settings.refreshing-models', defaultMessage: 'Fetching…' },
    noModels: {
        id: 'app.ai-settings.no-models',
        defaultMessage: 'No models are available. Add a model ID to continue.',
    },
    noMatchingModels: {
        id: 'app.ai-settings.no-matching-models',
        defaultMessage: 'No models match your search.',
    },
    searchModels: { id: 'app.ai-settings.search-models', defaultMessage: 'Search models' },
    testModel: { id: 'app.ai-settings.test-model', defaultMessage: 'Test model' },
    test: { id: 'app.ai-settings.test', defaultMessage: 'Test provider' },
    testing: { id: 'app.ai-settings.testing', defaultMessage: 'Testing…' },
    testSuccess: {
        id: 'app.ai-settings.test-success',
        defaultMessage: 'Connection succeeded: {response}',
    },
})

const protocolOptions = computed(() => [
    { value: 'openai' as AIProtocol, label: formatMessage(messages.protocolOpenai) },
    { value: 'anthropic' as AIProtocol, label: formatMessage(messages.protocolAnthropic) },
    { value: 'google' as AIProtocol, label: formatMessage(messages.protocolGoogle) },
])

function protocolLabel(protocol: AIProtocol) {
    switch (protocol) {
        case 'anthropic':
            return formatMessage(messages.protocolAnthropic)
        case 'google':
            return formatMessage(messages.protocolGoogle)
        default:
            return formatMessage(messages.protocolOpenai)
    }
}

function providerDisplayName(definition: AIProviderDefinition, config: AIProviderConfig) {
    const custom = config.custom_name?.trim()
    if (custom) return custom
    if (isCustomProvider(definition.id)) return formatMessage(messages.customProvider)
    return definition.name
}

function isCustomProvider(id: string) {
    return id === 'custom' || id.startsWith('custom:')
}

const providerItems = computed(() =>
    state.value.providers.flatMap((config) => {
        const template = catalog.value.find(
            (definition) =>
                definition.id ===
                (isCustomProvider(config.provider_id) ? 'custom' : config.provider_id),
        )
        return template ? [{ definition: { ...template, id: config.provider_id }, config }] : []
    }),
)

async function addProvider() {
    busy.value = true
    try {
        const id = await createAICustomProvider()
        await reloadState()
        search.value = ''
        selectProvider(id)
    } catch (error) {
        handleError(error)
    } finally {
        busy.value = false
    }
}

const removeProviderModal = ref<InstanceType<typeof ConfirmModal>>()
const pendingRemoval = ref<{ id: string; name: string } | null>(null)

function showRemoveProvider() {
    const definition = selectedDefinition.value
    const config = selectedConfig.value
    if (!definition || !config || !isCustomProvider(config.provider_id) || busy.value) return
    pendingRemoval.value = { id: config.provider_id, name: providerDisplayName(definition, config) }
    removeProviderModal.value?.show()
}

async function removeProvider() {
    const id = pendingRemoval.value?.id
    if (!id || busy.value) return
    pendingRemoval.value = null
    busy.value = true
    try {
        await removeAICustomProvider(id)
        if (selectedId.value === id) selectProvider('all')
        await reloadState()
    } catch (error) {
        handleError(error)
    } finally {
        busy.value = false
    }
}

const filteredProviderItems = computed(() => {
    const query = search.value.trim().toLocaleLowerCase()
    if (!query) return providerItems.value
    return providerItems.value.filter(
        ({ definition, config }) =>
            providerDisplayName(definition, config).toLocaleLowerCase().includes(query) ||
            definition.name.toLocaleLowerCase().includes(query) ||
            definition.id.includes(query),
    )
})

const enabledProviderItems = computed(() =>
    filteredProviderItems.value.filter(({ config }) => config.enabled),
)
const disabledProviderItems = computed(() =>
    filteredProviderItems.value.filter(({ config }) => !config.enabled),
)
const allEnabledProviderItems = computed(() =>
    providerItems.value.filter(({ config }) => config.enabled),
)
const allDisabledProviderItems = computed(() =>
    providerItems.value.filter(({ config }) => !config.enabled),
)
const providerDescriptions = computed<Record<string, string>>(() =>
    locale.value.toLocaleLowerCase().startsWith('zh')
        ? providerDescriptionsZh
        : providerDescriptionsEn,
)

const selectedDefinition = computed<AIProviderDefinition | undefined>(
    () =>
        providerItems.value.find(({ definition }) => definition.id === selectedId.value)
            ?.definition,
)
const selectedConfig = computed<AIProviderConfig | undefined>(() =>
    state.value.providers.find((provider) => provider.provider_id === selectedId.value),
)
const customDisplayName = computed({
    get: () => selectedConfig.value?.custom_name ?? '',
    set: (value: string) => {
        if (selectedConfig.value) selectedConfig.value.custom_name = value
    },
})
const enabledModels = computed(() =>
    (selectedConfig.value?.models ?? []).filter((model) => model.enabled),
)
const selectedTestModel = ref('')
const modelOptions = computed(() =>
    enabledModels.value.map((model) => ({ value: model.id, label: model.name || model.id })),
)
const filteredModels = computed(() => {
    const query = modelSearch.value.trim().toLocaleLowerCase()
    if (!query) return selectedConfig.value?.models ?? []
    return (selectedConfig.value?.models ?? []).filter((model) =>
        [model.id, model.name, model.source].some((value) =>
            value?.toLocaleLowerCase().includes(query),
        ),
    )
})

function selectProvider(id: string) {
    selectedId.value = id
    apiKey.value = ''
    modelSearch.value = ''
    status.value = ''
    selectedTestModel.value =
        state.value.providers
            .find((provider) => provider.provider_id === id)
            ?.models.find((model) => model.enabled)?.id ?? ''
}

function providerDescription(providerId: string) {
    return providerDescriptions.value[`${providerId}.description`] ?? ''
}

async function reloadState() {
    await getAIState()
    selectedTestModel.value =
        selectedConfig.value?.models.find((model) => model.enabled)?.id ?? selectedTestModel.value
}

async function setMasterEnabled(enabled: boolean | undefined) {
    const next = enabled ?? false
    const previous = state.value.settings.enabled
    state.value.settings.enabled = next
    masterBusy.value = true
    try {
        await updateAISettings(next)
    } catch (error) {
        state.value.settings.enabled = previous
        handleError(error)
    } finally {
        masterBusy.value = false
    }
}

async function saveProvider() {
    const config = selectedConfig.value
    if (!config) return false
    busy.value = true
    try {
        await updateAIProvider({
            provider_id: config.provider_id,
            custom_name: config.custom_name,
            protocol: config.protocol,
            enabled: config.enabled,
            endpoint: config.endpoint,
            settings: config.settings,
        })
        status.value = formatMessage(messages.saved)
        return true
    } catch (error) {
        handleError(error)
        return false
    } finally {
        busy.value = false
    }
}

async function setProviderEnabled(enabled: boolean | undefined) {
    if (!selectedConfig.value) return
    await setProviderEnabledById(selectedConfig.value.provider_id, enabled)
}

async function setProviderEnabledById(providerId: string, enabled: boolean | undefined) {
    const next = enabled ?? false
    const config = state.value.providers.find((provider) => provider.provider_id === providerId)
    if (!config) return
    const previous = config.enabled
    config.enabled = next
    busy.value = true
    try {
        await updateAIProvider({
            provider_id: config.provider_id,
            custom_name: config.custom_name,
            protocol: config.protocol,
            enabled: config.enabled,
            endpoint: config.endpoint,
            settings: config.settings,
        })
    } catch (error) {
        config.enabled = previous
        handleError(error)
    } finally {
        busy.value = false
    }
}

async function saveApiKey() {
    if (!selectedConfig.value || !apiKey.value.trim()) return
    busy.value = true
    try {
        if (!(await saveProvider())) return
        await setAIProviderKey(selectedConfig.value.provider_id, apiKey.value)
        apiKey.value = ''
        await reloadState()
    } catch (error) {
        handleError(error)
    } finally {
        busy.value = false
    }
}

async function clearApiKey() {
    if (!selectedConfig.value) return
    try {
        await setAIProviderKey(selectedConfig.value.provider_id, null)
        await reloadState()
    } catch (error) {
        handleError(error)
    }
}

async function setModelEnabled(modelId: string, enabled: boolean | undefined) {
    const next = enabled ?? false
    const config = selectedConfig.value
    const model = config?.models.find((item) => item.id === modelId)
    if (!config || !model) return
    model.enabled = next
    try {
        await updateAIModel({
            provider_id: config.provider_id,
            model_id: model.id,
            display_name: model.name,
            enabled: next,
        })
        if (next && !selectedTestModel.value) selectedTestModel.value = model.id
    } catch (error) {
        model.enabled = !next
        handleError(error)
    }
}

async function addModel() {
    const config = selectedConfig.value
    if (!config || !customModelId.value.trim()) return
    try {
        await updateAIModel({
            provider_id: config.provider_id,
            model_id: customModelId.value,
            display_name: customModelName.value,
            enabled: true,
        })
        customModelId.value = ''
        customModelName.value = ''
        await reloadState()
    } catch (error) {
        handleError(error)
    }
}

async function removeModel(modelId: string) {
    if (!selectedConfig.value) return
    try {
        await removeAIModel(selectedConfig.value.provider_id, modelId)
        await reloadState()
    } catch (error) {
        handleError(error)
    }
}

async function refreshModels() {
    if (!selectedConfig.value) return
    busy.value = true
    try {
        if (!(await saveProvider())) return
        await fetchAIModels(selectedConfig.value.provider_id)
        await reloadState()
    } catch (error) {
        handleError(error)
    } finally {
        busy.value = false
    }
}

async function testProvider() {
    if (!selectedConfig.value || !selectedTestModel.value) return
    busy.value = true
    status.value = ''
    try {
        if (!(await saveProvider())) return
        const response = await testAIProvider(
            selectedConfig.value.provider_id,
            selectedTestModel.value,
        )
        status.value = formatMessage(messages.testSuccess, { response })
    } catch (error) {
        handleError(error)
    } finally {
        busy.value = false
    }
}

function openLanguageTranslationSettings() {
    void router.push('/settings#language-translation')
}

onMounted(async () => {
    try {
        const [loadedCatalog] = await Promise.all([getAICatalog(), getAIState()])
        catalog.value = loadedCatalog
        selectedId.value = 'all'
        selectProvider(selectedId.value)
    } catch (error) {
        handleError(error)
    } finally {
        loading.value = false
    }
})
</script>

<template>
    <div v-if="loading" class="flex h-full min-h-48 items-center justify-center">
        <SpinnerIcon class="size-6 animate-spin text-[var(--color-text-tertiary)]" />
    </div>

    <div v-else id="settings-target-ai-providers" tabindex="-1" class="ai-provider-layout">
        <aside class="ai-provider-sidebar">
            <div class="ai-provider-search">
                <StyledInput
                    v-model="search"
                    :icon="SearchIcon"
                    :placeholder="formatMessage(messages.search)"
                    clearable
                    wrapper-class="w-full"
                />
            </div>
            <div class="ai-provider-list">
                <button
                    type="button"
                    class="ai-provider-item ai-provider-add"
                    :disabled="busy"
                    @click="addProvider"
                >
                    <PlusIcon class="size-[22px] shrink-0" />
                    <span class="min-w-0 flex-1 truncate text-left text-sm">{{
                        formatMessage(messages.addProvider)
                    }}</span>
                </button>
                <button
                    v-if="!search.trim()"
                    type="button"
                    class="ai-provider-item mb-1"
                    :class="{ selected: selectedId === 'all' }"
                    @click="selectProvider('all')"
                >
                    <GridIcon class="size-[22px] shrink-0" />
                    <span class="min-w-0 flex-1 truncate text-left text-sm font-semibold">
                        {{ formatMessage(messages.allProviders) }}
                    </span>
                </button>

                <div v-if="enabledProviderItems.length" class="flex flex-none flex-col gap-1">
                    <p
                        class="m-0 flex items-center justify-between px-2 pb-1 pt-2 text-xs font-semibold text-[var(--color-text-tertiary)]"
                    >
                        <span>{{ formatMessage(messages.enabledProviders) }}</span>
                        <span>{{ enabledProviderItems.length }}</span>
                    </p>
                    <button
                        v-for="{ definition: provider, config } in enabledProviderItems"
                        :key="provider.id"
                        type="button"
                        class="ai-provider-item"
                        :class="{ selected: selectedId === provider.id }"
                        @click="selectProvider(provider.id)"
                    >
                        <AIIcon kind="provider-avatar" :value="provider.id" :size="22" />
                        <span class="min-w-0 flex-1 truncate text-left text-sm font-semibold">
                            {{ providerDisplayName(provider, config) }}
                        </span>
                        <span class="size-2 shrink-0 rounded-full bg-green" />
                    </button>
                </div>

                <div v-if="disabledProviderItems.length" class="flex flex-none flex-col gap-1">
                    <p
                        class="m-0 flex items-center justify-between px-2 pb-1 pt-2 text-xs font-semibold text-[var(--color-text-tertiary)]"
                    >
                        <span>{{ formatMessage(messages.disabledProviders) }}</span>
                        <span>{{ disabledProviderItems.length }}</span>
                    </p>
                    <button
                        v-for="{ definition: provider, config } in disabledProviderItems"
                        :key="provider.id"
                        type="button"
                        class="ai-provider-item"
                        :class="{ selected: selectedId === provider.id }"
                        @click="selectProvider(provider.id)"
                    >
                        <AIIcon kind="provider-avatar" :value="provider.id" :size="22" />
                        <span class="min-w-0 flex-1 truncate text-left text-sm font-semibold">
                            {{ providerDisplayName(provider, config) }}
                        </span>
                    </button>
                </div>
                <p
                    v-if="filteredProviderItems.length === 0"
                    class="m-2 text-sm text-[var(--color-text-tertiary)]"
                >
                    {{ formatMessage(messages.noProviders) }}
                </p>
            </div>
            <div class="ai-master-switch">
                <label
                    for="ai-master-switch"
                    class="min-w-0 text-sm font-semibold text-[var(--color-text-primary)]"
                >
                    {{ formatMessage(messages.masterSwitch) }}
                </label>
                <Toggle
                    id="ai-master-switch"
                    :model-value="state.settings.enabled"
                    :disabled="masterBusy"
                    small
                    @update:model-value="setMasterEnabled"
                />
            </div>
        </aside>

        <section v-if="selectedId === 'all'" class="ai-provider-overview">
            <Admonition v-if="!translationHintDismissed" type="info">
                <div class="flex flex-col gap-2">
                    <strong class="text-[var(--color-text-primary)]">
                        {{ formatMessage(messages.lookingForTranslation) }}
                    </strong>
                    <span class="text-sm text-[var(--color-text-tertiary)]">
                        {{ formatMessage(messages.lookingForTranslationDescription) }}
                    </span>
                    <div class="flex flex-wrap gap-2">
                        <Button type="outlined" @click="openLanguageTranslationSettings">
                            {{ formatMessage(messages.openLanguageTranslation) }}
                        </Button>
                        <Button type="quiet" @click="translationHintDismissed = true">
                            {{ formatMessage(messages.dismissTranslationHint) }}
                        </Button>
                    </div>
                </div>
            </Admonition>

            <div v-if="allEnabledProviderItems.length" class="ai-overview-group">
                <div class="ai-overview-heading">
                    <h2>{{ formatMessage(messages.enabledProviders) }}</h2>
                    <span>{{ allEnabledProviderItems.length }}</span>
                </div>
                <div class="ai-provider-grid grid grid-cols-2 gap-3">
                    <article
                        v-for="{ definition, config } in allEnabledProviderItems"
                        :key="definition.id"
                        class="ai-provider-card"
                    >
                        <button
                            type="button"
                            class="ai-provider-card-main"
                            @click="selectProvider(definition.id)"
                        >
                            <span class="ai-provider-card-title">
                                <template v-if="isCustomProvider(definition.id)">
                                    <AIIcon
                                        kind="provider-avatar"
                                        :value="definition.id"
                                        :size="24"
                                    />
                                    <strong>{{ providerDisplayName(definition, config) }}</strong>
                                </template>
                                <AIIcon
                                    v-else
                                    kind="provider-combine"
                                    :value="definition.id"
                                    :size="24"
                                />
                            </span>
                            <span class="ai-provider-card-description">
                                {{ providerDescription(definition.id) }}
                            </span>
                        </button>
                        <div
                            class="mt-auto flex min-h-11 items-center justify-between gap-3 bg-transparent px-4 text-xs font-semibold text-[var(--color-text-tertiary)]"
                        >
                            <span>
                                {{ protocolLabel(config.protocol) }}
                                ·
                                {{
                                    formatMessage(messages.configuredModels, {
                                        count: config.models.length,
                                    })
                                }}
                            </span>
                            <Toggle
                                :id="`ai-overview-provider-${definition.id}`"
                                :model-value="config.enabled"
                                :disabled="busy"
                                small
                                @update:model-value="setProviderEnabledById(definition.id, $event)"
                            />
                        </div>
                    </article>
                </div>
            </div>

            <div class="ai-overview-group">
                <div class="ai-overview-heading">
                    <h2>{{ formatMessage(messages.disabledProviders) }}</h2>
                    <span>{{ allDisabledProviderItems.length }}</span>
                </div>
                <div class="ai-provider-grid grid grid-cols-2 gap-3">
                    <article
                        v-for="{ definition, config } in allDisabledProviderItems"
                        :key="definition.id"
                        class="ai-provider-card"
                    >
                        <button
                            type="button"
                            class="ai-provider-card-main"
                            @click="selectProvider(definition.id)"
                        >
                            <span class="ai-provider-card-title">
                                <template v-if="isCustomProvider(definition.id)">
                                    <AIIcon
                                        kind="provider-avatar"
                                        :value="definition.id"
                                        :size="24"
                                    />
                                    <strong>{{ providerDisplayName(definition, config) }}</strong>
                                </template>
                                <AIIcon
                                    v-else
                                    kind="provider-combine"
                                    :value="definition.id"
                                    :size="24"
                                />
                            </span>
                            <span class="ai-provider-card-description">
                                {{ providerDescription(definition.id) }}
                            </span>
                        </button>
                        <div
                            class="mt-auto flex min-h-11 items-center justify-between gap-3 bg-transparent px-4 text-xs font-semibold text-[var(--color-text-tertiary)]"
                        >
                            <span>
                                {{ protocolLabel(config.protocol) }}
                                ·
                                {{
                                    formatMessage(messages.configuredModels, {
                                        count: config.models.length,
                                    })
                                }}
                            </span>
                            <Toggle
                                :id="`ai-overview-provider-${definition.id}`"
                                :model-value="config.enabled"
                                :disabled="busy"
                                small
                                @update:model-value="setProviderEnabledById(definition.id, $event)"
                            />
                        </div>
                    </article>
                </div>
            </div>
        </section>

        <section v-else-if="selectedDefinition && selectedConfig" class="ai-provider-detail">
            <header class="ai-provider-detail-header">
                <div class="flex min-w-0 items-center gap-3">
                    <AIIcon kind="provider-avatar" :value="selectedDefinition.id" :size="40" />
                    <div class="min-w-0">
                        <h3
                            class="m-0 truncate text-base font-semibold text-[var(--color-text-primary)]"
                        >
                            {{ providerDisplayName(selectedDefinition, selectedConfig) }}
                        </h3>
                        <p class="m-0 mt-0.5 text-xs text-[var(--color-text-tertiary)]">
                            {{ protocolLabel(selectedConfig.protocol) }} ·
                            {{ selectedDefinition.id }}
                        </p>
                    </div>
                </div>
                <div
                    class="ai-provider-detail-actions flex shrink-0 items-center gap-2 text-sm font-semibold text-[var(--color-text-tertiary)]"
                >
                    <Button
                        v-if="isCustomProvider(selectedConfig.provider_id)"
                        v-tooltip="formatMessage(messages.removeProvider)"
                        type="quiet"
                        icon-only
                        :label="formatMessage(messages.removeProvider)"
                        :disabled="busy"
                        @click="showRemoveProvider"
                    >
                        <TrashIcon />
                    </Button>
                    {{
                        formatMessage(selectedConfig.enabled ? messages.enabled : messages.disabled)
                    }}
                    <Toggle
                        :id="`ai-provider-${selectedDefinition.id}`"
                        :model-value="selectedConfig.enabled"
                        :disabled="busy"
                        @update:model-value="setProviderEnabled"
                    />
                </div>
            </header>

            <div class="ai-provider-detail-scroll">
                <div
                    v-if="selectedDefinition.id !== 'openai-chatgpt'"
                    class="ai-provider-connection-fields grid grid-cols-1 gap-4 lg:grid-cols-2"
                >
                    <template v-if="isCustomProvider(selectedDefinition.id)">
                        <label
                            class="flex flex-col gap-1.5 text-sm font-semibold text-[var(--color-text-primary)]"
                        >
                            {{ formatMessage(messages.customName) }}
                            <StyledInput
                                v-model="customDisplayName"
                                :placeholder="formatMessage(messages.customNamePlaceholder)"
                                wrapper-class="w-full"
                            />
                        </label>
                        <label
                            class="flex flex-col gap-1.5 text-sm font-semibold text-[var(--color-text-primary)]"
                        >
                            {{ formatMessage(messages.protocol) }}
                            <Combobox
                                v-model="selectedConfig.protocol"
                                :options="protocolOptions"
                            />
                        </label>
                    </template>
                    <label
                        class="flex flex-col gap-1.5 text-sm font-semibold text-[var(--color-text-primary)] lg:col-span-2"
                    >
                        {{ formatMessage(messages.providerEndpoint) }}
                        <StyledInput
                            v-model="selectedConfig.endpoint"
                            type="url"
                            :placeholder="
                                selectedDefinition.default_endpoint || 'https://api.example.com/v1'
                            "
                            wrapper-class="w-full"
                        />
                    </label>
                </div>

                <div v-if="selectedDefinition.id === 'openai-chatgpt'" class="flex flex-col gap-3">
                    <p v-if="authStatus?.connected" class="m-0 text-sm">{{ authStatus.email }}</p>
                    <p v-if="authStatus?.connected" class="m-0 text-sm">
                        {{
                            formatMessage(
                                authStatus.sharing ? messages.authSharing : messages.authNoSharing,
                            )
                        }}
                    </p>
                    <div class="flex flex-wrap gap-2">
                        <Button
                            type="outlined"
                            :disabled="busy || authPending"
                            @click="connectChatGPT"
                            >{{ formatMessage(messages.authConnect) }}</Button
                        >
                        <Button v-if="authPending" type="quiet" @click="cancelAuth">{{
                            formatMessage(messages.authCancel)
                        }}</Button>
                        <Button
                            v-if="authStatus?.connected"
                            type="quiet"
                            :disabled="busy || authPending"
                            @click="disconnectChatGPT"
                            >{{ formatMessage(messages.authDisconnect) }}</Button
                        >
                        <Button
                            type="quiet"
                            @click="openUrl('https://chatgpt.com/#settings/Usage')"
                            >{{ formatMessage(messages.authUsage) }}</Button
                        >
                    </div>
                </div>
                <div v-else class="ai-provider-credentials">
                    <div class="flex flex-col gap-2">
                        <label
                            class="flex flex-col gap-1.5 text-sm font-semibold text-[var(--color-text-primary)]"
                        >
                            {{ formatMessage(messages.apiKey) }}
                            <StyledInput
                                v-model="apiKey"
                                :icon="KeyIcon"
                                type="password"
                                autocomplete="off"
                                wrapper-class="w-full"
                            />
                        </label>
                        <p class="m-0 text-xs text-[var(--color-text-tertiary)]">
                            {{
                                formatMessage(
                                    selectedConfig.has_api_key
                                        ? messages.apiKeyConfigured
                                        : selectedDefinition.auth_type === 'none'
                                          ? messages.apiKeyOptional
                                          : messages.apiKeyRequiredHint,
                                )
                            }}
                        </p>
                        <div class="flex flex-wrap gap-2">
                            <Button
                                type="base"
                                :disabled="busy || !apiKey.trim()"
                                @click="saveApiKey"
                            >
                                <CheckIcon />{{ formatMessage(messages.saveKey) }}
                            </Button>
                            <Button
                                v-if="selectedConfig.has_api_key"
                                type="outlined"
                                color="red"
                                :disabled="busy"
                                @click="clearApiKey"
                            >
                                <TrashIcon />{{ formatMessage(messages.clearKey) }}
                            </Button>
                        </div>
                    </div>
                </div>

                <div class="ai-provider-models-section">
                    <div class="flex flex-wrap items-center justify-between gap-2">
                        <h4 class="m-0 text-sm font-semibold text-[var(--color-text-primary)]">
                            {{ formatMessage(messages.models) }}
                        </h4>
                        <div class="ai-model-actions">
                            <StyledInput
                                v-model="modelSearch"
                                :icon="SearchIcon"
                                :placeholder="formatMessage(messages.searchModels)"
                                clearable
                                wrapper-class="w-full sm:w-64"
                            />
                            <Button
                                v-if="selectedDefinition.show_model_fetcher"
                                type="outlined"
                                :disabled="busy || !selectedConfig.endpoint.trim()"
                                @click="refreshModels"
                            >
                                <RefreshCwIcon :class="{ 'animate-spin': busy }" />
                                {{
                                    formatMessage(
                                        busy ? messages.refreshingModels : messages.refreshModels,
                                    )
                                }}
                            </Button>
                        </div>
                    </div>
                    <div v-if="filteredModels.length" class="ai-model-list">
                        <div v-for="model in filteredModels" :key="model.id" class="ai-model-row">
                            <AIIcon kind="model" :value="model.id" :size="32" />
                            <div class="min-w-0 flex-1">
                                <p
                                    class="m-0 truncate text-sm font-semibold text-[var(--color-text-primary)]"
                                >
                                    {{ model.name || model.id }}
                                </p>
                                <p
                                    class="m-0 mt-0.5 truncate text-xs text-[var(--color-text-tertiary)]"
                                >
                                    {{ model.id }} · {{ model.source }}
                                </p>
                            </div>
                            <Button
                                v-if="model.source === 'custom'"
                                v-tooltip="formatMessage(messages.removeModel)"
                                type="quiet"
                                :aria-label="formatMessage(messages.removeModel)"
                                @click="removeModel(model.id)"
                            >
                                <TrashIcon />
                            </Button>
                            <Toggle
                                :id="`ai-model-${selectedDefinition.id}-${model.id}`"
                                :model-value="model.enabled"
                                :disabled="busy"
                                small
                                @update:model-value="setModelEnabled(model.id, $event)"
                            />
                        </div>
                    </div>
                    <p v-else class="m-0 text-sm text-[var(--color-text-tertiary)]">
                        {{
                            formatMessage(
                                selectedConfig.models.length
                                    ? messages.noMatchingModels
                                    : messages.noModels,
                            )
                        }}
                    </p>
                    <div
                        class="grid grid-cols-1 gap-2 lg:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto]"
                    >
                        <StyledInput
                            v-model="customModelId"
                            :placeholder="formatMessage(messages.modelId)"
                            wrapper-class="w-full"
                        />
                        <StyledInput
                            v-model="customModelName"
                            :placeholder="formatMessage(messages.modelName)"
                            wrapper-class="w-full"
                        />
                        <Button type="base" :disabled="!customModelId.trim()" @click="addModel">
                            <PlusIcon />{{ formatMessage(messages.addModel) }}
                        </Button>
                    </div>
                </div>

                <div class="ai-provider-actions">
                    <label
                        class="flex min-w-48 flex-1 flex-col gap-1.5 text-sm font-semibold text-[var(--color-text-primary)]"
                    >
                        {{ formatMessage(messages.testModel) }}
                        <Combobox v-model="selectedTestModel" :options="modelOptions" />
                    </label>
                    <Button type="base" :disabled="busy" @click="saveProvider">
                        <CheckIcon />{{ formatMessage(messages.saveProvider) }}
                    </Button>
                    <Button
                        type="colored"
                        color="brand"
                        :disabled="busy || !selectedTestModel"
                        @click="testProvider"
                    >
                        <PlugIcon />{{ formatMessage(busy ? messages.testing : messages.test) }}
                    </Button>
                </div>
                <p v-if="status" class="m-0 text-sm text-[var(--color-text-tertiary)]">
                    {{ status }}
                </p>
            </div>
        </section>
        <ConfirmModal
            ref="removeProviderModal"
            danger
            :markdown="false"
            :title="formatMessage(messages.removeProvider)"
            :description="
                formatMessage(messages.confirmRemoveProvider, { name: pendingRemoval?.name ?? '' })
            "
            :proceed-icon="TrashIcon"
            :proceed-label="formatMessage(messages.removeProvider)"
            @proceed="removeProvider"
        />
    </div>
</template>

<style scoped>
.ai-provider-layout {
    display: grid;
    grid-template-columns: minmax(14rem, 16rem) minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr);
    height: 100%;
    min-height: 0;
    width: 100%;
    overflow: hidden;
    box-sizing: border-box;
    border-radius: var(--radius-lg);
}

.ai-provider-sidebar {
    display: flex;
    height: 100%;
    min-height: 0;
    min-width: 0;
    flex-direction: column;
    overflow: hidden;
    border-right: 1px solid
        var(--settings-divider, color-mix(in srgb, var(--surface-4) 55%, transparent));
}

.ai-provider-search {
    flex: none;
    padding: var(--gap-lg);
    border-bottom: 1px solid
        var(--settings-divider, color-mix(in srgb, var(--surface-4) 55%, transparent));
}

.ai-provider-list,
.ai-provider-overview,
.ai-model-list {
    min-height: 0;
    overflow-y: auto;
}

.ai-provider-list {
    display: flex;
    flex: 1 1 0;
    flex-direction: column;
    gap: var(--gap-sm);
    overscroll-behavior: contain;
    overflow-x: hidden;
    overflow-y: auto;
    padding: 0 var(--gap-md) var(--gap-md);
    scrollbar-gutter: stable;
    touch-action: pan-y;
}

.ai-provider-item {
    display: flex;
    width: 100%;
    min-height: 2.25rem;
    flex: none;
    align-items: center;
    gap: var(--gap-sm);
    box-sizing: border-box;
    padding: 0 var(--gap-sm);
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--color-text-tertiary);
    cursor: pointer;
    transition:
        background-color 120ms ease,
        color 120ms ease;
}

.ai-provider-item:not(:disabled):hover,
.ai-provider-item:not(:disabled):focus-visible {
    background: var(--surface-3);
    color: var(--color-text-primary);
}

.ai-provider-add {
    margin-top: var(--gap-sm);
}
.ai-provider-add:disabled {
    opacity: 0.5;
    cursor: default;
}
.ai-provider-item:not(:disabled):focus-visible {
    outline: 2px solid var(--color-brand);
    outline-offset: -2px;
}

.ai-provider-item.selected {
    background: var(--color-button-bg-selected);
    color: var(--color-button-text-selected);
}

.ai-master-switch {
    display: flex;
    min-height: 3.5rem;
    flex: none;
    align-items: center;
    justify-content: space-between;
    gap: var(--gap-md);
    padding: var(--gap-md) var(--gap-lg);
    border-top: 1px solid
        var(--settings-divider, color-mix(in srgb, var(--surface-4) 55%, transparent));
}

.ai-provider-overview {
    display: flex;
    height: 100%;
    min-width: 0;
    box-sizing: border-box;
    flex-direction: column;
    gap: var(--gap-xl);
    padding: var(--gap-xl);
    scrollbar-gutter: stable;
}

.ai-overview-group {
    display: flex;
    flex-direction: column;
    gap: var(--gap-md);
}

.ai-overview-heading {
    display: flex;
    align-items: center;
    gap: var(--gap-sm);
}

.ai-overview-heading h2 {
    margin: 0;
    color: var(--color-text-primary);
    font-size: 1rem;
    font-weight: 700;
}

.ai-overview-heading span {
    display: inline-flex;
    min-width: 1.5rem;
    height: 1.5rem;
    align-items: center;
    justify-content: center;
    box-sizing: border-box;
    padding: 0 0.4rem;
    border-radius: var(--radius-sm);
    background: var(--surface-3);
    color: var(--color-text-tertiary);
    font-size: 0.75rem;
    font-weight: 700;
}

.ai-provider-card {
    display: flex;
    min-width: 0;
    flex-direction: column;
    overflow: hidden;
    border: 1px solid var(--surface-4);
    border-radius: var(--radius-md);
    background: var(--surface-2);
    transition:
        border-color 150ms ease,
        background-color 150ms ease;
}

.ai-provider-card:hover,
.ai-provider-card:focus-within {
    border-color: var(--surface-5);
    background: var(--surface-3);
}

.ai-provider-card-main {
    display: flex;
    min-height: 8.5rem;
    min-width: 0;
    box-sizing: border-box;
    flex-direction: column;
    align-items: stretch;
    gap: 0.875rem;
    padding: 1rem;
    border: 0;
    background: transparent;
    color: inherit;
    cursor: pointer;
}

.ai-provider-card-main:focus-visible {
    outline: 2px solid var(--color-brand);
    outline-offset: -2px;
}

.ai-provider-card-title {
    display: flex;
    min-width: 0;
    align-items: center;
    gap: 0.75rem;
}

.ai-provider-card-title strong {
    display: block;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--color-text-primary);
    font-size: 1rem;
    font-weight: 700;
}

.ai-provider-card-description {
    display: -webkit-box;
    overflow: hidden;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 3;
    color: var(--color-text-tertiary);
    font-size: 0.8125rem;
    line-height: 1.45;
    text-align: left;
    white-space: pre-line;
}

.ai-provider-detail {
    display: flex;
    height: 100%;
    min-width: 0;
    flex-direction: column;
    overflow: hidden;
}

.ai-provider-detail-header {
    display: flex;
    min-height: 5.25rem;
    flex: none;
    align-items: center;
    justify-content: space-between;
    gap: var(--gap-lg);
    padding: var(--gap-lg) var(--gap-xl);
    border-bottom: 1px solid
        var(--settings-divider, color-mix(in srgb, var(--surface-4) 55%, transparent));
    background: transparent;
}

.ai-provider-detail-actions {
    flex-wrap: wrap;
    justify-content: flex-end;
}

.ai-provider-detail-scroll {
    display: flex;
    min-height: 0;
    flex: 1;
    flex-direction: column;
    gap: var(--gap-xl);
    overflow-y: auto;
    padding: var(--gap-xl);
    scrollbar-gutter: stable;
}

@media (min-width: 1024px) {
    .ai-provider-connection-fields > :first-child:last-child {
        grid-column: span 2 / span 2;
    }
}

.ai-provider-credentials {
    display: flex;
    flex-direction: column;
    gap: 0.875rem;
}

.ai-provider-actions {
    display: flex;
    flex-direction: row;
    flex-wrap: wrap;
    align-items: end;
    gap: 0.5rem;
}

.ai-model-actions {
    display: flex;
    min-width: 0;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: 0.5rem;
    margin-left: auto;
}

.ai-model-list {
    display: flex;
    max-height: 15rem;
    flex-direction: column;
    gap: 0.25rem;
}

.ai-model-row {
    display: flex;
    min-height: 3.25rem;
    align-items: center;
    gap: 0.75rem;
    box-sizing: border-box;
    padding: 0.625rem 0.75rem;
    border-radius: var(--radius-sm);
    transition: background-color 120ms ease;
}

.ai-model-row:hover {
    background: var(--surface-3);
}

@media (max-width: 760px) {
    .ai-provider-detail-header {
        align-items: flex-start;
        flex-wrap: wrap;
    }

    .ai-provider-detail-actions {
        width: 100%;
        justify-content: flex-start;
    }

    .ai-provider-layout {
        grid-template-columns: minmax(0, 1fr);
        overflow-y: auto;
    }

    .ai-provider-sidebar {
        max-height: 16rem;
        border-right: 0;
        border-bottom: 1px solid
            var(--settings-divider, color-mix(in srgb, var(--surface-4) 55%, transparent));
    }

    .ai-provider-detail {
        height: auto;
        overflow: visible;
    }

    .ai-provider-detail-scroll {
        overflow: visible;
    }

    .ai-provider-overview {
        height: auto;
        overflow: visible;
    }

    .ai-provider-grid {
        grid-template-columns: minmax(0, 1fr);
    }

    .ai-model-actions {
        width: 100%;
        justify-content: flex-start;
        margin-left: 0;
    }
}
</style>
