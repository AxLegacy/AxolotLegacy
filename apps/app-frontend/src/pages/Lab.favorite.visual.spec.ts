// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { mount } from '@vue/test-utils'
import { expect, it, vi } from 'vitest'
import { h, nextTick, type Slots } from 'vue'

import {
    getLabFavoriteToolIds,
    setLabFavoriteFilter,
    setLabFavoriteToolIds,
} from '@/helpers/lab-preferences'

import Lab from './Lab.vue'

vi.mock('vue-router', () => ({
    RouterLink: {
        setup:
            (_: unknown, { slots }: { slots: Slots }) =>
            () =>
                h('a', slots.default?.()),
    },
    useRouter: () => ({ push: vi.fn() }),
}))

vi.mock('@modrinth/ui', () => ({
    Button: {
        setup:
            (_: unknown, { slots }: { slots: Slots }) =>
            () =>
                h('button', slots.default?.()),
    },
    Card: {
        setup:
            (_: unknown, { slots }: { slots: Slots }) =>
            () =>
                h('article', slots.default?.()),
    },
    Combobox: { render: () => null },
    EmptyState: { render: () => null },
    StyledInput: { render: () => h('input') },
    TagItem: {
        setup:
            (_: unknown, { slots }: { slots: Slots }) =>
            () =>
                h('span', slots.default?.()),
    },
    defineMessages: (messages: unknown) => messages,
    useVIntl: () => ({
        formatMessage: (message: { defaultMessage: string }) => message.defaultMessage,
    }),
}))

it.each([false, true])(
    'saves immediately and respects reduced motion (%s) when leaving Unfavorited',
    async (reducedMotion) => {
        setLabFavoriteFilter('unfavorite')
        setLabFavoriteToolIds([])
        vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: reducedMotion } as MediaQueryList)
        let animationFrame: FrameRequestCallback | undefined
        vi.spyOn(window, 'requestAnimationFrame').mockImplementation((callback) => {
            animationFrame = callback
            return 1
        })
        const wrapper = mount(Lab, { attachTo: document.body })
        try {
            const selector = 'button[aria-pressed]'
            const count = wrapper.findAll(selector).length
            expect(count).toBeGreaterThan(0)
            wrapper
                .get(selector)
                .element.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 1 }))
            expect(getLabFavoriteToolIds()).toHaveLength(1)
            await nextTick()
            if (!reducedMotion) {
                expect(wrapper.findAll(selector)).toHaveLength(count)
                expect(wrapper.get(selector).attributes('aria-pressed')).toBe('true')
                expect(animationFrame).toBeDefined()
                animationFrame!(performance.now() + 500)
                await nextTick()
            } else {
                expect(animationFrame).toBeUndefined()
            }
            expect(wrapper.findAll(selector)).toHaveLength(count - 1)
        } finally {
            wrapper.unmount()
            vi.restoreAllMocks()
            setLabFavoriteFilter('all')
            setLabFavoriteToolIds([])
        }
    },
)
