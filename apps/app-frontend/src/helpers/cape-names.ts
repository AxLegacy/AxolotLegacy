// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { defineMessages, type MessageDescriptor } from '@modrinth/ui'

export const capeNameMessages = defineMessages({
    fallback: {
        id: 'app.skins.cape.fallback',
        defaultMessage: 'Cape',
    },
    migrator: {
        id: 'app.skins.cape.migrator',
        defaultMessage: 'Migrator',
    },
    vanilla: {
        id: 'app.skins.cape.vanilla',
        defaultMessage: 'Vanilla',
    },
    cherryBlossom: {
        id: 'app.skins.cape.cherry-blossom',
        defaultMessage: 'Cherry Blossom',
    },
    fifteenthAnniversary: {
        id: 'app.skins.cape.15th-anniversary',
        defaultMessage: '15th Anniversary',
    },
    purpleHeart: {
        id: 'app.skins.cape.purple-heart',
        defaultMessage: 'Purple Heart',
    },
    followers: {
        id: 'app.skins.cape.followers',
        defaultMessage: "Follower's",
    },
    minecraftExperience: {
        id: 'app.skins.cape.minecraft-experience',
        defaultMessage: 'Minecraft Experience',
    },
    mojangOffice: {
        id: 'app.skins.cape.mojang-office',
        defaultMessage: 'Mojang Office',
    },
    home: {
        id: 'app.skins.cape.home',
        defaultMessage: 'Home',
    },
    menace: {
        id: 'app.skins.cape.menace',
        defaultMessage: 'Menace',
    },
    yearn: {
        id: 'app.skins.cape.yearn',
        defaultMessage: 'Yearn',
    },
    common: {
        id: 'app.skins.cape.common',
        defaultMessage: 'Common',
    },
    pan: {
        id: 'app.skins.cape.pan',
        defaultMessage: 'Pan',
    },
    founders: {
        id: 'app.skins.cape.founders',
        defaultMessage: "Founder's",
    },
    copper: {
        id: 'app.skins.cape.copper',
        defaultMessage: 'Copper',
    },
    zombieHorse: {
        id: 'app.skins.cape.zombie-horse',
        defaultMessage: 'Zombie Horse',
    },
    builder: {
        id: 'app.skins.cape.builder',
        defaultMessage: 'Builder',
    },
    crafter: {
        id: 'app.skins.cape.crafter',
        defaultMessage: 'Crafter',
    },
    moonlightTrail: {
        id: 'app.skins.cape.moonlight-trail',
        defaultMessage: 'Moonlight Trail',
    },
    snowGolem: {
        id: 'app.skins.cape.snow-golem',
        defaultMessage: 'Snow Golem',
    },
    frostyFoxes: {
        id: 'app.skins.cape.frosty-foxes',
        defaultMessage: 'Frosty Foxes',
    },
    arcticAllays: {
        id: 'app.skins.cape.arctic-allays',
        defaultMessage: 'Arctic Allays',
    },
    frozenFrostbites: {
        id: 'app.skins.cape.frozen-frostbites',
        defaultMessage: 'Frozen Frostbites',
    },
    minecon2011: {
        id: 'app.skins.cape.minecon-2011',
        defaultMessage: 'MINECON 2011',
    },
    minecon2012: {
        id: 'app.skins.cape.minecon-2012',
        defaultMessage: 'MINECON 2012',
    },
    minecon2013: {
        id: 'app.skins.cape.minecon-2013',
        defaultMessage: 'MINECON 2013',
    },
    minecon2015: {
        id: 'app.skins.cape.minecon-2015',
        defaultMessage: 'MINECON 2015',
    },
    minecon2016: {
        id: 'app.skins.cape.minecon-2016',
        defaultMessage: 'MINECON 2016',
    },
    realmsMapmaker: {
        id: 'app.skins.cape.realms-mapmaker',
        defaultMessage: 'Realms Mapmaker',
    },
    mojangClassic: {
        id: 'app.skins.cape.mojang-classic',
        defaultMessage: 'Mojang (Classic)',
    },
    mojang: {
        id: 'app.skins.cape.mojang',
        defaultMessage: 'Mojang',
    },
    mojangStudios: {
        id: 'app.skins.cape.mojang-studios',
        defaultMessage: 'Mojang Studios',
    },
    translator: {
        id: 'app.skins.cape.translator',
        defaultMessage: 'Translator',
    },
    translatorChinese: {
        id: 'app.skins.cape.translator-chinese',
        defaultMessage: 'Translator (Chinese)',
    },
    translatorJapanese: {
        id: 'app.skins.cape.translator-japanese',
        defaultMessage: 'Translator (Japanese)',
    },
    mojiraModerator: {
        id: 'app.skins.cape.mojira-moderator',
        defaultMessage: 'Mojira Moderator',
    },
    cobalt: {
        id: 'app.skins.cape.cobalt',
        defaultMessage: 'Cobalt',
    },
    scrollsChampion: {
        id: 'app.skins.cape.scrolls-champion',
        defaultMessage: 'Scrolls Champion',
    },
    millionthCustomer: {
        id: 'app.skins.cape.millionth-customer',
        defaultMessage: 'Millionth Customer',
    },
    birthday: {
        id: 'app.skins.cape.birthday',
        defaultMessage: 'Birthday',
    },
    prismarine: {
        id: 'app.skins.cape.prismarine',
        defaultMessage: 'Prismarine',
    },
    turtle: {
        id: 'app.skins.cape.turtle',
        defaultMessage: 'Turtle',
    },
    valentine: {
        id: 'app.skins.cape.valentine',
        defaultMessage: 'Valentine',
    },
    newYear2011: {
        id: 'app.skins.cape.new-year-2011',
        defaultMessage: 'New Year 2011',
    },
    xmas2010: {
        id: 'app.skins.cape.xmas-2010',
        defaultMessage: 'XMas 2010',
    },
    bacon: {
        id: 'app.skins.cape.bacon',
        defaultMessage: 'Bacon',
    },
    oxeye: {
        id: 'app.skins.cape.oxeye',
        defaultMessage: 'Oxeye',
    },
})

const CAPE_ALIAS_LOOKUP: Record<string, MessageDescriptor> = {
    migrator: capeNameMessages.migrator,
    vanilla: capeNameMessages.vanilla,
    'cherry blossom': capeNameMessages.cherryBlossom,
    '15th anniversary': capeNameMessages.fifteenthAnniversary,
    'purple heart': capeNameMessages.purpleHeart,
    "follower's": capeNameMessages.followers,
    followers: capeNameMessages.followers,
    follower: capeNameMessages.followers,
    'minecraft experience': capeNameMessages.minecraftExperience,
    'mc experience': capeNameMessages.minecraftExperience,
    'mojang office': capeNameMessages.mojangOffice,
    home: capeNameMessages.home,
    menace: capeNameMessages.menace,
    yearn: capeNameMessages.yearn,
    common: capeNameMessages.common,
    pan: capeNameMessages.pan,
    pancape: capeNameMessages.pan,
    "founder's": capeNameMessages.founders,
    founders: capeNameMessages.founders,
    founder: capeNameMessages.founders,
    copper: capeNameMessages.copper,
    'zombie horse': capeNameMessages.zombieHorse,
    builder: capeNameMessages.builder,
    crafter: capeNameMessages.crafter,
    'moonlight trail': capeNameMessages.moonlightTrail,
    'snow golem': capeNameMessages.snowGolem,
    'frosty foxes': capeNameMessages.frostyFoxes,
    'arctic allays': capeNameMessages.arcticAllays,
    'frozen frostbites': capeNameMessages.frozenFrostbites,
    'minecon 2011': capeNameMessages.minecon2011,
    'minecon 2012': capeNameMessages.minecon2012,
    'minecon 2013': capeNameMessages.minecon2013,
    'minecon 2015': capeNameMessages.minecon2015,
    'minecon 2016': capeNameMessages.minecon2016,
    'realms mapmaker': capeNameMessages.realmsMapmaker,
    'mojang (classic)': capeNameMessages.mojangClassic,
    'mojang classic': capeNameMessages.mojangClassic,
    mojang: capeNameMessages.mojang,
    'mojang studios': capeNameMessages.mojangStudios,
    translator: capeNameMessages.translator,
    'crowdin translator': capeNameMessages.translator,
    'translator (chinese)': capeNameMessages.translatorChinese,
    'translator (japanese)': capeNameMessages.translatorJapanese,
    'mojira moderator': capeNameMessages.mojiraModerator,
    cobalt: capeNameMessages.cobalt,
    'scrolls champion': capeNameMessages.scrollsChampion,
    scrolls: capeNameMessages.scrollsChampion,
    'millionth customer': capeNameMessages.millionthCustomer,
    '1 millionth customer': capeNameMessages.millionthCustomer,
    birthday: capeNameMessages.birthday,
    prismarine: capeNameMessages.prismarine,
    turtle: capeNameMessages.turtle,
    valentine: capeNameMessages.valentine,
    'new year 2011': capeNameMessages.newYear2011,
    'new years 2011': capeNameMessages.newYear2011,
    'xmas 2010': capeNameMessages.xmas2010,
    'christmas 2010': capeNameMessages.xmas2010,
    bacon: capeNameMessages.bacon,
    oxeye: capeNameMessages.oxeye,
}

function normalizeCapeAlias(alias: string): string {
    return alias
        .trim()
        .replace(/[\u2018\u2019`]/g, "'")
        .replace(/\s+/g, ' ')
        .toLowerCase()
        .replace(/\s+cape$/, '')
}

export function getCapeNameMessage(alias: string | null | undefined): MessageDescriptor | null {
    if (!alias) return null
    const normalized = normalizeCapeAlias(alias)
    if (!normalized) return null
    return CAPE_ALIAS_LOOKUP[normalized] ?? null
}

export function localizeCapeName(
    alias: string | null | undefined,
    formatMessage: (descriptor: MessageDescriptor) => string,
    fallback?: string,
): string {
    const descriptor = getCapeNameMessage(alias)
    if (descriptor) {
        return formatMessage(descriptor)
    }
    const trimmed = alias?.trim()
    if (trimmed) {
        return trimmed
    }
    return fallback ?? formatMessage(capeNameMessages.fallback)
}
