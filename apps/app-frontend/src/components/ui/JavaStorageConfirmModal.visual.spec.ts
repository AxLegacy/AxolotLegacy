// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { provideI18n } from '@modrinth/ui'
import { mount } from '@vue/test-utils'
import { expect, it } from 'vitest'
import { defineComponent, h, ref } from 'vue'

import JavaStorageConfirmModal from './JavaStorageConfirmModal.vue'

it('confirms the displayed Java path inside the app and returns focus after cancellation', async () => {
    const modal = ref<InstanceType<typeof JavaStorageConfirmModal>>()
    const wrapper = mount(
        defineComponent({
            setup() {
                provideI18n({ locale: ref('en-US'), t: (key) => key, setLocale: () => {} })
                return () => [
                    h('button', { type: 'button' }, 'Choose Java'),
                    h(JavaStorageConfirmModal, { ref: modal }),
                ]
            },
        }),
        { attachTo: document.body, global: { directives: { tooltip: {} } } },
    )
    const trigger = wrapper.get('button').element as HTMLButtonElement
    const path = 'E:/portable/jdk/bin/javaw.exe'
    const findButton = (label: string) =>
        Array.from(document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button')).find(
            (button) => button.textContent?.trim() === label,
        )

    try {
        trigger.focus()
        const denied = modal.value!.confirm(path)
        await expect
            .poll(() => document.querySelector('[role="dialog"]')?.textContent)
            .toContain(path)
        await expect.poll(() => findButton('Cancel')).toBeDefined()
        findButton('Cancel')!.click()
        await expect(denied).resolves.toBe(false)
        expect(document.activeElement).toBe(trigger)
        await expect.poll(() => document.querySelector('[role="dialog"]')).toBeNull()

        const accepted = modal.value!.confirm(path)
        await expect.poll(() => findButton('Use this Java')).toBeDefined()
        findButton('Use this Java')!.click()
        await expect(accepted).resolves.toBe(true)
    } finally {
        wrapper.unmount()
    }
})
