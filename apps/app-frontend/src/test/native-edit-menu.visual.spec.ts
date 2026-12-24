// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { afterEach, expect, it, vi } from 'vitest'

import { installNativeEditMenuBoundary } from '@/helpers/native-edit-menu'

const cleanup: (() => void)[] = []
afterEach(() =>
    cleanup
        .splice(0)
        .reverse()
        .forEach((fn) => fn()),
)

it('blocks native menus in editable fields and preserves application menus', () => {
    const host = document.createElement('div')
    host.innerHTML =
        '<input type="search"><input type="text"><textarea></textarea><div contenteditable="true"><span>Editable</span></div><button>Object</button>'
    document.body.append(host)
    cleanup.push(() => host.remove())
    const businessMenu = vi.fn((event: Event) => event.preventDefault())
    host.addEventListener('contextmenu', businessMenu)
    const stop = installNativeEditMenuBoundary()
    cleanup.push(stop)
    for (const field of host.querySelectorAll('input,textarea,[contenteditable] span')) {
        const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true })
        field.dispatchEvent(event)
        expect(event.defaultPrevented).toBe(true)
    }
    expect(businessMenu).not.toHaveBeenCalled()
    const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true })
    host.querySelector('button')!.dispatchEvent(event)
    expect(businessMenu).toHaveBeenCalledOnce()
    expect(event.defaultPrevented).toBe(true)
    stop()
    host.querySelector('input')!.dispatchEvent(
        new MouseEvent('contextmenu', { bubbles: true, cancelable: true }),
    )
    expect(businessMenu).toHaveBeenCalledTimes(2)
})

it('blocks the native menu when page text is selected', () => {
    const label = document.createElement('p')
    label.textContent = 'Selectable text'
    document.body.append(label)
    cleanup.push(() => {
        window.getSelection()?.removeAllRanges()
        label.remove()
    })
    const stop = installNativeEditMenuBoundary()
    cleanup.push(stop)
    const range = document.createRange()
    range.selectNodeContents(label)
    window.getSelection()!.addRange(range)
    const selected = new MouseEvent('contextmenu', { bubbles: true, cancelable: true })
    label.dispatchEvent(selected)
    expect(selected.defaultPrevented).toBe(true)
    window.getSelection()!.removeAllRanges()
    const page = new MouseEvent('contextmenu', { bubbles: true, cancelable: true })
    label.dispatchEvent(page)
    expect(page.defaultPrevented).toBe(true)
    stop()
    const afterCleanup = new MouseEvent('contextmenu', { bubbles: true, cancelable: true })
    label.dispatchEvent(afterCleanup)
    expect(afterCleanup.defaultPrevented).toBe(false)
})
