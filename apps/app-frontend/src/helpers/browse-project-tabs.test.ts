// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { expect, it } from 'vitest'

import {
    createBrowseProjectTabs,
    getBrowseProjectTabOptions,
    supportsDataPacks,
} from './browse-project-tabs.ts'

const labels = {
    modpacks: 'Modpacks',
    mods: 'Mods',
    resourcepacks: 'Resource Packs',
    datapacks: 'Data Packs',
    maps: 'Maps',
    shaders: 'Shaders',
    schematics: 'Schematics',
    servers: 'Servers',
    favorites: 'Favorites',
}

it('browse project tabs keep favorites after servers and preserve the route context', () => {
    const tabs = createBrowseProjectTabs(labels, '?i=instance-id')

    expect(tabs.map((tab) => tab.label)).toEqual([
        'Modpacks',
        'Mods',
        'Resource Packs',
        'Data Packs',
        'Maps',
        'Shaders',
        'Schematics',
        'Servers',
        'Favorites',
    ])
    expect(tabs.at(-1)?.href).toBe('/browse/favorites?i=instance-id')
})

it('browse project tabs preserve content-context visibility while keeping favorites available', () => {
    const tabs = createBrowseProjectTabs(labels, '', {
        modpacks: false,
        mods: false,
        datapacks: false,
        servers: false,
    })

    expect(tabs.find((tab) => tab.label === 'Modpacks')?.shown).toBe(false)
    expect(tabs.find((tab) => tab.label === 'Mods')?.shown).toBe(false)
    expect(tabs.find((tab) => tab.label === 'Data Packs')?.shown).toBe(false)
    expect(tabs.find((tab) => tab.label === 'Servers')?.shown).toBe(false)
    expect(tabs.find((tab) => tab.label === 'Favorites')?.shown).toBe(true)
})

it('browse project tab visibility follows the selected instance capabilities', () => {
    expect(supportsDataPacks('1.12.2')).toBe(false)
    expect(supportsDataPacks('1.13')).toBe(true)

    expect(
        getBrowseProjectTabOptions({
            instance: { game_version: '1.12.2', loader: 'vanilla' },
            hasInstanceContext: true,
        }),
    ).toEqual({ modpacks: false, mods: false, datapacks: false, servers: false, schematics: true })
    expect(
        getBrowseProjectTabOptions({
            instance: { game_version: '1.20.1', loader: 'fabric' },
            hasInstanceContext: true,
            isServerInstance: true,
        }),
    ).toEqual({ modpacks: false, mods: true, datapacks: false, servers: false, schematics: false })
})

it.each(['26.1', '26.1.2', '26.1-pre-1', '26.1-rc-2', '26.2-snapshot-1'])(
    'recognizes data pack support in year-based Minecraft version %s',
    (version) => {
        expect(supportsDataPacks(version)).toBe(true)
    },
)

it('vps server browse mode keeps only mods, datapacks, and worlds', () => {
    const options = getBrowseProjectTabOptions({ isVpsServer: true, vpsServerSupportsMods: true })
    const tabs = createBrowseProjectTabs(labels, '?vps=inst-1', options)
    const visible = tabs.filter((tab) => tab.shown !== false)

    expect(visible.map((tab) => tab.label)).toEqual(['Mods', 'Data Packs', 'Maps'])
    expect(visible.map((tab) => tab.href)).toEqual([
        '/browse/mod?vps=inst-1',
        '/browse/datapack?vps=inst-1',
        '/browse/world?vps=inst-1',
    ])
})

it('vps vanilla server browse mode hides mods and keeps only datapacks and worlds', () => {
    const options = getBrowseProjectTabOptions({ isVpsServer: true, vpsServerSupportsMods: false })
    const tabs = createBrowseProjectTabs(labels, '?vps=inst-vanilla', options)
    const visible = tabs.filter((tab) => tab.shown !== false)

    expect(visible.map((tab) => tab.label)).toEqual(['Data Packs', 'Maps'])
    expect(visible.map((tab) => tab.href)).toEqual([
        '/browse/datapack?vps=inst-vanilla',
        '/browse/world?vps=inst-vanilla',
    ])
})
