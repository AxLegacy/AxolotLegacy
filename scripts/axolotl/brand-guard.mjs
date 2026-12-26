// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { readFile, readdir } from 'node:fs/promises'
import path from 'node:path'

const roots = ['apps/app', 'apps/app-frontend', 'packages/app-lib', 'nix']
const ignoredNames = new Set(['LICENSE', 'COPYING.md'])
const ignoredDirectories = new Set([
    'dist',
    'build',
    'gen',
    'node_modules',
    'target',
    '.gradle',
    '.sqlx',
    'bin',
])
const forbiddenPatterns = [
    ['official product name', /Modrinth App/g],
    ['official API identity', /modrinth\/theseus/gi],
    ['official support identity', /support@modrinth\.com/gi],
    ['official deep link', /modrinth:\/\//gi],
    [
        'official telemetry',
        /phc_9Iqi6lFs9sr5BSqh9RRNRSJ0mATS9PSgirDiX3iOYJ|posthog\.modrinth\.com|ingest\.us\.sentry\.io/gi,
    ],
    ['advertising bridge', /plugin:ads|api::ads|Aditude/gi],
    ['official update feed', /launcher-files\.modrinth\.com\/updates\.json/gi],
    ['official signing service', /DIGICERT_ONE_SIGNER_CREDENTIALS/gi],
    ['upstream Axolotl telemetry endpoint', /telemetry\.axlmc\.org/gi],
    [
        'upstream Axolotl admin endpoint',
        /admin\.axlmc\.org/gi,
        (file) => file.startsWith('apps/app-frontend/demo/'),
    ],
    ['upstream Axolotl update endpoint', /\b(?:update|dist)\.axlmc\.org|saas\.sin\.fan/gi],
    ['upstream Axolotl Cachix cache', /axlmc\.cachix\.org/gi],
    ['upstream Axolotl deep link', /axolotl:\/\//gi],
    [
        'upstream Axolotl installer registry key',
        /Software\\\\ghs\\\\/gi,
        (file) => file === 'packages/app-lib/src/api/legacy_migration/detect.rs',
    ],
    [
        'upstream Axolotl data directory',
        /red\.ghs\.axolotl/gi,
        (file) =>
            file === 'packages/app-lib/src/api/pack/import/mod.rs' ||
            file === 'packages/app-lib/src/api/legacy_migration/detect.rs',
    ],
    ['upstream Axolotl Discord RPC app ID', /1533353147349864458/g],
]

async function* files(directory) {
    let entries
    try {
        entries = await readdir(directory, { withFileTypes: true })
    } catch (error) {
        if (error?.code === 'ENOENT') return
        throw error
    }
    for (const entry of entries) {
        if (ignoredDirectories.has(entry.name)) continue
        const entryPath = path.join(directory, entry.name)
        if (entry.isDirectory()) yield* files(entryPath)
        else if (!ignoredNames.has(entry.name)) yield entryPath
    }
}

const failures = []
for (const root of roots) {
    for await (const file of files(root)) {
        let contents
        try {
            contents = await readFile(file, 'utf8')
        } catch {
            continue
        }

        const normalizedFile = file.replaceAll('\\', '/')
        for (const [label, pattern, isAllowed] of forbiddenPatterns) {
            if (isAllowed?.(normalizedFile)) continue
            pattern.lastIndex = 0
            if (pattern.test(contents)) failures.push(`${normalizedFile}: ${label}`)
        }
    }
}

const tauriConfig = JSON.parse(await readFile('apps/app/tauri.conf.json', 'utf8'))
const frontendConfig = await readFile('apps/app-frontend/src/config.ts', 'utf8')
const shellMain = await readFile('apps/app/src/main.rs', 'utf8')
const shellBuild = await readFile('apps/app/build.rs', 'utf8')
const pluginCapabilities = JSON.parse(await readFile('apps/app/capabilities/plugins.json', 'utf8'))
const requiredInvariants = [
    ['product name', tauriConfig.productName === 'Axolotl Legacy'],
    [
        'window title',
        Array.isArray(tauriConfig.app?.windows) &&
            tauriConfig.app.windows.length > 0 &&
            tauriConfig.app.windows.every((window) => window.title === 'Axolotl Legacy'),
    ],
    ['frontend product name', frontendConfig.includes("productName: 'Axolotl Legacy'")],
    ['bundle identifier', tauriConfig.identifier === 'io.github.axlegacy.launcher'],
    ['bundle publisher', tauriConfig.bundle?.publisher === 'AxLegacy'],
    [
        'deep-link scheme',
        tauriConfig.plugins?.['deep-link']?.desktop?.schemes?.includes('axlegacy') === true,
    ],
    ['User-Agent format', frontendConfig.includes('AxLegacy/${version} (${os})')],
    [
        'private Modrinth login removed',
        !shellMain.includes('api::mr_auth::init') &&
            !shellBuild.includes('"mr-auth"') &&
            !pluginCapabilities.permissions.some((permission) => {
                const identifier =
                    typeof permission === 'string' ? permission : permission?.identifier
                return typeof identifier === 'string' && identifier.startsWith('mr-auth:')
            }),
    ],
    // The brand config no longer declares a telemetry capability object: the
    // flag had no reader. A build that names no flag is the disabled one, and
    // turning it on is what a fork must not do.
    ['GHS telemetry disabled', !/ghsTelemetry\s*:\s*true/.test(frontendConfig)],
]
for (const [label, valid] of requiredInvariants) {
    if (!valid) failures.push(`configuration: missing ${label}`)
}

if (failures.length > 0) {
    console.error(`Axolotl brand guard failed:\n${failures.join('\n')}`)
    process.exit(1)
}

console.log('Axolotl brand guard passed.')
