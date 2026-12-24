// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { mount } from '@vue/test-utils'
import { expect, it, vi } from 'vitest'

import type { AIProviderDefinition } from '@/helpers/ai'

import AISettings from './AISettings.vue'

const backend = vi.hoisted(() => ({
    create: vi.fn(),
    remove: vi.fn(),
    save: vi.fn(),
    error: vi.fn(),
    catalog: vi.fn(async (): Promise<AIProviderDefinition[]> => [
        {
            id: 'custom',
            name: 'Custom',
            protocol: 'openai',
            auth_type: 'none',
            default_endpoint: '',
            check_model: '',
            show_model_fetcher: true,
            required_settings: [],
        },
    ]),
    begin: vi.fn(async () => ({
        flow_id: 'flow',
        authorization_url: 'https://auth.openai.com/authorize',
    })),
    poll: vi.fn(async () => ({ status: 'connected' })),
    cancel: vi.fn(async () => undefined),
    disconnect: vi.fn(),
    status: vi.fn(async () => ({ connected: true, email: 'test@example.test', sharing: false })),
    fetch: vi.fn(),
    open: vi.fn(),
}))
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: backend.open }))
vi.mock('vue-router', () => ({ useRouter: () => ({ push: vi.fn() }) }))
vi.mock('./AIIcon.vue', () => ({ default: { render: () => null } }))
vi.mock('@modrinth/ui', async () => {
    const { defineComponent, h, ref } = await import('vue')
    const slot = defineComponent({
        setup:
            (_, { attrs, slots }) =>
            () =>
                h('button', { 'aria-label': attrs.label }, slots.default?.()),
    })
    return {
        ConfirmModal: defineComponent({
            emits: ['proceed'],
            setup(_, { expose, emit }) {
                const visible = ref(false)
                expose({
                    show: () => {
                        visible.value = true
                    },
                })
                return () =>
                    visible.value
                        ? h('div', { role: 'dialog' }, [
                              h(
                                  'button',
                                  {
                                      onClick: () => {
                                          visible.value = false
                                      },
                                  },
                                  'Cancel',
                              ),
                              h(
                                  'button',
                                  {
                                      onClick: () => {
                                          visible.value = false
                                          emit('proceed')
                                      },
                                  },
                                  'Confirm',
                              ),
                          ])
                        : null
            },
        }),
        Button: slot,
        Admonition: slot,
        Combobox: defineComponent({ render: () => null }),
        Toggle: defineComponent({ render: () => null }),
        StyledInput: defineComponent({
            inheritAttrs: false,
            props: ['modelValue'],
            emits: ['update:modelValue'],
            setup:
                (props, { attrs, emit }) =>
                () =>
                    h('input', {
                        ...attrs,
                        value: props.modelValue,
                        onInput: (event: Event) =>
                            emit('update:modelValue', (event.target as HTMLInputElement).value),
                    }),
        }),
        defineMessages: (messages: unknown) => messages,
        useVIntl: () => ({
            locale: { value: 'en-US' },
            formatMessage: (message: { defaultMessage: string }) => message.defaultMessage,
        }),
        injectNotificationManager: () => ({ handleError: backend.error }),
    }
})
vi.mock('@/helpers/ai', async () => {
    const { ref } = await import('vue')
    const sharedAIState = ref({
        settings: { enabled: true },
        catalog_source: '',
        providers: [
            {
                provider_id: 'custom',
                custom_name: 'Existing gateway',
                protocol: 'openai',
                enabled: true,
                endpoint: 'https://example.com/v1',
                settings: {},
                models: [],
                configured_credentials: [],
                has_api_key: true,
                oauth_connected: false,
            },
        ],
    })
    backend.create.mockImplementation(async () => {
        const id = 'custom:' + sharedAIState.value.providers.length
        sharedAIState.value.providers.push({
            ...sharedAIState.value.providers[0],
            provider_id: id,
            custom_name: '',
            has_api_key: false,
        })
        return id
    })
    return {
        sharedAIState,
        getAIState: async () => sharedAIState.value,
        getAICatalog: backend.catalog,
        createAICustomProvider: backend.create,
        removeAICustomProvider: async (id: string) => {
            backend.remove(id)
            sharedAIState.value.providers = sharedAIState.value.providers.filter(
                (provider) => provider.provider_id !== id,
            )
        },
        updateAIProvider: backend.save,
        fetchAIModels: backend.fetch,
        beginOpenAIAuth: backend.begin,
        pollOpenAIAuth: backend.poll,
        cancelOpenAIAuth: backend.cancel,
        disconnectOpenAIAuth: backend.disconnect,
        getOpenAIAuthStatus: backend.status,
        removeAIModel: vi.fn(),
        setAIProviderKey: vi.fn(),
        testAIProvider: vi.fn(),
        updateAIModel: vi.fn(),
        updateAISettings: vi.fn(),
    }
})

it('adds two independent custom instances and saves the selected instance without replacing the existing gateway', async () => {
    const { flushPromises } = await import('@vue/test-utils')
    const wrapper = mount(AISettings)
    const click = async (text: string) => {
        const button = wrapper.findAll('button').find((item) => item.text() === text)
        expect(button).toBeDefined()
        await button!.trigger('click')
        await flushPromises()
    }
    try {
        await flushPromises()
        await click('Add custom provider')
        const name = wrapper.get('input[placeholder="e.g. Ollama, OpenRouter, My Gateway"]')
        await name.setValue('First new gateway')
        await click('Save provider')
        expect(backend.save).toHaveBeenLastCalledWith(
            expect.objectContaining({ provider_id: 'custom:1', custom_name: 'First new gateway' }),
        )
        await click('Add custom provider')
        await wrapper
            .get('input[placeholder="e.g. Ollama, OpenRouter, My Gateway"]')
            .setValue('Second new gateway')
        await click('Save provider')
        expect(backend.save).toHaveBeenLastCalledWith(
            expect.objectContaining({ provider_id: 'custom:2', custom_name: 'Second new gateway' }),
        )
        await click('Existing gateway')
        await click('Save provider')
        expect(backend.save).toHaveBeenLastCalledWith(
            expect.objectContaining({
                provider_id: 'custom',
                endpoint: 'https://example.com/v1',
                custom_name: 'Existing gateway',
            }),
        )
        await click('Second new gateway')
        const remove = wrapper.get('button[aria-label="Remove custom provider"]')
        await remove.trigger('click')
        await click('Cancel')
        expect(backend.remove).not.toHaveBeenCalled()
        await remove.trigger('click')
        await click('Confirm')
        expect(backend.remove).toHaveBeenCalledExactlyOnceWith('custom:2')
        expect(wrapper.text()).not.toContain('Second new gateway')
        expect(wrapper.text()).toContain('Existing gateway')
        expect(backend.error).not.toHaveBeenCalled()
    } finally {
        wrapper.unmount()
    }
})

it('requires plan permission after ChatGPT sign-in and hides the API key controls', async () => {
    const { sharedAIState } = await import('@/helpers/ai')
    const { flushPromises } = await import('@vue/test-utils')
    backend.catalog.mockResolvedValue([
        {
            id: 'openai-chatgpt',
            name: 'ChatGPT',
            protocol: 'openai',
            auth_type: 'oauth',
            default_endpoint: 'https://api.openai.com/v1',
            check_model: '',
            show_model_fetcher: true,
            required_settings: [],
        },
    ])
    sharedAIState.value = {
        settings: { enabled: true },
        catalog_source: '',
        providers: [
            {
                provider_id: 'openai-chatgpt',
                custom_name: null,
                protocol: 'openai',
                enabled: true,
                endpoint: 'https://api.openai.com/v1',
                settings: {},
                models: [],
                configured_credentials: [],
                has_api_key: false,
                oauth_connected: false,
            },
        ],
    }
    backend.fetch.mockClear()
    const w = mount(AISettings)
    try {
        await flushPromises()
        const provider = w.findAll('button').find((b) => b.text() === 'ChatGPT')!
        await provider.trigger('click')
        await flushPromises()
        expect(w.find('input[type="password"]').exists()).toBe(false)
        const connect = w.findAll('button').find((b) => b.text() === 'Continue with ChatGPT')!
        await connect.trigger('click')
        await flushPromises()
        expect(backend.open).toHaveBeenCalledWith('https://auth.openai.com/authorize')
        expect(w.text()).toContain('test@example.test')
        expect(w.text()).toContain('ChatGPT plan usage has not been authorized')
        expect(backend.fetch).not.toHaveBeenCalled()
    } finally {
        w.unmount()
    }
})

it('cancels a pending native sign-in when the settings component unmounts', async () => {
    const { flushPromises } = await import('@vue/test-utils')
    backend.poll.mockResolvedValueOnce({ status: 'pending' })
    backend.cancel.mockClear()
    const wrapper = mount(AISettings)
    await flushPromises()
    await wrapper
        .findAll('button')
        .find((button) => button.text() === 'ChatGPT')!
        .trigger('click')
    await flushPromises()
    await wrapper
        .findAll('button')
        .find((button) => button.text() === 'Continue with ChatGPT')!
        .trigger('click')
    await flushPromises()
    expect(wrapper.text()).toContain('Cancel sign-in')
    wrapper.unmount()
    await flushPromises()
    expect(backend.cancel).toHaveBeenCalledWith('flow')
})
