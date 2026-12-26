// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import fs from 'node:fs'
import path from 'node:path'
import { parseArgs } from 'node:util'

import {
    app,
    output,
    requireFile,
    requireProfile,
    root,
    run,
    sha256,
    version,
} from './desktop-build-utils.mjs'

const { values } = parseArgs({
    options: { input: { type: 'string', default: 'target/macos-input/aarch64-apple-darwin' } },
})
if (process.platform !== 'darwin') throw new Error('macOS ARM64 packaging requires macOS')
requireProfile('release')
const target = 'aarch64-apple-darwin'
const input = path.resolve(root, values.input)
const manifest = JSON.parse(fs.readFileSync(path.join(input, 'axolotl-build.json'), 'utf8'))
const inputBinary = requireFile(path.join(input, 'Axolotl Legacy'))
run('lipo', [inputBinary, '-verify_arch', 'arm64'])
if (
    manifest.schema !== 1 ||
    manifest.target !== target ||
    manifest.profile !== 'release' ||
    manifest.commit !== output('git', ['rev-parse', 'HEAD']) ||
    manifest.version !== version() ||
    manifest.binarySha256 !== sha256(inputBinary)
)
    throw new Error(`Invalid ${target} build artifact`)
const resources = process.env.AXOLOTL_BUILD_RESOURCES
if (!resources) throw new Error('Prepared resources are required for packaging')
run(process.execPath, [
    'scripts/axolotl/prepare-build-resources.mjs',
    '--consume',
    '--output',
    resources,
])
const resourceId = JSON.parse(fs.readFileSync(path.join(resources, 'manifest.json'), 'utf8')).source
if (manifest.resources !== resourceId) {
    throw new Error('macOS build used different resources')
}
const releaseDirectory = path.join(root, 'target', target, 'release')
fs.mkdirSync(releaseDirectory, { recursive: true })
const binary = path.join(releaseDirectory, 'Axolotl Legacy')
fs.copyFileSync(inputBinary, binary)
fs.chmodSync(binary, 0o755)
const updaterEnabled = JSON.parse(
    fs.readFileSync(path.join(app, 'tauri-release.conf.json'), 'utf8'),
).build.features.includes('updater')
const args = ['tauri', 'bundle', '--ci', '--target', target, '--config', 'tauri-release.conf.json']
if (updaterEnabled) args.push('--config', 'tauri-updater.conf.json')
run('pnpm', args, { cwd: app })
if (sha256(binary) !== manifest.binarySha256)
    throw new Error('Packaging changed the compiled macOS binary')
