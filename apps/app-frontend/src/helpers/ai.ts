// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { ref } from 'vue'

import { invoke } from '@/helpers/invoke'

export type AIProtocol = 'openai' | 'anthropic' | 'google'

export type AIAuthType = 'apiKey' | 'none' | 'oauth'

export interface AIProviderDefinition {
    id: string
    name: string
    protocol: AIProtocol
    auth_type: AIAuthType
    default_endpoint: string
    check_model: string
    show_model_fetcher: boolean
    required_settings: string[]
}

export interface AIProviderModel {
    id: string
    name: string
    enabled: boolean
    source: 'builtin' | 'custom' | 'remote'
}

export interface AIProviderConfig {
    provider_id: string
    custom_name: string | null
    protocol: AIProtocol
    enabled: boolean
    endpoint: string
    settings: Record<string, string>
    has_api_key: boolean
    configured_credentials: string[]
    oauth_connected: boolean
    available_for_requests?: boolean
    models: AIProviderModel[]
}

export interface AIState {
    settings: { enabled: boolean }
    catalog_source: string
    providers: AIProviderConfig[]
}

export interface AIProviderConfigUpdate {
    provider_id: string
    custom_name: string | null
    protocol?: AIProtocol
    enabled: boolean
    endpoint: string
    settings: Record<string, string>
}

export interface AIModelUpdate {
    provider_id: string
    model_id: string
    display_name: string
    enabled: boolean
}

export const sharedAIState = ref<AIState | null>(null)

export async function getAICatalog(): Promise<AIProviderDefinition[]> {
    return await invoke('plugin:ai|ai_get_catalog')
}

export async function getAIState(): Promise<AIState> {
    const state = await invoke<AIState>('plugin:ai|ai_get_state')
    sharedAIState.value = state
    return state
}

export async function updateAISettings(enabled: boolean): Promise<void> {
    await invoke('plugin:ai|ai_update_settings', { settings: { enabled } })
    if (sharedAIState.value) sharedAIState.value.settings.enabled = enabled
}

export async function updateAIProvider(update: AIProviderConfigUpdate): Promise<void> {
    await invoke('plugin:ai|ai_update_provider', { update })
}

export async function setAIProviderKey(providerId: string, secret: string | null): Promise<void> {
    await invoke('plugin:ai|ai_set_api_key', { providerId, secret })
}

export async function updateAIModel(update: AIModelUpdate): Promise<void> {
    await invoke('plugin:ai|ai_update_model', { update })
}

export async function removeAIModel(providerId: string, modelId: string): Promise<void> {
    await invoke('plugin:ai|ai_remove_model', { providerId, modelId })
}

export async function fetchAIModels(providerId: string): Promise<AIProviderModel[]> {
    return await invoke('plugin:ai|ai_fetch_models', { providerId })
}

export async function testAIProvider(providerId: string, modelId: string): Promise<string> {
    return await invoke('plugin:ai|ai_test_provider', { providerId, modelId })
}

export async function createAICustomProvider(): Promise<string> {
    return await invoke('plugin:ai|ai_create_custom_provider')
}

export interface OpenAIAuthStatus {
    connected: boolean
    email?: string | null
    sharing: boolean
}
export const getOpenAIAuthStatus = () => invoke<OpenAIAuthStatus>('plugin:ai|ai_openai_auth_status')
export const beginOpenAIAuth = () =>
    invoke<{ flow_id: string; authorization_url: string }>('plugin:ai|ai_openai_auth_begin')
export const pollOpenAIAuth = (flowId: string) =>
    invoke<{ status: 'pending' | 'connected' | 'failed'; message?: string }>(
        'plugin:ai|ai_openai_auth_poll',
        { flowId },
    )
export const cancelOpenAIAuth = (flowId: string) =>
    invoke<void>('plugin:ai|ai_openai_auth_cancel', { flowId })
export const disconnectOpenAIAuth = () => invoke<void>('plugin:ai|ai_openai_auth_disconnect')

export async function removeAICustomProvider(providerId: string): Promise<void> {
    await invoke('plugin:ai|ai_remove_custom_provider', { providerId })
}
