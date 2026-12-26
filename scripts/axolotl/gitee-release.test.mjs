// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-FileCopyrightText: 2026 AxLegacy Community
// SPDX-License-Identifier: GPL-3.0-only

import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import crypto from 'node:crypto'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'

import {
    computeAllowedTags,
    isGiteeDownloadAsset,
    partitionAssetsBySize,
    planAttachmentSync,
    renderGiteeReleaseBody,
    selectPruneCandidates,
    verifyDownloadedBytes,
} from './gitee-release.mjs'

test('filters out updater metadata and keeps user installers', () => {
    const keep = [
        'Axolotl_Legacy_1.12.0_x64_modern-setup.exe',
        'Axolotl_Legacy_1.12.0_x64_portable.zip',
        'Axolotl_Legacy_1.12.0_aarch64.dmg',
        'Axolotl_Legacy_1.12.0_amd64.deb',
        'Axolotl_Legacy_1.12.0_amd64.AppImage',
    ]
    const skip = [
        'latest.json',
        'Axolotl_Legacy_1.12.0_x64_portable.zip.sig',
        'Axolotl_Legacy_1.12.0_aarch64.app.tar.gz',
        'Axolotl_Legacy_1.12.0_amd64.AppImage.tar.gz',
        'Axolotl_Legacy_1.12.0_x64-setup.nsis.zip',
        'Axolotl_Legacy_1.12.0_web_demo.zip',
    ]
    for (const name of keep) assert.equal(isGiteeDownloadAsset({ name }), true, name)
    for (const name of skip) assert.equal(isGiteeDownloadAsset({ name }), false, name)
})

test('partitions oversized assets and renders idempotent mirror notes with CNB and GitHub links', () => {
    const assets = [
        {
            name: 'Axolotl_Legacy_1.12.0_x64_modern-setup.exe',
            size: 40 * 1024 * 1024,
            browser_download_url:
                'https://github.com/AxLegacy/AxolotLegacy/releases/download/v1.12.0/Axolotl_Legacy_1.12.0_x64_modern-setup.exe',
        },
        {
            name: 'Axolotl_Legacy_1.12.0_aarch64.dmg',
            size: 110 * 1024 * 1024,
            browser_download_url:
                'https://github.com/AxLegacy/AxolotLegacy/releases/download/v1.12.0/Axolotl_Legacy_1.12.0_aarch64.dmg',
        },
    ]
    const { uploadable, oversized } = partitionAssetsBySize(assets, 95 * 1024 * 1024)
    assert.deepEqual(
        uploadable.map((a) => a.name),
        ['Axolotl_Legacy_1.12.0_x64_modern-setup.exe'],
    )
    assert.deepEqual(
        oversized.map((a) => a.name),
        ['Axolotl_Legacy_1.12.0_aarch64.dmg'],
    )

    const once = renderGiteeReleaseBody('Release changelog', {
        tag: 'v1.12.0',
        oversizedAssets: oversized,
        cnbRepoSlug: 'Axolotl_Legacy/AxLegacy',
    })
    assert.match(
        once,
        /https:\/\/cnb\.cool\/Axolotl_Legacy\/AxLegacy\/-\/releases\/download\/v1\.12\.0\/Axolotl_Legacy_1\.12\.0_aarch64\.dmg/,
    )
    assert.match(
        once,
        /https:\/\/github\.com\/AxLegacy\/AxolotLegacy\/releases\/download\/v1\.12\.0\/Axolotl_Legacy_1\.12\.0_aarch64\.dmg/,
    )
    const twice = renderGiteeReleaseBody(once, {
        tag: 'v1.12.0',
        oversizedAssets: oversized,
        cnbRepoSlug: 'Axolotl_Legacy/AxLegacy',
    })
    assert.equal(twice, once)
})

test('pruning keeps newest stable, newest beta, current tag, and non-version tags', () => {
    const releases = [
        { id: 1, tag_name: 'v1.10.0', created_at: '2026-10-01T00:00:00Z' },
        { id: 2, tag_name: 'v1.11.0', created_at: '2026-11-01T00:00:00Z' },
        { id: 3, tag_name: 'v1.12.0-beta.1', created_at: '2026-12-01T00:00:00Z' },
        { id: 4, tag_name: 'v1.12.0-beta.2', created_at: '2026-12-10T00:00:00Z' },
        { id: 5, tag_name: 'archive-custom', created_at: '2026-09-01T00:00:00Z' },
    ]
    const allowed = computeAllowedTags(releases, 'v1.12.0-beta.2')
    assert.deepEqual(allowed.sort(), ['v1.11.0', 'v1.12.0-beta.2'])
    const pruned = selectPruneCandidates(releases, allowed).map((r) => r.tag_name)
    assert.deepEqual(pruned.sort(), ['v1.10.0', 'v1.12.0-beta.1'])
})

test('deduplicates attachments and flags mismatched sizes for replacement', () => {
    const plan = planAttachmentSync(
        [
            { name: 'same.exe', size: 10 },
            { name: 'changed.deb', size: 20 },
            { name: 'new.zip', size: 30 },
        ],
        [
            { id: 1, name: 'same.exe', size: 10 },
            { id: 2, name: 'same.exe', size: 10 },
            { id: 3, name: 'changed.deb', size: 19 },
        ],
    )
    assert.deepEqual(plan.skippedExisting, ['same.exe'])
    assert.deepEqual(
        plan.toDelete.map((item) => item.id),
        [2, 3],
    )
    assert.deepEqual(
        plan.toUpload.map((item) => item.name),
        ['changed.deb', 'new.zip'],
    )
})

test('rejects downloaded assets when size or SHA-256 digest disagrees', () => {
    const bytes = Buffer.from('good-installer')
    const digest = `sha256:${crypto.createHash('sha256').update(bytes).digest('hex')}`
    verifyDownloadedBytes(bytes, { name: 'ok.exe', size: bytes.length, digest })
    assert.throws(
        () => verifyDownloadedBytes(bytes, { name: 'ok.exe', size: bytes.length + 1, digest }),
        /size/,
    )
    assert.throws(
        () =>
            verifyDownloadedBytes(bytes, {
                name: 'ok.exe',
                size: bytes.length,
                digest: `sha256:${'0'.repeat(64)}`,
            }),
        /SHA-256/,
    )
})

test('Gitee finalize mirrors installers, links oversized packages, verifies, and prunes old versions', (t) => {
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'axlegacy-gitee-test-'))
    t.after(() => fs.rmSync(directory, { recursive: true, force: true }))
    const tag = 'v1.12.0-beta.2'
    const exeBytes = 'windows-exe-bytes'
    const exeDigest = `sha256:${crypto.createHash('sha256').update(exeBytes).digest('hex')}`
    const githubRelease = {
        id: 500,
        tag_name: tag,
        name: `Axolotl Legacy ${tag}`,
        body: 'Changelog text',
        draft: false,
        prerelease: true,
        published_at: '2026-12-21T10:00:00Z',
        assets: [
            {
                name: 'Axolotl_Legacy_1.12.0-beta.2_x64_modern-setup.exe',
                size: Buffer.byteLength(exeBytes),
                digest: exeDigest,
                browser_download_url: `https://github.com/AxLegacy/AxolotLegacy/releases/download/${tag}/Axolotl_Legacy_1.12.0-beta.2_x64_modern-setup.exe`,
            },
            {
                name: 'Axolotl_Legacy_1.12.0-beta.2_aarch64.dmg',
                size: 500,
                browser_download_url: `https://github.com/AxLegacy/AxolotLegacy/releases/download/${tag}/Axolotl_Legacy_1.12.0-beta.2_aarch64.dmg`,
            },
            {
                name: 'latest.json',
                size: 10,
                browser_download_url: `https://github.com/AxLegacy/AxolotLegacy/releases/download/${tag}/latest.json`,
            },
        ],
    }

    const stateFile = path.join(directory, 'mock-state.json')
    fs.writeFileSync(
        stateFile,
        JSON.stringify({
            releases: [
                { id: 10, tag_name: 'v1.10.0', created_at: '2026-10-01T00:00:00Z', body: '' },
                { id: 11, tag_name: 'v1.11.0', created_at: '2026-11-01T00:00:00Z', body: '' },
                {
                    id: 12,
                    tag_name: 'v1.12.0-beta.1',
                    created_at: '2026-12-01T00:00:00Z',
                    body: '',
                },
            ],
            attachments: {},
            nextReleaseId: 20,
            nextAttachId: 100,
        }),
    )

    const preloader = `
        import fs from 'node:fs'
        const statePath = ${JSON.stringify(stateFile)}
        const githubRelease = ${JSON.stringify(githubRelease)}
        const exeBytes = ${JSON.stringify(exeBytes)}
        const read = () => JSON.parse(fs.readFileSync(statePath, 'utf8'))
        const write = (s) => fs.writeFileSync(statePath, JSON.stringify(s))
        const json = (v, status = 200) => new Response(JSON.stringify(v), { status })

        globalThis.fetch = async (url, options = {}) => {
            const value = String(url)
            const method = (options.method || 'GET').toUpperCase()
            if (value === 'https://api.github.com/repos/AxLegacy/AxolotLegacy/releases/tags/' + encodeURIComponent(githubRelease.tag_name)) {
                return json(githubRelease)
            }
            if (value === githubRelease.assets[0].browser_download_url) {
                return new Response(exeBytes)
            }
            const state = read()
            const tagPrefix = 'https://gitee.com/api/v5/repos/axolotl-legacy/ax-legacy/releases/tags/'
            if (value.startsWith(tagPrefix) && method === 'GET') {
                const wanted = decodeURIComponent(value.slice(tagPrefix.length))
                const found = state.releases.find((r) => r.tag_name === wanted)
                return found ? json(found) : new Response('Not found', { status: 404 })
            }
            if (value.startsWith('https://gitee.com/api/v5/repos/axolotl-legacy/ax-legacy/releases?') && method === 'GET') {
                return json(state.releases)
            }
            if (value === 'https://gitee.com/api/v5/repos/axolotl-legacy/ax-legacy/releases' && method === 'POST') {
                const payload = JSON.parse(options.body)
                const created = {
                    id: state.nextReleaseId++,
                    tag_name: payload.tag_name,
                    name: payload.name,
                    body: payload.body,
                    prerelease: payload.prerelease,
                    created_at: '2026-12-21T10:05:00Z',
                }
                state.releases.push(created)
                write(state)
                return json(created, 201)
            }
            const attachMatch = value.match(/\\/releases\\/(\\d+)\\/attach_files(?:\\?.*)?$/)
            if (attachMatch && method === 'GET') {
                return json(state.attachments[attachMatch[1]] || [])
            }
            if (attachMatch && method === 'POST') {
                const id = attachMatch[1]
                const file = options.body.get('file')
                const record = { id: state.nextAttachId++, name: file.name, size: file.size }
                state.attachments[id] = [...(state.attachments[id] || []), record]
                write(state)
                return json(record, 201)
            }
            const relMatch = value.match(/\\/releases\\/(\\d+)$/)
            if (relMatch && method === 'PATCH') {
                const id = Number(relMatch[1])
                const payload = JSON.parse(options.body)
                const rel = state.releases.find((r) => r.id === id)
                Object.assign(rel, { name: payload.name, body: payload.body, prerelease: payload.prerelease })
                write(state)
                return json(rel)
            }
            if (relMatch && method === 'DELETE') {
                const id = Number(relMatch[1])
                state.releases = state.releases.filter((r) => r.id !== id)
                delete state.attachments[String(id)]
                write(state)
                return new Response(null, { status: 204 })
            }
            throw new Error('Unexpected request: ' + method + ' ' + value)
        }
    `

    const env = {
        ...process.env,
        GITEE_TOKEN: 'gitee-test-token',
        GITEE_REPO_SLUG: 'axolotl-legacy/ax-legacy',
        CNB_REPO_SLUG: 'Axolotl_Legacy/AxLegacy',
        GITEE_MAX_ASSET_BYTES: '100',
        GITHUB_REPOSITORY: 'AxLegacy/AxolotLegacy',
        GITHUB_API_BASE_URL: '',
    }

    const runScript = (args, extraEnv = {}) =>
        spawnSync(
            process.execPath,
            [
                '--import',
                `data:text/javascript,${encodeURIComponent(preloader)}`,
                path.join(import.meta.dirname, 'gitee-release.mjs'),
                ...args,
            ],
            { encoding: 'utf8', timeout: 15000, env: { ...env, ...extraEnv } },
        )

    const outDir = path.join(directory, 'out')
    const first = runScript(['finalize', tag, outDir])
    assert.equal(first.status, 0, first.stderr)

    const summary = JSON.parse(fs.readFileSync(path.join(outDir, 'gitee-release.json'), 'utf8'))
    assert.deepEqual(summary.uploaded, ['Axolotl_Legacy_1.12.0-beta.2_x64_modern-setup.exe'])
    assert.deepEqual(summary.oversized, ['Axolotl_Legacy_1.12.0-beta.2_aarch64.dmg'])
    assert.deepEqual(summary.pruned.sort(), ['v1.10.0', 'v1.12.0-beta.1'])

    const finalState = JSON.parse(fs.readFileSync(stateFile, 'utf8'))
    assert.deepEqual(finalState.releases.map((r) => r.tag_name).sort(), [
        'v1.11.0',
        'v1.12.0-beta.2',
    ])
    const published = finalState.releases.find((r) => r.tag_name === tag)
    assert.match(published.body, /cnb\.cool\/Axolotl_Legacy\/AxLegacy/)

    // Retry must be idempotent: zero re-uploads and zero duplicate notes.
    const retry = runScript(['finalize', tag, outDir])
    assert.equal(retry.status, 0, retry.stderr)
    const retrySummary = JSON.parse(
        fs.readFileSync(path.join(outDir, 'gitee-release.json'), 'utf8'),
    )
    assert.deepEqual(retrySummary.uploaded, [])
    assert.deepEqual(retrySummary.skippedExisting, [
        'Axolotl_Legacy_1.12.0-beta.2_x64_modern-setup.exe',
    ])

    // Public verify without token succeeds for the mirrored release and fails for a missing tag.
    const verified = runScript(['verify', tag, '1'], { GITEE_TOKEN: '' })
    assert.equal(verified.status, 0, verified.stderr)
    const missing = runScript(['verify', 'v9.9.9'], { GITEE_TOKEN: '' })
    assert.equal(missing.status, 1)
})
