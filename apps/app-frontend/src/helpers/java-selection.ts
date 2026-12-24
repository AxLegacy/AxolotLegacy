// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { approve_java_selection, get_java_selection_info } from './jre'

/** Selection commits share one confirmation; discovery and preview never approve a device. */
export async function confirmJavaSelection<T extends { path?: string }>(
    runtime: T,
    confirm: (path: string) => Promise<boolean>,
): Promise<T | null> {
    if (!runtime.path?.trim()) return runtime
    const selection = await get_java_selection_info(runtime.path)
    if (!selection.requires_confirmation) return selection.runtime
    const accepted = await confirm(selection.runtime.path)
    if (!accepted) return null
    return await approve_java_selection(selection.runtime.path, selection.storage.volume_id)
}
