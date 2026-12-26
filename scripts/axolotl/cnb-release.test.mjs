// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'

test('CNB mirrors the configured GitHub repository and verifies the final tagged manifest', (t) => {
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'axolotl-cnb-test-'))
    t.after(() => fs.rmSync(directory, { recursive: true, force: true }))
    const tag = 'v1.11.0-beta.1'
    const names = [
        'Axolotl_aarch64.app.tar.gz',
        'Axolotl_aarch64.AppImage.tar.gz',
        'Axolotl_amd64.AppImage.tar.gz',
        'Axolotl_x64-setup.nsis.zip',
        'Axolotl_Legacy_1.11.0-beta.1_x64_portable.zip',
        'Axolotl_arm64-setup.nsis.zip',
        'Axolotl_Legacy_1.11.0-beta.1_arm64_portable.zip',
    ]
    const platforms = Object.fromEntries(
        ['darwin-aarch64', 'linux-aarch64', 'linux-x86_64', 'windows-x86_64'].map(
            (platform, index) => [
                platform,
                {
                    signature: 'signature'.repeat(12),
                    url: `https://github.com/Example/Fork/releases/download/${tag}/${names[index]}`,
                },
            ],
        ),
    )
    platforms['windows-aarch64'] = {
        signature: 'signature'.repeat(12),
        url: `https://github.com/Example/Fork/releases/download/${tag}/${names[5]}`,
    }
    const manifest = {
        version: tag.slice(1),
        platforms,
        artifacts: {
            portable: {
                platform: 'windows-x86_64',
                name: names[4],
                sha256: 'a'.repeat(64),
                url: `https://github.com/Example/Fork/releases/download/${tag}/${names[4]}`,
            },
        },
    }
    manifest.artifacts['portable-arm64'] = {
        platform: 'windows-aarch64',
        name: names[6],
        sha256: 'a'.repeat(64),
        signature: 'signature'.repeat(12),
        size: 4,
        url: `https://github.com/Example/Fork/releases/download/${tag}/${names[6]}`,
    }
    const release = {
        id: 123,
        tag_name: tag,
        draft: false,
        published_at: '2026-10-22T12:00:00Z',
        assets: names.map((name) => ({
            name,
            size: 4,
            browser_download_url: `https://github.com/Example/Fork/releases/download/${tag}/${name}`,
        })),
    }
    const preloader = `
        import assert from 'node:assert/strict'
        const tag = ${JSON.stringify(tag)}
        const release = ${JSON.stringify(release)}
        const manifest = ${JSON.stringify(manifest)}
        const json = (value, status = 200) => new Response(JSON.stringify(value), { status })
        globalThis.fetch = async (url, options = {}) => {
            const value = String(url)
            if (value === 'https://github.com/Example/Fork/releases/download/' + tag + '/latest.json') return json(manifest)
            if (value === 'https://api.github.com/repos/Example/Fork/releases/tags/' + tag) return json(release)
            if (value === 'https://api.github.com/repos/Example/Fork/releases/latest') return json({ tag_name: 'v1.9.8', draft: false, prerelease: false })
            if (release.assets.some(asset => asset.browser_download_url === value)) return new Response('data')
            if (value === 'https://api.cnb.cool/AxLegacy/AxolotLegacy/-/releases/tags/' + tag) return json({}, 404)
            if (value === 'https://api.cnb.cool/AxLegacy/AxolotLegacy/-/releases' && options.method === 'POST') return json({ id: 456 })
            if (value.endsWith('/asset-upload-url')) return json({ upload_url: 'https://upload.example/file', verify_url: '/verify' })
            if (value === 'https://upload.example/file') {
                for await (const chunk of options.body) assert(chunk.length > 0)
                return new Response('')
            }
            if (value === 'https://api.cnb.cool/verify?ttl=0') return new Response('')
            if (value === 'https://api.cnb.cool/AxLegacy/AxolotLegacy/-/releases/456' && options.method === 'PATCH') {
                const body = JSON.parse(options.body)
                assert.equal(body.prerelease, true)
                assert.equal(body.make_latest, 'false')
                return json({})
            }
            throw new Error('Unexpected request: ' + value)
        }
    `
    const result = spawnSync(
        process.execPath,
        [
            '--import',
            `data:text/javascript,${encodeURIComponent(preloader)}`,
            path.join(import.meta.dirname, 'cnb-release.mjs'),
            'finalize',
            tag,
            directory,
        ],
        {
            encoding: 'utf8',
            timeout: 15000,
            env: {
                ...process.env,
                CNB_TOKEN: 'test-token',
                GITHUB_REPOSITORY: 'Example/Fork',
                CNB_API_ENDPOINT: 'https://api.cnb.cool',
                CNB_REPO_SLUG: 'AxLegacy/AxolotLegacy',
                GITHUB_API_BASE_URL: '',
                GITHUB_RELEASE_BASE_URL: '',
            },
        },
    )
    assert.equal(result.status, 0, result.stderr)
    const output = JSON.parse(fs.readFileSync(path.join(directory, 'latest.json'), 'utf8'))
    assert.equal(output.version, '1.11.0-beta.1')
    assert.equal(
        output.platforms['darwin-aarch64'].url,
        `https://cnb.cool/AxLegacy/AxolotLegacy/-/releases/download/${tag}/${names[0]}`,
    )
    assert.equal(output.platforms['darwin-x86_64'], undefined)
    assert.equal(
        output.platforms['windows-aarch64'].url,
        `https://cnb.cool/AxLegacy/AxolotLegacy/-/releases/download/${tag}/${names[5]}`,
    )
    assert.equal(
        output.artifacts['portable-arm64'].url,
        `https://cnb.cool/AxLegacy/AxolotLegacy/-/releases/download/${tag}/${names[6]}`,
    )
    delete output.artifacts['portable-arm64']
    assert.deepEqual(output.artifacts, {
        portable: {
            platform: 'windows-x86_64',
            name: names[4],
            sha256: 'a'.repeat(64),
            url: `https://cnb.cool/AxLegacy/AxolotLegacy/-/releases/download/${tag}/${names[4]}`,
        },
    })
})

test('CNB mirrors full-package releases when latest.json and a prior stable release are absent', (t) => {
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'axolotl-cnb-fullpkg-test-'))
    t.after(() => fs.rmSync(directory, { recursive: true, force: true }))
    const tag = 'v1.12.0-beta.1'
    const payload = 'installer-bytes'
    const digest = 'sha256:6b2e927323f3c421265f97d31e534fb82301a1632c2079803f78b6144ec901d6'
    const release = {
        id: 200,
        tag_name: tag,
        name: `Axolotl Legacy ${tag}`,
        body: 'Release notes',
        draft: false,
        prerelease: true,
        published_at: '2026-12-21T12:00:00Z',
        assets: [
            {
                name: 'Axolotl_Legacy_1.12.0-beta.1_x64_modern-setup.exe',
                size: Buffer.byteLength(payload),
                digest,
                browser_download_url: `https://github.com/Example/Fork/releases/download/${tag}/Axolotl_Legacy_1.12.0-beta.1_x64_modern-setup.exe`,
            },
        ],
    }
    const preloader = `
        import assert from 'node:assert/strict'
        import crypto from 'node:crypto'
        const tag = ${JSON.stringify(tag)}
        const payload = ${JSON.stringify(payload)}
        const release = ${JSON.stringify(release)}
        release.assets[0].digest = 'sha256:' + crypto.createHash('sha256').update(payload).digest('hex')
        const json = (value, status = 200) => new Response(JSON.stringify(value), { status })
        let uploaded = 0
        globalThis.fetch = async (url, options = {}) => {
            const value = String(url)
            if (value === 'https://github.com/Example/Fork/releases/download/' + tag + '/latest.json') return new Response('', { status: 404 })
            if (value === 'https://api.github.com/repos/Example/Fork/releases/tags/' + tag) return json(release)
            if (value === 'https://api.github.com/repos/Example/Fork/releases/latest') return new Response('', { status: 404 })
            if (value === release.assets[0].browser_download_url) return new Response(payload)
            if (value === 'https://api.cnb.cool/Axolotl_Legacy/AxLegacy/-/releases/tags/' + tag) return json({}, 404)
            if (value === 'https://api.cnb.cool/Axolotl_Legacy/AxLegacy/-/releases' && options.method === 'POST') return json({ id: 789 })
            if (value.endsWith('/asset-upload-url')) return json({ upload_url: 'https://upload.example/full', verify_url: '/verify' })
            if (value === 'https://upload.example/full') {
                uploaded++
                return new Response('')
            }
            if (value === 'https://api.cnb.cool/verify?ttl=0') return new Response('')
            if (value === 'https://api.cnb.cool/Axolotl_Legacy/AxLegacy/-/releases/789' && options.method === 'PATCH') {
                const body = JSON.parse(options.body)
                assert.equal(body.draft, false)
                assert.equal(body.prerelease, true)
                assert.equal(body.make_latest, 'false')
                assert.equal(uploaded, 1)
                return json({})
            }
            throw new Error('Unexpected request: ' + value)
        }
    `
    const result = spawnSync(
        process.execPath,
        [
            '--import',
            `data:text/javascript,${encodeURIComponent(preloader)}`,
            path.join(import.meta.dirname, 'cnb-release.mjs'),
            'finalize',
            tag,
            directory,
        ],
        {
            encoding: 'utf8',
            timeout: 15000,
            env: {
                ...process.env,
                CNB_TOKEN: 'test-token',
                GITHUB_REPOSITORY: 'Example/Fork',
                CNB_API_ENDPOINT: 'https://api.cnb.cool',
                CNB_REPO_SLUG: 'Axolotl_Legacy/AxLegacy',
                GITHUB_API_BASE_URL: '',
                GITHUB_RELEASE_BASE_URL: '',
            },
        },
    )
    assert.equal(result.status, 0, result.stderr)
    assert.match(result.stdout, /Published full-package CNB release/)
    assert.equal(fs.existsSync(path.join(directory, 'latest.json')), false)
})
