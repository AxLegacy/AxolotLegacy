// SPDX-FileCopyrightText: 2026 AxLegacy Community
// SPDX-License-Identifier: GPL-3.0-only

import { I18N_INJECTION_KEY } from '@modrinth/ui'
import { flushPromises, mount } from '@vue/test-utils'
import IntlMessageFormat from 'intl-messageformat'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type {
    LegacyMigrationInspection,
    LegacyMigrationReport,
    LegacyMigrationRequest,
    LegacySourceDetection,
} from '@/helpers/legacy-migration'
import en from '@/locales/en-US/index.json'

import LegacyAxolotlMigrationCard from './LegacyAxolotlMigrationCard.vue'

const mocks = vi.hoisted(() => ({
    detection: {
        pendingFromInstaller: '/old/upstream-axolotl',
        autoDetectedPath: '/old/upstream-axolotl',
        recommendedPath: '/old/upstream-axolotl',
        autoExpand: true,
    } as LegacySourceDetection,
    inspection: null as LegacyMigrationInspection | null,
    lastRunRequest: null as LegacyMigrationRequest | null,
    report: {
        sourceDir: '/old/upstream-axolotl',
        outcomes: [
            {
                domain: 'appearance',
                status: 'succeeded',
                importedCount: 3,
                skippedCount: 0,
                warnings: [],
                error: null,
            },
            {
                domain: 'ai_providers',
                status: 'succeeded',
                importedCount: 1,
                skippedCount: 0,
                warnings: [],
                error: null,
            },
        ],
        convertedAiProviders: [
            {
                sourceProviderId: 'openrouter',
                targetProviderId: 'custom:11111111-1111-4111-8111-111111111111',
                customName: 'OpenRouter',
                endpoint: 'https://openrouter.ai/api/v1',
                needsEndpoint: false,
                apiKeyMigrated: true,
                translationRebound: true,
            },
        ],
        followUpNotices: [],
    } as LegacyMigrationReport,
    invoke: vi.fn(),
}))

vi.mock('@tauri-apps/api/core', async (importOriginal) => ({
    ...(await importOriginal<object>()),
    invoke: mocks.invoke,
}))
vi.mock('@tauri-apps/api/event', async (importOriginal) => ({
    ...(await importOriginal<object>()),
    listen: async () => () => {},
}))
vi.mock('@tauri-apps/plugin-dialog', async (importOriginal) => ({
    ...(await importOriginal<object>()),
    open: async () => null,
}))

function createInspection(
    overrides: Partial<LegacyMigrationInspection> = {},
): LegacyMigrationInspection {
    return {
        settingsDir: '/old/upstream-axolotl',
        contentDir: '/old/upstream-axolotl',
        format: 'document_store',
        domains: [
            {
                domain: 'core_settings',
                available: true,
                itemCount: 4,
                estimatedBytes: 0,
                defaultSelected: true,
                detailCounts: { keys: 4 },
            },
            {
                domain: 'appearance',
                available: true,
                itemCount: 3,
                estimatedBytes: 1024,
                defaultSelected: true,
                detailCounts: { keys: 3 },
            },
            {
                domain: 'ai_providers',
                available: true,
                itemCount: 1,
                estimatedBytes: 0,
                defaultSelected: true,
                detailCounts: { providers: 1 },
            },
            {
                domain: 'instances',
                available: true,
                itemCount: 2,
                estimatedBytes: 500_000_000,
                defaultSelected: true,
                detailCounts: { instances: 2 },
            },
        ],
        appearanceTone: {
            isUpstreamDefaultTone: true,
            sourceAccentColor: 'pink',
            activeThemePackId: null,
            customBackgroundExists: false,
        },
        aiProviders: [
            {
                sourceProviderId: 'openrouter',
                displayName: 'OpenRouter',
                action: 'convert_to_custom',
                resolvedProtocol: 'openai',
                resolvedEndpoint: 'https://openrouter.ai/api/v1',
                expectsApiKey: true,
                modelCount: 2,
                enabledInSource: true,
            },
        ],
        dangerZoneKeys: [{ key: 'hooks', preview: '{"pre_launch":"echo hi"}' }],
        estimatedCopyBytes: 500_001_024,
        targetAvailableBytes: 2_000_000_000,
        targetConfigDir: '/new/io.github.axlegacy.launcher',
        sourceProcessRunning: false,
        warnings: [],
        ...overrides,
    }
}

function mountCard(props: { mode?: 'oobe' | 'settings'; isMacOs?: boolean } = {}) {
    const messages = en as Record<string, { message: string }>
    return mount(LegacyAxolotlMigrationCard, {
        props,
        global: {
            directives: {
                tooltip: {},
            },
            provide: {
                [I18N_INJECTION_KEY as symbol]: {
                    locale: { value: 'en-US' },
                    t: (id: string, values?: Record<string, unknown>) => {
                        const raw = messages[id]?.message ?? id
                        return new IntlMessageFormat(raw, 'en-US').format(values ?? {}) as string
                    },
                },
            },
        },
    })
}

describe('LegacyAxolotlMigrationCard', () => {
    beforeEach(() => {
        mocks.lastRunRequest = null
        mocks.inspection = createInspection()
        mocks.invoke.mockReset()
        mocks.invoke.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
            switch (command) {
                case 'plugin:legacy-migration|legacy_migration_detect_source':
                    return mocks.detection
                case 'plugin:legacy-migration|legacy_migration_inspect':
                    return mocks.inspection
                case 'plugin:legacy-migration|legacy_migration_run':
                    mocks.lastRunRequest = args?.request as LegacyMigrationRequest
                    return mocks.report
                case 'plugin:legacy-migration|legacy_migration_dismiss_pending':
                    return undefined
                default:
                    return undefined
            }
        })
    })

    it('auto-expands from installer handoff, shows default tone prompt, macOS keychain hint, and runs migration', async () => {
        const wrapper = mountCard({ mode: 'oobe', isMacOs: true })
        await flushPromises()

        expect(wrapper.find('[data-testid="legacy-tone-choice"]').exists()).toBe(true)
        expect(wrapper.find('[data-testid="legacy-ai-preview"]').text()).toContain('OpenRouter')
        expect(wrapper.find('[data-testid="legacy-macos-keychain-hint"]').exists()).toBe(true)
        expect(wrapper.find('[data-testid="legacy-danger-zone"]').text()).toContain('hooks')

        const startBtn = wrapper.find('[data-testid="legacy-start-migration"]')
        expect(startBtn.attributes('disabled')).toBeUndefined()
        await startBtn.trigger('click')
        await flushPromises()

        expect(mocks.lastRunRequest).toMatchObject({
            sourceDir: '/old/upstream-axolotl',
            accentToneChoice: 'use_legacy_default',
            includeDangerZoneSettings: false,
        })
        expect(wrapper.find('[data-testid="legacy-migration-report"]').text()).toContain(
            'OpenRouter',
        )
    })

    it('blocks migration when target disk has less than 1.1x required free space and warns if upstream is running', async () => {
        mocks.inspection = createInspection({
            targetAvailableBytes: 510_000_000, // < 500_001_024 * 1.1 = 550_001_127
            sourceProcessRunning: true,
        })

        const wrapper = mountCard({ mode: 'oobe', isMacOs: false })
        await flushPromises()

        expect(wrapper.find('[data-testid="legacy-process-running-warning"]').exists()).toBe(true)
        expect(wrapper.find('[data-testid="legacy-macos-keychain-hint"]').exists()).toBe(false)
        expect(
            wrapper.find('[data-testid="legacy-start-migration"]').attributes('disabled'),
        ).toBeDefined()
    })
})
