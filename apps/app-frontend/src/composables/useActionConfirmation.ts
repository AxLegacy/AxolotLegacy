// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import type { ConfirmModal } from '@modrinth/ui'
import { onScopeDispose, ref } from 'vue'

export function useActionConfirmation() {
    const modal = ref<InstanceType<typeof ConfirmModal>>()
    let pending: ((accepted: boolean) => void) | undefined

    function ask(prepare?: () => void): Promise<boolean> {
        const dialog = modal.value
        if (!dialog || pending) return Promise.resolve(false)
        prepare?.()
        return new Promise((resolve) => {
            pending = resolve
            dialog.show()
        })
    }

    function proceed() {
        const resolve = pending
        pending = undefined
        resolve?.(true)
    }

    function onHide() {
        const closing = pending
        // ConfirmModal closes before emitting proceed. Give its event priority.
        queueMicrotask(() => {
            if (pending === closing) {
                pending = undefined
                closing?.(false)
            }
        })
    }

    onScopeDispose(() => {
        pending?.(false)
        pending = undefined
    })

    return { modal, ask, onHide, proceed }
}
