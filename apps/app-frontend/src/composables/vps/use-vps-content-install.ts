// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import type { BrowseInstallPreferences } from '@modrinth/ui'

import { createServerDownloadBridge } from '@/composables/server-download-bridge'
import {
    type ResourceArtifact,
    type ResourceRelease,
    resourceReleases,
    type SourceId,
    sourceResource,
} from '@/helpers/resources'
import {
    listenVpsContentProgress,
    vpsApi,
    type VpsContentInstallResult,
    type VpsContentKind,
    type VpsInstanceData,
} from '@/helpers/vps'
import type { DownloadManager } from '@/providers/download-manager'

export interface VpsCommunityProjectInput {
    provider: 'modrinth' | 'curseforge'
    projectId: string
    title: string
    iconUrl?: string | null
    kind: VpsContentKind
}

export type VpsCommunityInstallOutcome =
    | { status: 'installed'; result: VpsContentInstallResult }
    | { status: 'manual_download'; pageUrl: string; fileName?: string }
    | { status: 'no_compatible_version' }

const MOD_LOADERS = new Set(['fabric', 'forge', 'quilt', 'neoforge'])

function rankChannel(channel: string): number {
    if (channel === 'release') return 0
    if (channel === 'beta') return 1
    return 2
}

function isExpectedExtension(kind: VpsContentKind, fileName: string | null): boolean {
    if (!fileName) return false
    const lower = fileName.trim().toLowerCase()
    return kind === 'mod' ? lower.endsWith('.jar') : lower.endsWith('.zip')
}

function pickArtifact(release: ResourceRelease, kind: VpsContentKind): ResourceArtifact | null {
    const primary = release.artifacts.find(
        (a) =>
            a.role === 'primary' && a.available !== false && isExpectedExtension(kind, a.fileName),
    )
    if (primary) return primary

    const anyMatchingExt = release.artifacts.find(
        (a) => a.available !== false && isExpectedExtension(kind, a.fileName),
    )
    if (anyMatchingExt) return anyMatchingExt

    return (
        release.artifacts.find((a) => a.role === 'primary' && a.available !== false) ??
        release.artifacts.find((a) => a.available !== false) ??
        null
    )
}

async function resolveBestReleaseArtifact(
    source: SourceId,
    projectId: string,
    kind: VpsContentKind,
    targetGameVersions: string[],
    targetLoaders: string[],
): Promise<{ release: ResourceRelease; artifact: ResourceArtifact } | null> {
    const effectiveLoaders =
        kind === 'mod'
            ? targetLoaders.filter((l) => MOD_LOADERS.has(l.toLowerCase()))
            : kind === 'datapack' && source === 'modrinth'
              ? ['datapack']
              : []

    const requestTarget =
        source === 'curseforge'
            ? {
                  gameVersions: targetGameVersions.length === 1 ? targetGameVersions : [],
                  loaders: kind === 'mod' && effectiveLoaders.length === 1 ? effectiveLoaders : [],
                  channels: [],
              }
            : {
                  gameVersions: targetGameVersions,
                  loaders: effectiveLoaders,
                  channels: [],
              }

    const anyMatch = (selected: string[], values: string[]) =>
        selected.length === 0 || selected.some((v) => values.includes(v))

    let cursor: string | null = null
    const seen = new Set<string>()
    let preferred: { release: ResourceRelease; artifact: ResourceArtifact } | null = null

    do {
        const page = await resourceReleases(
            sourceResource(source, projectId),
            requestTarget,
            cursor,
        )
        for (const release of page.entries) {
            if (!anyMatch(targetGameVersions, release.compatibility.gameVersions)) continue
            if (kind === 'mod' && !anyMatch(effectiveLoaders, release.compatibility.loaders)) {
                continue
            }
            const artifact = pickArtifact(release, kind)
            if (!artifact) continue

            if (source !== 'modrinth') {
                return { release, artifact }
            }
            if (
                !preferred ||
                rankChannel(release.channel) < rankChannel(preferred.release.channel) ||
                (rankChannel(release.channel) === rankChannel(preferred.release.channel) &&
                    Date.parse(release.publishedAt ?? '') >
                        Date.parse(preferred.release.publishedAt ?? ''))
            ) {
                preferred = { release, artifact }
            }
        }

        if (
            preferred?.release.channel === 'release' ||
            !page.hasMore ||
            !page.cursor ||
            seen.has(page.cursor)
        ) {
            break
        }
        cursor = page.cursor
        seen.add(cursor)
    } while (cursor)

    return preferred
}

function extractHash(
    artifact: ResourceArtifact,
    algo: 'sha1' | 'sha256' | 'sha512',
): string | undefined {
    const found = artifact.integrity.hashes.find((h) => h.algorithm.toLowerCase() === algo)
    return found?.value
}

export async function installCommunityContentToVps(options: {
    vpsInstance: VpsInstanceData
    project: VpsCommunityProjectInput
    preferences?: BrowseInstallPreferences
    downloadManager?: DownloadManager | null
}): Promise<VpsCommunityInstallOutcome> {
    const { vpsInstance, project, preferences, downloadManager } = options
    const gameVersions = preferences?.gameVersions?.length
        ? preferences.gameVersions
        : vpsInstance.gameVersion
          ? [vpsInstance.gameVersion]
          : []
    const loaders = preferences?.loaders?.length
        ? preferences.loaders
        : MOD_LOADERS.has(vpsInstance.serverType)
          ? [vpsInstance.serverType]
          : []

    let match = await resolveBestReleaseArtifact(
        project.provider,
        project.projectId,
        project.kind,
        gameVersions,
        loaders,
    )
    // For worlds/maps, if no exact game version match is tagged on CurseForge,
    // fall back to the latest available release of the map.
    if (!match && project.kind === 'world' && gameVersions.length > 0) {
        match = await resolveBestReleaseArtifact(
            project.provider,
            project.projectId,
            project.kind,
            [],
            [],
        )
    }
    if (!match) {
        return { status: 'no_compatible_version' }
    }

    const { artifact } = match
    if (artifact.acquisition.kind === 'manualDownload') {
        return {
            status: 'manual_download',
            pageUrl: artifact.acquisition.pageUrl,
            fileName: artifact.fileName ?? undefined,
        }
    }
    if (artifact.acquisition.kind !== 'publicDownload' || artifact.acquisition.urls.length === 0) {
        return { status: 'no_compatible_version' }
    }

    const downloadUrl =
        artifact.acquisition.urls.find((u) => u.startsWith('https://')) ??
        artifact.acquisition.urls[0]
    const fileName =
        artifact.fileName ?? `${project.projectId}.${project.kind === 'mod' ? 'jar' : 'zip'}`

    const bridge = downloadManager
        ? createServerDownloadBridge(
              downloadManager,
              `vps-content:${vpsInstance.id}:${project.kind}:${project.projectId}:${Date.now()}`,
              {
                  title: `${project.title} → ${vpsInstance.name}`,
                  icon: project.iconUrl ?? null,
                  provider: project.provider === 'curseforge' ? 'curse_forge' : 'modrinth',
              },
          )
        : null

    let unlisten: (() => void) | null = null
    let lastDownloaded = 0
    let lastTotal: number | null = artifact.integrity.size ?? null

    try {
        if (bridge) {
            unlisten = await listenVpsContentProgress((ev) => {
                if (ev.instanceId !== vpsInstance.id || ev.fileName !== fileName) {
                    return
                }
                lastDownloaded = ev.downloadedBytes
                lastTotal = ev.totalBytes ?? lastTotal
                bridge.update(
                    {
                        downloaded: ev.downloadedBytes,
                        total: ev.totalBytes ?? lastTotal,
                    },
                    null,
                    null,
                )
            })
        }

        const result = await vpsApi.installCommunityContent({
            instanceId: vpsInstance.id,
            kind: project.kind,
            downloadUrl,
            fileName,
            title: project.title,
            sha1: extractHash(artifact, 'sha1'),
            sha256: extractHash(artifact, 'sha256'),
            sha512: extractHash(artifact, 'sha512'),
            sizeBytes: artifact.integrity.size ?? undefined,
            activateWorld: project.kind === 'world',
        })
        bridge?.complete(true, {
            downloaded: lastTotal ?? result.sizeBytes,
            total: lastTotal ?? result.sizeBytes,
        })
        return { status: 'installed', result }
    } catch (error) {
        bridge?.complete(false, {
            downloaded: lastDownloaded,
            total: lastTotal,
        })
        throw error
    } finally {
        unlisten?.()
    }
}
