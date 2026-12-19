// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { RefreshCwIcon } from '@modrinth/assets'
import {
    type FabricInstallerVersionsResponse,
    fabricInstallerVersionsUrl,
    latestStablePaperBuild,
    type PaperBuildsResponse,
    paperBuildsUrl,
    requiredJavaMajorVersion,
    SERVER_TYPES,
} from '@modrinth/server'
import {
    createContext,
    defineMessages,
    type MultiStageModal,
    type StageConfigInput,
    useVIntl,
} from '@modrinth/ui'
import { fetch as tauriFetch } from '@tauri-apps/plugin-http'
import { computed, markRaw, type Ref, ref, watch } from 'vue'
import type { ComponentExposed } from 'vue-component-type-helpers'

import {
    type CreateServerFlowContext,
    createServerVersionSelection,
    type InstallPhase,
    type JavaSelection,
} from '@/components/multiplayer/servers/create-server-flow'
import {
    fetchJson,
    javaMajorFromVersion,
    resolveServerLauncher,
    toErrorMessage,
} from '@/components/multiplayer/servers/server-flow-utils'
import InstallStage from '@/components/multiplayer/servers/stages/InstallStage.vue'
import TypeStage from '@/components/multiplayer/servers/stages/TypeStage.vue'
import { createServerDownloadBridge } from '@/composables/server-download-bridge'
import { resolveForgeBuild } from '@/composables/server-install'
import { errorText } from '@/helpers/error-text'
import { type LocalServerPack, type ServerManifestData, servers } from '@/helpers/servers'
import {
    listenVpsJavaProgress,
    type PackRepairSummary,
    parseVpsDiskSpaceError,
    vpsApi,
    type VpsInstanceCreateRequest,
    type VpsInstanceData,
    type VpsJavaRuntime,
} from '@/helpers/vps'
import { formatVpsActionError } from '@/helpers/vps-errors'
import { injectDownloadManager } from '@/providers/download-manager'

import VpsSetupStage from './VpsSetupStage.vue'

export type VpsSpaceFailureReason = 'MKDIR_FAILED' | 'DF_FAILED' | 'PARSE_FAILED'

export interface VpsCreateServerFlowOptions {
    modal: Ref<ComponentExposed<typeof MultiStageModal> | null>
    nodeId: Ref<string>
    runtimes: Ref<VpsJavaRuntime[]>
    pack?: LocalServerPack
    confirmLocalDownload: (error: string, summary?: PackRepairSummary) => Promise<boolean>
    hostMaxMemoryMb: Ref<number | undefined>
    onRuntimesUpdated: (runtimes: VpsJavaRuntime[]) => void
}

export interface VpsCreateServerFlowContext extends CreateServerFlowContext<VpsCreateServerFlowContext> {
    runtimes: Ref<VpsJavaRuntime[]>
    port: Ref<string>
    eulaAccepted: Ref<boolean>
    installingJava: Ref<boolean>
    javaInstallError: Ref<string | null>
    spaceCheckFailureReason: Ref<VpsSpaceFailureReason | null>
    showSpaceConfirmModal: Ref<boolean>
    createdInstance: Ref<VpsInstanceData | null>
    canContinueFromSetup: Ref<boolean>
    quickInstallJava: (ignoreSpaceCheckFailure?: boolean) => Promise<void>
}

export const [injectVpsCreateServerFlow, provideVpsCreateServerFlow] =
    createContext<VpsCreateServerFlowContext>('VpsCreateServerFlow')

export async function createWithPackFallback(
    request: VpsInstanceCreateRequest,
    confirm: (error: string, summary?: PackRepairSummary) => Promise<boolean>,
    onProgress?: (line: string) => void,
): Promise<VpsInstanceData> {
    if (!request.modpackPath || request.localPackDownload) {
        return vpsApi.createInstance(request, undefined, onProgress)
    }
    let declined = false
    try {
        return await vpsApi.createInstance(
            request,
            async (details, summary) => {
                declined = true
                const accepted = await confirm(details, summary)
                declined = !accepted
                return accepted
            },
            onProgress,
        )
    } catch (error) {
        if (declined || !(await confirm(toErrorMessage(error)))) throw error
        return vpsApi.createInstance({ ...request, localPackDownload: true }, undefined, onProgress)
    }
}

async function fetchMavenChecksum(jarUrl: string): Promise<string | undefined> {
    const candidates: Array<{ suffix: string; prefix: 'sha256' | 'sha1'; regex: RegExp }> = [
        { suffix: '.sha256', prefix: 'sha256', regex: /^[0-9a-f]{64}$/i },
        { suffix: '.sha1', prefix: 'sha1', regex: /^[0-9a-f]{40}$/i },
    ]
    for (const candidate of candidates) {
        try {
            const response = await tauriFetch(`${jarUrl}${candidate.suffix}`)
            if (!response.ok) continue
            const text = (await response.text()).trim()
            const digest = text.split(/\s+/)[0]
            if (digest && candidate.regex.test(digest)) {
                return candidate.prefix === 'sha256'
                    ? `sha256:${digest.toLowerCase()}`
                    : digest.toLowerCase()
            }
        } catch {
            // Try the next checksum algorithm suffix.
        }
    }
    return undefined
}

export function createVpsCreateServerFlowContext(
    options: VpsCreateServerFlowOptions,
): VpsCreateServerFlowContext {
    const { modal, nodeId, runtimes, hostMaxMemoryMb, onRuntimesUpdated } = options
    const { formatMessage } = useVIntl()

    let downloadManager: ReturnType<typeof injectDownloadManager> | null = null
    try {
        downloadManager = injectDownloadManager()
    } catch {
        // Not inside a provider tree — remote server downloads will not appear in sidebar.
    }

    const wizardMessages = defineMessages({
        typeStageTitle: { id: 'app.servers.wizard.type-title', defaultMessage: 'Server type' },
        setupStageTitle: { id: 'app.servers.wizard.setup-title', defaultMessage: 'Setup' },
        installStageTitle: { id: 'app.servers.wizard.install-title', defaultMessage: 'Install' },
        next: { id: 'app.servers.wizard.next', defaultMessage: 'Next' },
        retry: { id: 'app.servers.wizard.retry', defaultMessage: 'Retry' },
        finish: { id: 'app.servers.wizard.finish', defaultMessage: 'Finish' },
        javaTooOld: {
            id: 'app.servers.wizard.java-too-old',
            defaultMessage:
                'Java {selected} cannot run this game version; Java {required} or newer is required.',
        },
        fabricInstallerUnavailable: {
            id: 'app.vps.create-instance.fabric-installer-unavailable',
            defaultMessage: 'No stable Fabric installer is available.',
        },
        checksumUnavailable: {
            id: 'app.vps.create-instance.checksum-unavailable',
            defaultMessage:
                'The download source did not provide a verifiable checksum for {type} {version}.',
        },
        insufficientSpaceError: {
            id: 'app.vps.java.space-insufficient',
            defaultMessage:
                'Insufficient VPS disk space for the JDK: {available} MiB available, approximately {required} MiB required.',
        },
    })

    const {
        serverType,
        availableGameVersions,
        selectedGameVersion,
        showSnapshots,
        loaderVersions,
        selectedLoaderVersion,
        isVersionsLoading,
        versionsError,
        needsLoaderVersion,
        typeSupported,
        canContinueFromType,
        loadVersions,
        loadLoaderVersions,
        resetVersions,
    } = createServerVersionSelection()

    const name = ref('')
    const selectedJava = ref<JavaSelection>({ path: '', version: '' })
    const memoryMb = ref(2048)
    const maxMemoryMb = computed(() => {
        const host = hostMaxMemoryMb.value
        if (!host || !Number.isFinite(host) || host < 1024) return 16384
        return Math.max(1024, Math.floor(host / 512) * 512)
    })
    const port = ref('25565')
    const eulaAccepted = ref(true)

    const installingJava = ref(false)
    const javaInstallError = ref<string | null>(null)
    const spaceCheckFailureReason = ref<VpsSpaceFailureReason | null>(null)
    const showSpaceConfirmModal = ref(false)

    const installPhase = ref<InstallPhase>('idle')
    const downloadProgress = ref<{ downloaded: number; total: number | null } | null>(null)
    const installLog = ref<string[]>([])
    const installError = ref<string | null>(null)
    const eulaText = ref('')
    const createdServer = ref<ServerManifestData | null>(null)
    const createdInstance = ref<VpsInstanceData | null>(null)
    const showEulaModal = ref(false)
    let activeInstallRunId = 0

    function pickBestRemoteJava() {
        const required = requiredJavaMajorVersion(selectedGameVersion.value || '1.21')
        const current = runtimes.value.find((rt) => rt.javaPath === selectedJava.value.path)
        if (current && current.majorVersion >= required) {
            selectedJava.value = { path: current.javaPath, version: current.version }
            return
        }
        const match =
            runtimes.value.find((rt) => rt.majorVersion === required) ??
            runtimes.value.find((rt) => rt.majorVersion >= required) ??
            runtimes.value[0]
        selectedJava.value = match
            ? { path: match.javaPath, version: match.version }
            : { path: '', version: '' }
    }

    async function loadDefaultJava() {
        pickBestRemoteJava()
    }

    watch(runtimes, () => {
        if (!selectedJava.value.path) pickBestRemoteJava()
    })

    async function quickInstallJava(ignoreSpaceCheckFailure = false) {
        if (installingJava.value) return
        installingJava.value = true
        javaInstallError.value = null
        const snapNodeId = nodeId.value
        const snapVendor = 'temurin' as const
        const major = requiredJavaMajorVersion(selectedGameVersion.value || '1.21')
        const jobId = `vps-jdk-quick-${snapNodeId}-${major}-${Date.now()}`
        const bridge = downloadManager
            ? createServerDownloadBridge(downloadManager, jobId, {
                  title: `JDK ${major} (Eclipse Temurin) · VPS`,
                  icon: null,
                  provider: 'minecraft',
              })
            : null
        let lastDownloaded = 0
        let lastTotal: number | null = null
        let unlisten: (() => void) | null = null
        try {
            unlisten = await listenVpsJavaProgress((ev) => {
                if (
                    ev.nodeId !== snapNodeId ||
                    ev.vendor !== snapVendor ||
                    ev.majorVersion !== major
                ) {
                    return
                }
                const total = ev.totalBytes ?? null
                lastDownloaded = ev.downloadedBytes
                lastTotal = total
                const speed = ev.speedBytesPerSec ?? null
                const eta =
                    speed && speed > 0 && total && total > ev.downloadedBytes
                        ? Math.round((total - ev.downloadedBytes) / speed)
                        : null
                bridge?.update({ downloaded: ev.downloadedBytes, total }, speed, eta)
            })
            const installed = await vpsApi.installJava({
                nodeId: snapNodeId,
                vendor: snapVendor,
                majorVersion: major,
                ignoreSpaceCheckFailure,
            })
            bridge?.complete(true, {
                downloaded: lastTotal ?? lastDownloaded,
                total: lastTotal,
            })
            const updated = await vpsApi.listJava(snapNodeId)
            onRuntimesUpdated(updated)
            selectedJava.value = { path: installed.javaPath, version: installed.version }
        } catch (error) {
            bridge?.complete(false, {
                downloaded: lastDownloaded,
                total: lastTotal,
            })
            const raw = errorText(error)
            const parsed = parseVpsDiskSpaceError(raw)
            if (parsed?.kind === 'check_failed') {
                spaceCheckFailureReason.value = parsed.reason
                showSpaceConfirmModal.value = true
            } else if (parsed?.kind === 'insufficient') {
                javaInstallError.value = formatMessage(wizardMessages.insufficientSpaceError, {
                    available: parsed.availableMib,
                    required: parsed.requiredMib,
                })
            } else {
                javaInstallError.value = formatVpsActionError(error, formatMessage)
            }
        } finally {
            unlisten?.()
            installingJava.value = false
        }
    }

    function appendLog(line: string) {
        installLog.value.push(line)
        if (installLog.value.length > 500) {
            installLog.value.splice(0, installLog.value.length - 500)
        }
    }

    async function beginInstall() {
        if (
            installPhase.value === 'preparing' ||
            installPhase.value === 'downloading' ||
            installPhase.value === 'first-run'
        ) {
            return
        }
        const runId = ++activeInstallRunId
        const isCurrentRun = () => runId === activeInstallRunId
        const appendRunLog = (line: string) => {
            if (isCurrentRun()) appendLog(line)
        }

        // Snapshot all wizard parameters before the first await so reopening or
        // resetting the wizard can never mix parameters across runs.
        const snapNodeId = nodeId.value
        const snapName = name.value.trim()
        const snapType = serverType.value
        const snapGameVersion = selectedGameVersion.value
        const snapLoaderVersion = selectedLoaderVersion.value || undefined
        const snapJavaPath = selectedJava.value.path
        const snapJavaVersion = selectedJava.value.version
        const snapRuntimes = [...runtimes.value]
        const snapMemoryMb = memoryMb.value
        const snapPort = Number.parseInt(port.value, 10)
        const snapEulaAccepted = eulaAccepted.value

        installPhase.value = 'preparing'
        installError.value = null
        installLog.value = []
        downloadProgress.value = null
        createdInstance.value = null

        const jobId = `vps-server-${snapNodeId}-${Date.now()}`
        const bridge = downloadManager
            ? createServerDownloadBridge(downloadManager, jobId, {
                  title: `${snapName || `${snapType}-${snapGameVersion}`} · VPS`,
                  icon: null,
                  provider: 'minecraft',
              })
            : null

        try {
            const gameVersion = snapGameVersion
            const requiredJava = requiredJavaMajorVersion(gameVersion)
            const selectedRuntime = snapRuntimes.find((rt) => rt.javaPath === snapJavaPath)
            const selectedMajor =
                selectedRuntime?.majorVersion ?? javaMajorFromVersion(snapJavaVersion)
            if (selectedMajor !== null && selectedMajor < requiredJava) {
                throw new Error(
                    formatMessage(wizardMessages.javaTooOld, {
                        selected: selectedMajor,
                        required: requiredJava,
                    }),
                )
            }

            const type = snapType
            let downloadUrl = ''
            let jarName = `${type}-${gameVersion}.jar`
            let expectedSha1: string | undefined
            let isInstaller = false
            let resolvedLoader = snapLoaderVersion

            appendRunLog(`Resolving ${SERVER_TYPES[type].label} ${gameVersion}...`)

            if (type === 'fabric') {
                const installers = await fetchJson<FabricInstallerVersionsResponse[]>(
                    fabricInstallerVersionsUrl(),
                )
                const version = installers.find((installer) => installer.stable)?.version
                if (!version)
                    throw new Error(formatMessage(wizardMessages.fabricInstallerUnavailable))
                jarName = `fabric-installer-${version}.jar`
                downloadUrl = `https://maven.fabricmc.net/net/fabricmc/fabric-installer/${version}/${jarName}`
                expectedSha1 = await fetchMavenChecksum(downloadUrl)
                isInstaller = true
            } else if (type === 'forge' || type === 'neoforge') {
                const build =
                    type === 'forge' && !options.pack
                        ? await resolveForgeBuild(gameVersion)
                        : snapLoaderVersion
                if (!build)
                    throw new Error(
                        `Missing ${SERVER_TYPES[type].label} version for Minecraft ${gameVersion}`,
                    )
                resolvedLoader = build
                const [url, filename] = await servers.resolveInstaller(type, gameVersion, build)
                jarName = filename
                downloadUrl = url
                expectedSha1 = await fetchMavenChecksum(downloadUrl)
                isInstaller = true
            } else if (type === 'paper') {
                const builds = await fetchJson<PaperBuildsResponse>(paperBuildsUrl(gameVersion))
                const build = latestStablePaperBuild(builds)
                const download = build?.downloads['server:default']
                if (!download) {
                    throw new Error(`No stable Paper build available for ${gameVersion}`)
                }
                downloadUrl = download.url
                jarName = 'server.jar'
                expectedSha1 = download.checksums?.sha256
                    ? `sha256:${download.checksums.sha256.toLowerCase()}`
                    : undefined
            } else {
                const resolved = await resolveServerLauncher(type, gameVersion, resolvedLoader)
                if (!resolved) {
                    throw new Error(`No server launcher available for ${type} on ${gameVersion}`)
                }
                downloadUrl = resolved.url
                jarName = resolved.filename
                expectedSha1 = resolved.sha1
            }

            if (!expectedSha1) {
                throw new Error(
                    formatMessage(wizardMessages.checksumUnavailable, {
                        type: SERVER_TYPES[type].label,
                        version: gameVersion,
                    }),
                )
            }

            if (isCurrentRun()) {
                installPhase.value = 'downloading'
            }

            const request: VpsInstanceCreateRequest = {
                modpackPath: options.pack?.path,
                nodeId: snapNodeId,
                name: snapName || undefined,
                serverType: type,
                gameVersion,
                loaderVersion: resolvedLoader,
                downloadUrl,
                jarName,
                expectedSha1,
                isInstaller,
                javaPath: snapJavaPath,
                memoryMb: snapMemoryMb,
                port: snapPort,
                eulaAccepted: snapEulaAccepted,
            }
            const created = await createWithPackFallback(
                request,
                async (message, summary) => {
                    if (!isCurrentRun()) return false
                    appendRunLog(message)
                    const accepted = await options.confirmLocalDownload(message, summary)
                    if (!accepted || !isCurrentRun()) return false
                    appendRunLog(
                        summary
                            ? `Repairing ${summary.missing} of ${summary.total} files over SFTP...`
                            : 'Downloading the server pack locally and uploading it over SFTP...',
                    )
                    return true
                },
                appendRunLog,
            )

            bridge?.complete(true)
            if (isCurrentRun()) {
                createdInstance.value = created
                appendLog(`Deployed remote instance ${created.name} (${created.workDir})`)
                installPhase.value = 'done'
            }
        } catch (error) {
            const message = toErrorMessage(error)
            const failedPhase = installPhase.value
            bridge?.complete(false)
            if (isCurrentRun()) {
                appendLog(`Error (${failedPhase}): ${message}`)
                installError.value = message
                installPhase.value = 'error'
            }
        }
    }

    function retryInstall(): Promise<void> {
        installPhase.value = 'idle'
        return beginInstall()
    }

    async function acceptEula() {
        eulaAccepted.value = true
        showEulaModal.value = false
    }

    function declineEula() {
        showEulaModal.value = false
        modal.value?.hide()
    }

    function reset() {
        activeInstallRunId += 1
        // A standalone catalog refresh would clear the pack's pinned loader on completion.
        const pack = options.pack
        if (pack) {
            serverType.value = pack.serverType
            selectedGameVersion.value = pack.gameVersion
            selectedLoaderVersion.value = pack.loaderVersion ?? ''
        } else {
            resetVersions()
        }
        name.value = pack?.name ?? ''
        selectedJava.value = { path: '', version: '' }
        memoryMb.value = Math.min(4096, maxMemoryMb.value)
        port.value = '25565'
        eulaAccepted.value = true
        javaInstallError.value = null
        spaceCheckFailureReason.value = null
        showSpaceConfirmModal.value = false
        installPhase.value = 'idle'
        installLog.value = []
        installError.value = null
        downloadProgress.value = null
        eulaText.value = ''
        createdServer.value = null
        createdInstance.value = null
        showEulaModal.value = false
    }

    const canContinueFromSetup = computed(() => {
        const parsedPort = Number.parseInt(port.value, 10)
        return (
            name.value.trim() !== '' &&
            selectedJava.value.path !== '' &&
            Number.isInteger(memoryMb.value) &&
            memoryMb.value >= 256 &&
            Number.isInteger(parsedPort) &&
            parsedPort >= 1 &&
            parsedPort <= 65535 &&
            eulaAccepted.value &&
            !installingJava.value
        )
    })

    const stageConfigs: StageConfigInput<VpsCreateServerFlowContext>[] = [
        {
            id: 'type',
            stageContent: markRaw(TypeStage),
            title: (ctx) => ctx.formatMessage(wizardMessages.typeStageTitle),
            cannotNavigateForward: (ctx) => !ctx.canContinueFromType.value,
            leftButtonConfig: () => null,
            rightButtonConfig: (ctx) => ({
                label: ctx.formatMessage(wizardMessages.next),
                color: 'brand',
                disabled: !ctx.canContinueFromType.value,
                onClick: () => ctx.modal.value?.nextStage(),
            }),
        },
        {
            id: 'setup',
            stageContent: markRaw(VpsSetupStage),
            title: (ctx) => ctx.formatMessage(wizardMessages.setupStageTitle),
            cannotNavigateForward: (ctx) => !ctx.canContinueFromSetup.value,
            leftButtonConfig: () => null,
            rightButtonConfig: (ctx) => ({
                label: ctx.formatMessage(wizardMessages.next),
                color: 'brand',
                disabled: !ctx.canContinueFromSetup.value,
                onClick: async () => {
                    await ctx.loadDefaultJava()
                    ctx.modal.value?.nextStage()
                },
            }),
        },
        {
            id: 'install',
            stageContent: markRaw(InstallStage),
            title: (ctx) => ctx.formatMessage(wizardMessages.installStageTitle),
            cannotNavigateForward: (ctx) => ctx.installPhase.value !== 'done',
            disableClose: (ctx) => ctx.installPhase.value === 'first-run',
            leftButtonConfig: () => null,
            rightButtonConfig: (ctx) => ({
                label: ctx.formatMessage(
                    ctx.installPhase.value === 'error'
                        ? wizardMessages.retry
                        : wizardMessages.finish,
                ),
                color: 'brand',
                icon: ctx.installPhase.value === 'error' ? RefreshCwIcon : null,
                iconPosition: 'after',
                disabled: ctx.installPhase.value !== 'done' && ctx.installPhase.value !== 'error',
                onClick: () => {
                    if (ctx.installPhase.value === 'error') {
                        void ctx.retryInstall()
                        return
                    }
                    ctx.modal.value?.hide()
                },
            }),
        },
    ]

    return {
        modal,
        stageConfigs,
        formatMessage,
        serverType,
        availableGameVersions,
        selectedGameVersion,
        showSnapshots,
        loaderVersions,
        selectedLoaderVersion,
        isVersionsLoading,
        versionsError,
        name,
        selectedJava,
        memoryMb,
        maxMemoryMb,
        installPhase,
        downloadProgress,
        showLiveInstallLog: true,
        installLog,
        installError,
        eulaText,
        createdServer,
        createdInstance,
        showEulaModal,
        needsLoaderVersion,
        typeSupported,
        canContinueFromType,
        canContinueFromSetup,
        runtimes,
        port,
        eulaAccepted,
        installingJava,
        javaInstallError,
        spaceCheckFailureReason,
        showSpaceConfirmModal,
        loadVersions,
        loadLoaderVersions,
        loadDefaultJava,
        quickInstallJava,
        beginInstall,
        retryInstall,
        acceptEula,
        declineEula,
        reset,
    }
}
