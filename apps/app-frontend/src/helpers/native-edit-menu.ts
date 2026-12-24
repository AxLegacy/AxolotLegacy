// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

/** Suppress the WebView menu while allowing application menus outside editable fields. */
export function installNativeEditMenuBoundary() {
    function onContextMenu(event: MouseEvent) {
        event.preventDefault()
        const target = event.target instanceof Element ? event.target : null
        const editable =
            target?.closest('input, textarea, select') ||
            (target instanceof HTMLElement && target.isContentEditable)
        if (editable) event.stopPropagation()
    }
    document.addEventListener('contextmenu', onContextMenu, true)
    return () => document.removeEventListener('contextmenu', onContextMenu, true)
}
