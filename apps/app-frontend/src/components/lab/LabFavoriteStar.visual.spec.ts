// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { mount } from '@vue/test-utils'
import { expect, it, vi } from 'vitest'

import LabFavoriteStar from './LabFavoriteStar.vue'

function click(element: Element, options: MouseEventInit) {
    element.dispatchEvent(new MouseEvent('click', { bubbles: true, ...options }))
}

it('rotates a unique mask from the click direction and clears it on rapid deactivation', async () => {
    const wrappers = [false, false].map((active) =>
        mount(LabFavoriteStar, { props: { active, label: 'Favorite' }, attachTo: document.body }),
    )
    try {
        for (const [index, wrapper] of wrappers.entries()) {
            const bounds = wrapper.get('svg').element.getBoundingClientRect()
            click(wrapper.get('button').element, {
                detail: 1,
                clientX: bounds.left + bounds.width / 2 + (index ? 0 : 5),
                clientY: bounds.top + bounds.height / 2 + (index ? 5 : 0),
            })
            await wrapper.setProps({ active: true })
            expect(wrapper.get('mask path').attributes('transform')).toBe(
                `rotate(${index * 90} 12 12)`,
            )
        }
        expect(wrappers[0].get('mask').attributes('id')).not.toBe(
            wrappers[1].get('mask').attributes('id'),
        )
        click(wrappers[0].get('button').element, { detail: 1 })
        await wrappers[0].setProps({ active: false })
        expect(wrappers[0].find('mask').exists()).toBe(false)
        expect(wrappers[1].find('mask').exists()).toBe(true)
    } finally {
        wrappers.forEach((wrapper) => wrapper.unmount())
    }
})

it('skips the cut for restored favorites, keyboard clicks and reduced motion', async () => {
    const wrapper = mount(LabFavoriteStar, { props: { active: true, label: 'Favorite' } })
    try {
        expect(wrapper.find('mask').exists()).toBe(false)
        await wrapper.setProps({ active: false })
        click(wrapper.get('button').element, { detail: 0 })
        expect(wrapper.find('mask').exists()).toBe(false)
        vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true } as MediaQueryList)
        click(wrapper.get('button').element, { detail: 1 })
        expect(wrapper.find('mask').exists()).toBe(false)
        expect(wrapper.emitted('toggle')).toHaveLength(2)
    } finally {
        vi.restoreAllMocks()
        wrapper.unmount()
    }
})
