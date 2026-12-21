// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-FileCopyrightText: 2026 AxLegacy Community
// SPDX-License-Identifier: GPL-3.0-only

import crypto from 'node:crypto'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'

import { isExcludedRelease } from './release-policy.mjs'
import {
    assetDownloadUrl,
    githubApiBase,
    isMain,
    releaseVersion,
    verifyAssetUrl,
    verifyRelease,
} from './release-utils.mjs'

const DEFAULT_API_BASE = 'https://gitee.com/api/v5'
const DEFAULT_MAX_ASSET_BYTES = 95 * 1024 * 1024
const DEFAULT_UPLOAD_CONCURRENCY = 2
const UPLOAD_ATTEMPTS = 3
const PAGE_SIZE = 100
const REPO_SLUG_PATTERN = /^[\w.-]+\/[\w.-]+$/
const PRERELEASE_TAG_PATTERN = /-(alpha|beta|rc|pre|nightly)/i
const VERSION_TAG_PATTERN = /^v?\d+(?:\.\d+)*(?:[-+][0-9A-Za-z.+-]+)?$/
const USER_AGENT = 'Axolotl-Legacy-Gitee-Release'
const MIRROR_NOTES_START = '<!-- axlegacy-gitee-mirror-notes:start -->'
const MIRROR_NOTES_END = '<!-- axlegacy-gitee-mirror-notes:end -->'
const USAGE = [
    'Usage: node gitee-release.mjs finalize <tag> <output-dir>',
    '       node gitee-release.mjs verify <tag> [expected-asset-count]',
].join('\n')

export function isPrereleaseTag(tag) {
    return typeof tag === 'string' && PRERELEASE_TAG_PATTERN.test(tag)
}

export function isVersionTag(tag) {
    return typeof tag === 'string' && VERSION_TAG_PATTERN.test(tag)
}

function createdAtKey(release) {
    const value = Date.parse(release?.created_at ?? '')
    return Number.isFinite(value) ? value : Number.NEGATIVE_INFINITY
}

function newestRelease(releases) {
    let newest = null
    for (const release of releases) {
        if (!newest || createdAtKey(release) > createdAtKey(newest)) newest = release
    }
    return newest
}

export function selectReleaseSlots(releases) {
    const valid = (Array.isArray(releases) ? releases : []).filter(
        (release) =>
            release &&
            typeof release.tag_name === 'string' &&
            isVersionTag(release.tag_name) &&
            !isExcludedRelease(release.tag_name),
    )
    return {
        stable: newestRelease(valid.filter((release) => !isPrereleaseTag(release.tag_name))),
        beta: newestRelease(valid.filter((release) => isPrereleaseTag(release.tag_name))),
    }
}

export function computeAllowedTags(releases, currentTag = null) {
    const { stable, beta } = selectReleaseSlots(releases)
    return [
        ...new Set(
            [stable?.tag_name, beta?.tag_name, currentTag].filter(
                (tag) => typeof tag === 'string' && tag.length > 0,
            ),
        ),
    ]
}

export function selectPruneCandidates(releases, allowedTags) {
    const allowed = new Set(allowedTags ?? [])
    return (Array.isArray(releases) ? releases : []).filter(
        (release) =>
            release &&
            typeof release.tag_name === 'string' &&
            !allowed.has(release.tag_name) &&
            isVersionTag(release.tag_name),
    )
}

export function isGiteeDownloadAsset(asset) {
    const name = typeof asset?.name === 'string' ? asset.name : ''
    if (!name || name === 'latest.json') return false
    if (/\.sig$/i.test(name)) return false
    if (/_web_demo\.zip$/i.test(name)) return false
    // Skip Tauri in-app updater tarballs/nsis zips; Gitee is a human download mirror.
    if (/\.app\.tar\.gz$/i.test(name)) return false
    if (/\.AppImage\.tar\.gz$/i.test(name)) return false
    if (/\.nsis\.zip$/i.test(name)) return false
    return true
}

export function partitionAssetsBySize(assets, maxAssetBytes = DEFAULT_MAX_ASSET_BYTES) {
    const uploadable = []
    const oversized = []
    for (const asset of Array.isArray(assets) ? assets : []) {
        if (!Number.isSafeInteger(asset?.size) || asset.size < 0) {
            throw new Error(`Invalid asset size for ${asset?.name ?? 'unknown'}`)
        }
        if (asset.size > maxAssetBytes) {
            oversized.push(asset)
        } else {
            uploadable.push(asset)
        }
    }
    return { uploadable, oversized }
}

export function planAttachmentSync(uploadableAssets, existingAttachments) {
    const byName = new Map()
    for (const attachment of Array.isArray(existingAttachments) ? existingAttachments : []) {
        if (typeof attachment?.name !== 'string' || !attachment.name) continue
        const list = byName.get(attachment.name) ?? []
        list.push(attachment)
        byName.set(attachment.name, list)
    }

    const toUpload = []
    const toDelete = []
    const skippedExisting = []

    for (const asset of uploadableAssets) {
        const matches = byName.get(asset.name) ?? []
        if (matches.length === 0) {
            toUpload.push(asset)
            continue
        }
        const [first, ...duplicates] = matches
        for (const extra of duplicates) {
            if (extra?.id !== undefined) toDelete.push(extra)
        }
        const reportedSize = Number(first?.size)
        const sizeMatches =
            !Number.isFinite(reportedSize) || reportedSize <= 0 || reportedSize === asset.size
        if (sizeMatches) {
            skippedExisting.push(asset.name)
        } else {
            if (first?.id !== undefined) toDelete.push(first)
            toUpload.push(asset)
        }
    }

    return { toUpload, toDelete, skippedExisting }
}

export function stripManagedMirrorNotes(body) {
    const source = typeof body === 'string' ? body : ''
    const pattern = new RegExp(
        `\\n*${MIRROR_NOTES_START}[\\s\\S]*?${MIRROR_NOTES_END}\\n*`,
        'g',
    )
    return source.replace(pattern, '\n').trim()
}

export function renderGiteeReleaseBody(baseBody, { tag, oversizedAssets = [], cnbRepoSlug = '' }) {
    const cleanBase = stripManagedMirrorNotes(baseBody)
    if (!Array.isArray(oversizedAssets) || oversizedAssets.length === 0) {
        return cleanBase
    }

    const normalizedCnbSlug =
        typeof cnbRepoSlug === 'string' && REPO_SLUG_PATTERN.test(cnbRepoSlug.trim())
            ? cnbRepoSlug.trim()
            : ''
    const lines = [
        MIRROR_NOTES_START,
        '---',
        '### 大体积安装包镜像直链 / Oversized Installer Links',
        '',
        '以下安装包超过 Gitee 单文件附件限制，请使用 CNB 国内高速镜像或 GitHub Releases 下载：',
        '',
    ]
    for (const asset of oversizedAssets) {
        const sizeMiB = (asset.size / (1024 * 1024)).toFixed(1)
        const links = []
        if (normalizedCnbSlug) {
            const cnbUrl = `https://cnb.cool/${normalizedCnbSlug}/-/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(asset.name)}`
            links.push(`[CNB 国内高速](${cnbUrl})`)
        }
        links.push(`[GitHub](${asset.browser_download_url})`)
        lines.push(`- \`${asset.name}\` (${sizeMiB} MiB): ${links.join(' · ')}`)
    }
    lines.push(MIRROR_NOTES_END)

    return cleanBase ? `${cleanBase}\n\n${lines.join('\n')}` : lines.join('\n')
}

export function verifyDownloadedBytes(bytes, asset) {
    if (bytes.length !== asset.size) {
        throw new Error(
            `Downloaded ${asset.name} size ${bytes.length} does not match expected ${asset.size}`,
        )
    }
    if (typeof asset.digest === 'string' && asset.digest.startsWith('sha256:')) {
        const expected = asset.digest.slice('sha256:'.length).toLowerCase()
        const actual = crypto.createHash('sha256').update(bytes).digest('hex')
        if (actual !== expected) {
            throw new Error(
                `Downloaded ${asset.name} SHA-256 ${actual} does not match expected ${expected}`,
            )
        }
    }
}

function parsePositiveInt(raw, fallback, name) {
    if (raw === undefined || raw === '') return fallback
    const value = Number(raw)
    if (!Number.isSafeInteger(value) || value <= 0) {
        throw new Error(`${name} must be a positive integer, received ${raw}`)
    }
    return value
}

function loadConfig({ requireToken }) {
    const apiBase = (process.env.GITEE_API_BASE || DEFAULT_API_BASE).replace(/\/+$/, '')
    const repoSlug = (process.env.GITEE_REPO_SLUG || '').trim()
    if (!REPO_SLUG_PATTERN.test(repoSlug)) {
        throw new Error(`Invalid or missing GITEE_REPO_SLUG: ${repoSlug}`)
    }
    const token = (process.env.GITEE_TOKEN || '').trim()
    if (requireToken && !token) {
        throw new Error('GITEE_TOKEN is required to mirror releases to Gitee')
    }
    const maxAssetBytes = parsePositiveInt(
        process.env.GITEE_MAX_ASSET_BYTES,
        DEFAULT_MAX_ASSET_BYTES,
        'GITEE_MAX_ASSET_BYTES',
    )
    const uploadConcurrency = parsePositiveInt(
        process.env.GITEE_UPLOAD_CONCURRENCY,
        DEFAULT_UPLOAD_CONCURRENCY,
        'GITEE_UPLOAD_CONCURRENCY',
    )
    const prune = !['0', 'false', 'no'].includes(
        (process.env.GITEE_PRUNE ?? '1').trim().toLowerCase(),
    )
    const allowPrivateVerify = ['1', 'true', 'yes'].includes(
        (process.env.GITEE_ALLOW_PRIVATE_VERIFY ?? 'false').trim().toLowerCase(),
    )
    const cnbRepoSlug = (process.env.CNB_REPO_SLUG || '').trim()
    return {
        apiBase,
        repoSlug,
        token,
        maxAssetBytes,
        uploadConcurrency,
        prune,
        allowPrivateVerify,
        cnbRepoSlug,
    }
}

function githubHeaders() {
    return {
        Accept: 'application/vnd.github+json',
        'User-Agent': USER_AGENT,
        ...(process.env.GITHUB_TOKEN ? { Authorization: `Bearer ${process.env.GITHUB_TOKEN}` } : {}),
    }
}

async function fetchJson(url, options = {}, allowedStatuses = []) {
    const response = await fetch(url, options)
    if (allowedStatuses.includes(response.status)) {
        return { status: response.status, body: null }
    }
    const text = await response.text()
    if (!response.ok) {
        throw new Error(`${options.method || 'GET'} ${url} failed (${response.status}): ${text}`)
    }
    return {
        status: response.status,
        body: text ? JSON.parse(text) : null,
    }
}

function giteeHeaders(token, extra = {}) {
    return {
        Accept: 'application/json',
        'User-Agent': USER_AGENT,
        ...(token ? { Authorization: `Bearer ${token}` } : {}),
        ...extra,
    }
}

async function getGithubRelease(tag) {
    const base = (process.env.GITHUB_API_BASE_URL || githubApiBase()).replace(/\/+$/, '')
    const { body } = await fetchJson(`${base}/releases/tags/${encodeURIComponent(tag)}`, {
        headers: githubHeaders(),
    })
    return body
}

async function listGiteeReleases(config) {
    const releases = []
    for (let page = 1; ; page++) {
        const { body } = await fetchJson(
            `${config.apiBase}/repos/${config.repoSlug}/releases?page=${page}&per_page=${PAGE_SIZE}`,
            { headers: giteeHeaders(config.token) },
        )
        if (!Array.isArray(body) || body.length === 0) break
        releases.push(...body)
        if (body.length < PAGE_SIZE) break
    }
    return releases
}

async function getGiteeReleaseByTag(config, tag, token = config.token) {
    const { status, body } = await fetchJson(
        `${config.apiBase}/repos/${config.repoSlug}/releases/tags/${encodeURIComponent(tag)}`,
        { headers: giteeHeaders(token) },
        [404],
    )
    return status === 404 ? null : body
}

async function listGiteeAttachments(config, releaseId, token = config.token) {
    const attachments = []
    for (let page = 1; ; page++) {
        const { body } = await fetchJson(
            `${config.apiBase}/repos/${config.repoSlug}/releases/${releaseId}/attach_files?page=${page}&per_page=${PAGE_SIZE}`,
            { headers: giteeHeaders(token) },
        )
        if (!Array.isArray(body) || body.length === 0) break
        attachments.push(...body)
        if (body.length < PAGE_SIZE) break
    }
    return attachments
}

async function ensureGiteeRelease(config, githubRelease, tag, bodyText) {
    const existing = await getGiteeReleaseByTag(config, tag)
    if (existing) return existing

    const name =
        typeof githubRelease?.name === 'string' && githubRelease.name.trim()
            ? githubRelease.name.trim()
            : `Axolotl Legacy ${tag}`
    const { body } = await fetchJson(`${config.apiBase}/repos/${config.repoSlug}/releases`, {
        method: 'POST',
        headers: giteeHeaders(config.token, { 'Content-Type': 'application/json' }),
        body: JSON.stringify({
            access_token: config.token,
            tag_name: tag,
            name,
            body: bodyText,
            prerelease: isPrereleaseTag(tag),
            target_commitish: tag,
        }),
    })
    return body
}

async function updateGiteeRelease(config, releaseId, githubRelease, tag, bodyText) {
    const name =
        typeof githubRelease?.name === 'string' && githubRelease.name.trim()
            ? githubRelease.name.trim()
            : `Axolotl Legacy ${tag}`
    const { body } = await fetchJson(
        `${config.apiBase}/repos/${config.repoSlug}/releases/${releaseId}`,
        {
            method: 'PATCH',
            headers: giteeHeaders(config.token, { 'Content-Type': 'application/json' }),
            body: JSON.stringify({
                access_token: config.token,
                tag_name: tag,
                name,
                body: bodyText,
                prerelease: isPrereleaseTag(tag),
            }),
        },
    )
    return body
}

async function deleteGiteeAttachment(config, releaseId, attachFileId) {
    await fetchJson(
        `${config.apiBase}/repos/${config.repoSlug}/releases/${releaseId}/attach_files/${attachFileId}`,
        {
            method: 'DELETE',
            headers: giteeHeaders(config.token),
        },
        [404],
    )
}

async function deleteGiteeRelease(config, releaseId) {
    await fetchJson(
        `${config.apiBase}/repos/${config.repoSlug}/releases/${releaseId}`,
        {
            method: 'DELETE',
            headers: giteeHeaders(config.token),
        },
        [404],
    )
}

async function downloadAndVerifyAsset(asset, tempDir) {
    const response = await fetch(asset.browser_download_url, {
        headers: { 'User-Agent': USER_AGENT },
    })
    if (!response.ok) {
        throw new Error(
            `Downloading ${asset.name} failed (${response.status}): ${await response.text()}`,
        )
    }
    const bytes = Buffer.from(await response.arrayBuffer())
    verifyDownloadedBytes(bytes, asset)
    const filePath = path.join(tempDir, asset.name)
    fs.writeFileSync(filePath, bytes)
    return { filePath, bytes }
}

async function uploadAttachmentWithRetry(config, releaseId, asset, bytes) {
    let lastError
    for (let attempt = 1; attempt <= UPLOAD_ATTEMPTS; attempt++) {
        try {
            const form = new FormData()
            form.append('access_token', config.token)
            form.append(
                'file',
                new Blob([bytes], { type: 'application/octet-stream' }),
                asset.name,
            )
            const response = await fetch(
                `${config.apiBase}/repos/${config.repoSlug}/releases/${releaseId}/attach_files`,
                {
                    method: 'POST',
                    headers: giteeHeaders(config.token),
                    body: form,
                },
            )
            const text = await response.text()
            if (!response.ok) {
                throw new Error(`HTTP ${response.status}: ${text}`)
            }
            console.log(`Uploaded ${asset.name} to Gitee release ${releaseId}`)
            return text ? JSON.parse(text) : null
        } catch (error) {
            lastError = error
            if (attempt < UPLOAD_ATTEMPTS) {
                await new Promise((resolve) => setTimeout(resolve, attempt * 1000))
            }
        }
    }
    throw new Error(`Uploading ${asset.name} to Gitee failed: ${lastError?.message}`)
}

async function finalizeGiteeRelease(tag, outputDirectory) {
    releaseVersion(tag)
    const config = loadConfig({ requireToken: true })
    fs.mkdirSync(outputDirectory, { recursive: true })

    const githubRelease = await getGithubRelease(tag)
    verifyRelease(githubRelease, tag, { published: true })

    const userAssets = (githubRelease.assets || []).filter(isGiteeDownloadAsset)
    if (userAssets.length === 0) {
        throw new Error(`GitHub release ${tag} has no user-facing installers to mirror to Gitee`)
    }
    for (const asset of userAssets) {
        verifyAssetUrl(asset.browser_download_url, tag, asset.name)
    }

    const { uploadable, oversized } = partitionAssetsBySize(userAssets, config.maxAssetBytes)
    const bodyText = renderGiteeReleaseBody(githubRelease.body || '', {
        tag,
        oversizedAssets: oversized,
        cnbRepoSlug: config.cnbRepoSlug,
    })

    const giteeRelease = await ensureGiteeRelease(config, githubRelease, tag, bodyText)
    const releaseId = giteeRelease?.id
    if (!Number.isSafeInteger(releaseId) || releaseId <= 0) {
        throw new Error(`Gitee release ${tag} returned an invalid id: ${releaseId}`)
    }

    const existingAttachments = await listGiteeAttachments(config, releaseId)
    const { toUpload, toDelete, skippedExisting } = planAttachmentSync(
        uploadable,
        existingAttachments,
    )

    for (const stale of toDelete) {
        await deleteGiteeAttachment(config, releaseId, stale.id)
    }

    const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'axlegacy-gitee-'))
    const uploaded = []
    try {
        let nextIndex = 0
        const workerCount = Math.min(config.uploadConcurrency, toUpload.length)
        const workers = Array.from({ length: workerCount }, async () => {
            while (nextIndex < toUpload.length) {
                const asset = toUpload[nextIndex++]
                const { bytes } = await downloadAndVerifyAsset(asset, tempDir)
                await uploadAttachmentWithRetry(config, releaseId, asset, bytes)
                uploaded.push(asset.name)
            }
        })
        await Promise.all(workers)
    } finally {
        fs.rmSync(tempDir, { recursive: true, force: true })
    }

    await updateGiteeRelease(config, releaseId, githubRelease, tag, bodyText)

    const pruned = []
    if (config.prune) {
        const allReleases = await listGiteeReleases(config)
        const allowed = computeAllowedTags(allReleases, tag)
        const candidates = selectPruneCandidates(allReleases, allowed)
        for (const candidate of candidates) {
            await deleteGiteeRelease(config, candidate.id)
            pruned.push(candidate.tag_name)
        }
    }

    const summary = {
        tag,
        repo: config.repoSlug,
        releaseId,
        expectedAttachmentCount: uploadable.length,
        uploaded,
        skippedExisting,
        oversized: oversized.map((asset) => asset.name),
        pruned,
    }
    fs.writeFileSync(
        path.join(outputDirectory, 'gitee-release.json'),
        `${JSON.stringify(summary, null, 2)}\n`,
    )
    console.log(
        `Published Gitee release ${tag}: ${uploaded.length} uploaded, ${skippedExisting.length} existing, ${oversized.length} linked externally, ${pruned.length} pruned`,
    )
}

async function verifyGiteeRelease(tag, expectedAssetCountRaw) {
    releaseVersion(tag)
    const config = loadConfig({ requireToken: false })
    const token = config.allowPrivateVerify ? config.token : ''
    const expectedCount =
        expectedAssetCountRaw !== undefined
            ? Number(expectedAssetCountRaw)
            : null
    if (
        expectedCount !== null &&
        (!Number.isSafeInteger(expectedCount) || expectedCount < 0)
    ) {
        throw new Error(`Invalid expected asset count: ${expectedAssetCountRaw}`)
    }

    const release = await getGiteeReleaseByTag(config, tag, token)
    if (!release || !Number.isSafeInteger(release.id)) {
        throw new Error(`Gitee release ${tag} was not found in ${config.repoSlug}`)
    }
    const attachments = await listGiteeAttachments(config, release.id, token)
    if (expectedCount !== null) {
        if (attachments.length < expectedCount) {
            throw new Error(
                `Gitee release ${tag} has ${attachments.length} attachment(s), expected at least ${expectedCount}`,
            )
        }
    } else if (attachments.length === 0 && !String(release.body || '').includes(MIRROR_NOTES_START)) {
        throw new Error(`Gitee release ${tag} has no attachments and no mirror fallback links`)
    }
    console.log(
        `Verified Gitee release ${tag} in ${config.repoSlug} (${attachments.length} attachment(s))`,
    )
}

if (isMain(import.meta.url)) {
    const [command, tag, third] = process.argv.slice(2)
    if (tag && isExcludedRelease(tag)) {
        console.log(`Skipping temporary test release ${tag}`)
        process.exit(0)
    }
    if (command === 'finalize' && tag && third) {
        await finalizeGiteeRelease(tag, third)
    } else if (command === 'verify' && tag) {
        await verifyGiteeRelease(tag, third)
    } else {
        throw new Error(USAGE)
    }
}
