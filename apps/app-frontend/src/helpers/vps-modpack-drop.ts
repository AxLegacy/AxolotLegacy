// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import type { ClassificationResult } from '@modrinth/ui'

import { classifyDroppedItem } from '@/helpers/drop'

const pending = new Map<string, Promise<ClassificationResult | null>>()

export function classifyRemoteModpack(path: string): Promise<ClassificationResult | null> {
    if (!/\.(mrpack|zip)$/i.test(path)) return Promise.resolve(null)
    const existing = pending.get(path)
    if (existing) return existing
    const result = classifyDroppedItem(path)
        .then((classification) => {
            if (classification.item_type === 'modpack') return classification
            if (classification.item_type === 'multiple') {
                const choices = classification.choices?.filter(
                    (choice) => choice.itemType === 'modpack',
                )
                if (choices?.length) return { ...classification, choices }
            }
            if (/\.mrpack$/i.test(path)) {
                return {
                    item_type: 'unknown' as const,
                    file_path: path,
                    reason: classification.reason,
                }
            }
            return null
        })
        .finally(() => pending.delete(path))
    pending.set(path, result)
    return result
}

export async function containsRemoteModpack(paths: readonly string[]): Promise<boolean> {
    for (const path of paths) {
        if (await classifyRemoteModpack(path)) return true
    }
    return false
}
