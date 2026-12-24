// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import type { MessageDescriptor } from '@modrinth/ui'
import { describe, expect, it } from 'vitest'

import { capeNameMessages, getCapeNameMessage, localizeCapeName } from './cape-names.ts'

describe('cape-names localization helper', () => {
    const fakeFormat = (descriptor: MessageDescriptor) => `localized:${descriptor.id}`

    it('maps standard Mojang cape aliases regardless of case, spacing, or Cape suffix', () => {
        expect(getCapeNameMessage('Migrator')).toBe(capeNameMessages.migrator)
        expect(getCapeNameMessage('  migrator cape ')).toBe(capeNameMessages.migrator)
        expect(getCapeNameMessage('MINECON 2016')).toBe(capeNameMessages.minecon2016)
        expect(getCapeNameMessage('MineCon 2011')).toBe(capeNameMessages.minecon2011)
        expect(getCapeNameMessage('Follower’s')).toBe(capeNameMessages.followers)
        expect(getCapeNameMessage('Followers')).toBe(capeNameMessages.followers)
        expect(getCapeNameMessage('MC Experience')).toBe(capeNameMessages.minecraftExperience)
        expect(getCapeNameMessage('Minecraft Experience Cape')).toBe(
            capeNameMessages.minecraftExperience,
        )
        expect(getCapeNameMessage('Pancape')).toBe(capeNameMessages.pan)
        expect(getCapeNameMessage('Mojang   Office')).toBe(capeNameMessages.mojangOffice)
        expect(getCapeNameMessage('Zombie Horse')).toBe(capeNameMessages.zombieHorse)
    })

    it('returns the formatted localized name for known capes', () => {
        expect(localizeCapeName('Cherry Blossom', fakeFormat)).toBe(
            'localized:app.skins.cape.cherry-blossom',
        )
        expect(localizeCapeName('15th Anniversary', fakeFormat)).toBe(
            'localized:app.skins.cape.15th-anniversary',
        )
    })

    it('passes through unknown or custom cape names unchanged', () => {
        expect(localizeCapeName('Custom Server Cape', fakeFormat)).toBe('Custom Server Cape')
    })

    it('falls back to localized fallback when alias is empty or missing', () => {
        expect(localizeCapeName('', fakeFormat)).toBe('localized:app.skins.cape.fallback')
        expect(localizeCapeName('   ', fakeFormat)).toBe('localized:app.skins.cape.fallback')
        expect(localizeCapeName(undefined, fakeFormat, 'Fallback')).toBe('Fallback')
    })
})
