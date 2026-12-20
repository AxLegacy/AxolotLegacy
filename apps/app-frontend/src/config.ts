// SPDX-FileCopyrightText: Rinth, Inc. and Modrinth contributors
// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

const trimTrailingSlash = (url: string) => url.replace(/\/$/, '')

export const AxolotlBrandConfig = Object.freeze({
    productName: 'Axolotl Legacy',
    shortProductName: 'Axolotl Legacy',
    website: 'https://github.com/AxLegacy/AxolotLegacy',
    repositoryUrl: 'https://github.com/AxLegacy/AxolotLegacy',
    privacyPolicyUrl: '',
    supportUrl: 'https://github.com/AxLegacy/AxolotLegacy/issues',
    discordInviteUrl: '',
    qqGroupNumber: '',
    qqChannelUrl: '',
    sponsorUrl: '',
    bundleIdentifier: 'io.github.axlegacy.launcher',
    deepLinkScheme: 'axlegacy',
    userAgent: (version: string, os: string) => `AxLegacy/${version} (${os})`,
})

const siteUrl = trimTrailingSlash(import.meta.env.MODRINTH_URL || 'https://modrinth.com')
const officialLabrinthBaseUrl = trimTrailingSlash(
    import.meta.env.MODRINTH_API_BASE_URL || 'https://api.modrinth.com',
)

// The Modrinth API always uses the official source; Modrinth download mirror
// routing is handled by the Rust download layer.
export function getOfficialLabrinthBaseUrl() {
    return officialLabrinthBaseUrl
}

export function getLabrinthBaseUrl() {
    return officialLabrinthBaseUrl
}

export const config = {
    siteUrl,
    labrinthBaseUrl: getLabrinthBaseUrl,
}
