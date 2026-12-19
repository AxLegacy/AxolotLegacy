// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { Channel } from '@tauri-apps/api/core'
import { emit, listen } from '@tauri-apps/api/event'

import { invoke } from '@/helpers/invoke'

export type VpsAuthKind = 'password' | 'imported_key' | 'generated_key' | 'ssh_agent'

export type VpsKeepaliveBackend = 'tmux' | 'systemd_user' | 'screen' | 'none'

export type VpsConnectionState = 'disconnected' | 'connecting' | 'connected' | 'reconnecting'

export interface VpsNodeData {
    id: string
    name: string
    host: string
    port: number
    username: string
    authKind: VpsAuthKind
    hasPassphrase: boolean
    publicKeyOpenssh?: string
    arch?: string
    libc?: string
    osPrettyName?: string
    keepaliveBackend: VpsKeepaliveBackend
    connectionState: VpsConnectionState
    instanceCount: number
    createdAt: number
    updatedAt: number
}

export type VpsHostKeyStatus = 'trusted' | 'new_host' | 'mismatch'

export interface VpsHostKeyProbeResult {
    host: string
    port: number
    keyAlgorithm: string
    fingerprintSha256: string
    status: VpsHostKeyStatus
    expectedFingerprintSha256?: string
}

export interface VpsKeypairDraft {
    draftKeyId: string
    publicKeyOpenssh: string
    fingerprintSha256: string
    deployCommand: string
}

export interface VpsKeyInspection {
    keyAlgorithm: string
    encrypted: boolean
    publicKeyOpenssh?: string
    fingerprintSha256?: string
}

export type VpsAuthInput =
    | { kind: 'password'; password: string }
    | { kind: 'imported_key'; private_key_path: string; passphrase?: string }
    | { kind: 'generated_key'; draft_key_id: string }
    | { kind: 'ssh_agent' }

export interface VpsNodeCreateRequest {
    name: string
    host: string
    port: number
    username: string
    auth: VpsAuthInput
}

export interface VpsNodeUpdateRequest {
    nodeId: string
    name?: string
    host?: string
    port?: number
    username?: string
    auth?: VpsAuthInput
}

export interface VpsNodeMetrics {
    nodeId: string
    collectedAt: number
    cpuTotalPercent: number
    cpuMaxCorePercent: number
    cpuCoreCount: number
    memTotalBytes: number
    memUsedBytes: number
    swapTotalBytes: number
    swapUsedBytes: number
    diskMount: string
    diskTotalBytes: number
    diskAvailableBytes: number
    diskLowWarning: boolean
    netRxBytesPerSec: number
    netTxBytesPerSec: number
}

export type VpsRootDemoteAuthMode = 'ed25519_key' | 'random_password'

export interface VpsRootDemotePreflight {
    host: string
    port: number
    targetUsername: string
    userAlreadyExists: boolean
    selinuxEnforcing: boolean
    sshdConfigVerified?: boolean
    passwordAuthEnabled?: boolean
    hasAllowUsersRestriction: boolean
    hasAllowGroupsRestriction: boolean
    allowUsersLine?: string
    allowGroupsLine?: string
    canProceedWithoutSshdEdit: boolean
}

export interface VpsRootDemoteResult {
    node: VpsNodeData
    targetUsername: string
    authMode: VpsRootDemoteAuthMode
    selinuxRelabeled: boolean
    rootSessionWiped: boolean
}

export type VpsJavaVendor = 'temurin' | 'zulu' | 'dragonwell' | 'corretto' | 'graalvm' | 'semeru'

export interface VpsJavaRuntime {
    id: string
    nodeId: string
    javaPath: string
    version: string
    majorVersion: number
    vendor?: string
    arch?: string
    managedByAxolotl: boolean
    lastCheckedAt: number
}

export interface VpsJavaInstallRequest {
    nodeId: string
    vendor: VpsJavaVendor
    majorVersion: number
    mirrorUrl?: string
    preferLocalUpload?: boolean
    ignoreSpaceCheckFailure?: boolean
}

export type VpsInstanceStatus = 'stopped' | 'running' | 'crashed' | 'oom_killed'

export interface VpsInstanceData {
    id: string
    nodeId: string
    name: string
    jarName: string
    workDir: string
    serverType: string
    gameVersion: string
    loaderVersion?: string
    javaPath: string
    memoryMb: number
    jvmArgs: string[]
    port: number
    eulaAccepted: boolean
    createdAt: number
    updatedAt: number
}

export interface PackRepairSummary {
    missing: number
    total: number
}

export interface VpsInstanceCreateRequest {
    modpackPath?: string
    localPackDownload?: boolean
    nodeId: string
    name?: string
    serverType: string
    gameVersion: string
    loaderVersion?: string
    downloadUrl: string
    jarName: string
    expectedSha1?: string
    isInstaller?: boolean
    javaPath: string
    memoryMb: number
    jvmArgs?: string[]
    port: number
    eulaAccepted: boolean
}

export interface VpsInstanceUpdateRequest {
    instanceId: string
    name?: string
    javaPath?: string
    memoryMb?: number
    jvmArgs?: string[]
    port?: number
}

export interface VpsDiscoveredInstance {
    workDir: string
    suggestedName: string
    serverType: string
    gameVersion?: string
    jarCandidates: string[]
    suggestedJar: string
    port: number
    eulaAccepted: boolean
    writable: boolean
    alreadyManaged: boolean
    runningExternally: boolean
    detectedJavaPath?: string
    detectedMemoryMb?: number
    sourceHint: 'running_process' | 'axolotl_dir' | 'scan' | 'manual' | string
}

export interface VpsInstanceImportRequest {
    nodeId: string
    workDir: string
    name?: string
    serverType: string
    gameVersion: string
    loaderVersion?: string
    jarName: string
    javaPath: string
    memoryMb: number
    jvmArgs?: string[]
    port: number
}

export interface VpsInstanceMetrics {
    instanceId: string
    status: VpsInstanceStatus
    pid?: number
    rssBytes: number
    allocatedBytes: number
    lastExitCode?: number
    playersOnline?: number
    playersMax?: number
    pingMs?: number
    writable?: boolean
    externallyManaged?: boolean
    controllable?: boolean
    externalUnit?: string
}

export interface VpsPortCheckResult {
    host: string
    port: number
    reachable: boolean
    latencyMs?: number
    playersOnline?: number
    playersMax?: number
}

export interface VpsConsoleChunk {
    lines: string[]
    startOffset: number
    endOffset: number
    hasMoreHistory: boolean
    reset: boolean
}

export interface VpsJavaInstallProgressEvent {
    nodeId: string
    vendor: string
    majorVersion: number
    stage:
        | 'resolving'
        | 'checking_space'
        | 'package_manager'
        | 'downloading'
        | 'uploading'
        | 'extracting'
        | 'done'
        | 'failed'
    downloadedBytes: number
    totalBytes?: number | null
    speedBytesPerSec?: number | null
}

export function listenVpsJavaProgress(
    handler: (event: VpsJavaInstallProgressEvent) => void,
): Promise<() => void> {
    return listen<VpsJavaInstallProgressEvent>('vps:java_progress', (ev) => {
        handler(ev.payload)
    })
}

export interface VpsModEntry {
    filename: string
    enabled: boolean
    sizeBytes: number
    modifiedAt?: number
}

export interface VpsConsoleLogEvent {
    instanceId: string
    lines: string[]
    reset: boolean
    ended: boolean
    startOffset?: number
    endOffset?: number
    hasMoreHistory?: boolean
}

export interface VpsPropertiesDocument {
    exists: boolean
    content: string
}

export type VpsContentKind = 'mod' | 'datapack' | 'world'

export interface VpsContentInstallRequest {
    instanceId: string
    kind: VpsContentKind
    downloadUrl: string
    fileName: string
    title?: string
    sha1?: string
    sha256?: string
    sha512?: string
    sizeBytes?: number
    activateWorld?: boolean
}

export interface VpsContentInstallResult {
    kind: VpsContentKind
    fileName: string
    remotePath: string
    sizeBytes: number
    worldName?: string
    activatedWorld: boolean
}

export interface VpsContentInstallProgressEvent {
    instanceId: string
    kind: VpsContentKind
    fileName: string
    stage: 'downloading' | 'preparing' | 'uploading' | 'extracting' | 'done' | 'failed'
    downloadedBytes: number
    totalBytes?: number | null
}

export interface VpsWorldEntry {
    name: string
    active: boolean
    datapackCount: number
    modifiedAt?: number
}

export interface VpsFileEntry {
    name: string
    type: 'file' | 'directory'
    path: string
    sizeBytes?: number
    modifiedAt?: number
}

export function listenVpsContentProgress(
    handler: (event: VpsContentInstallProgressEvent) => void,
): Promise<() => void> {
    return listen<VpsContentInstallProgressEvent>('vps:content_progress', (ev) => {
        handler(ev.payload)
    })
}

export function listenVpsConsoleLog(
    handler: (event: VpsConsoleLogEvent) => void,
): Promise<() => void> {
    return listen<VpsConsoleLogEvent>('vps:console_log', (ev) => {
        handler(ev.payload)
    })
}

export type VpsDiskSpaceError =
    | { kind: 'check_failed'; reason: 'MKDIR_FAILED' | 'DF_FAILED' | 'PARSE_FAILED' }
    | { kind: 'insufficient'; availableMib: number; requiredMib: number }

export function parseVpsDiskSpaceError(rawMessage: string): VpsDiskSpaceError | null {
    const checkMatch = rawMessage.match(
        /VPS_DISK_SPACE_CHECK_FAILED:(MKDIR_FAILED|DF_FAILED|PARSE_FAILED):/,
    )
    if (checkMatch) {
        return {
            kind: 'check_failed',
            reason: checkMatch[1] as 'MKDIR_FAILED' | 'DF_FAILED' | 'PARSE_FAILED',
        }
    }
    const lowMatch = rawMessage.match(/VPS_DISK_SPACE_INSUFFICIENT:(\d+):(\d+):/)
    if (lowMatch) {
        return {
            kind: 'insufficient',
            availableMib: Number.parseInt(lowMatch[1], 10),
            requiredMib: Number.parseInt(lowMatch[2], 10),
        }
    }
    return null
}

export const vpsApi = {
    listNodes: (): Promise<VpsNodeData[]> => invoke('plugin:vps|vps_node_list'),

    getNode: (nodeId: string): Promise<VpsNodeData> =>
        invoke('plugin:vps|vps_node_get', { nodeId }),

    probeHostKey: (host: string, port: number): Promise<VpsHostKeyProbeResult> =>
        invoke('plugin:vps|vps_probe_host_key', { host, port }),

    trustHostKey: (
        host: string,
        port: number,
        keyAlgorithm: string,
        fingerprintSha256: string,
        allowReplaceMismatch = false,
    ): Promise<void> =>
        invoke('plugin:vps|vps_trust_host_key', {
            host,
            port,
            keyAlgorithm,
            fingerprintSha256,
            allowReplaceMismatch,
        }),

    generateKeypair: (): Promise<VpsKeypairDraft> => invoke('plugin:vps|vps_generate_keypair'),

    discardKeypairDraft: (draftKeyId: string): Promise<void> =>
        invoke('plugin:vps|vps_discard_keypair_draft', { draftKeyId }),

    inspectPrivateKeyFile: (path: string): Promise<VpsKeyInspection> =>
        invoke('plugin:vps|vps_inspect_private_key_file', { path }),

    testAndSaveNode: (request: VpsNodeCreateRequest): Promise<VpsNodeData> =>
        invoke('plugin:vps|vps_node_test_and_save', { request }),

    updateNode: (request: VpsNodeUpdateRequest): Promise<VpsNodeData> =>
        invoke('plugin:vps|vps_node_update', { request }),

    deleteNode: (nodeId: string): Promise<void> => invoke('plugin:vps|vps_node_delete', { nodeId }),

    connectNode: (nodeId: string): Promise<VpsNodeData> =>
        invoke('plugin:vps|vps_node_connect', { nodeId }),

    disconnectNode: (nodeId: string): Promise<void> =>
        invoke('plugin:vps|vps_node_disconnect', { nodeId }),

    getNodeMetrics: (nodeId: string): Promise<VpsNodeMetrics> =>
        invoke('plugin:vps|vps_node_metrics_snapshot', { nodeId }),

    rootDemotePreflight: (
        host: string,
        port: number,
        rootAuth: VpsAuthInput,
        targetUsername: string,
    ): Promise<VpsRootDemotePreflight> =>
        invoke('plugin:vps|vps_root_demote_preflight', {
            host,
            port,
            rootAuth,
            targetUsername,
        }),

    rootDemoteExecute: (
        nodeName: string,
        host: string,
        port: number,
        rootAuth: VpsAuthInput,
        targetUsername: string,
        authMode: VpsRootDemoteAuthMode = 'ed25519_key',
    ): Promise<VpsRootDemoteResult> =>
        invoke('plugin:vps|vps_root_demote_execute', {
            nodeName,
            host,
            port,
            rootAuth,
            targetUsername,
            authMode,
        }),

    listJava: (nodeId: string): Promise<VpsJavaRuntime[]> =>
        invoke('plugin:vps|vps_java_list', { nodeId }),

    detectJava: (nodeId: string): Promise<VpsJavaRuntime[]> =>
        invoke('plugin:vps|vps_java_detect', { nodeId }),

    installJava: (request: VpsJavaInstallRequest): Promise<VpsJavaRuntime> =>
        invoke('plugin:vps|vps_java_install', { request }),

    listInstances: (nodeId: string): Promise<VpsInstanceData[]> =>
        invoke('plugin:vps|vps_instance_list', { nodeId }),

    getInstance: (instanceId: string): Promise<VpsInstanceData> =>
        invoke('plugin:vps|vps_instance_get', { instanceId }),

    createInstance: (
        request: VpsInstanceCreateRequest,
        confirmRepair?: (details: string, summary: PackRepairSummary) => Promise<boolean>,
        onResourceProgress?: (line: string) => void,
    ): Promise<VpsInstanceData> => {
        const onProgress = onResourceProgress ? new Channel<string>() : undefined
        if (onProgress && onResourceProgress) onProgress.onmessage = onResourceProgress
        if (!confirmRepair) return invoke('plugin:vps|vps_instance_create', { request, onProgress })
        const onMissing = new Channel<[string, number, number, string]>()
        onMissing.onmessage = async ([event, missing, total, details]) => {
            const accepted = await confirmRepair(details, { missing, total }).catch(() => false)
            await emit(event, accepted)
        }
        return invoke('plugin:vps|vps_instance_create', { request, onMissing, onProgress })
    },

    scanInstances: (nodeId: string, customPaths?: string[]): Promise<VpsDiscoveredInstance[]> =>
        invoke('plugin:vps|vps_instances_scan', { nodeId, customPaths }),

    importInstance: (request: VpsInstanceImportRequest): Promise<VpsInstanceData> =>
        invoke('plugin:vps|vps_instance_import', { request }),

    updateInstance: (request: VpsInstanceUpdateRequest): Promise<VpsInstanceData> =>
        invoke('plugin:vps|vps_instance_update', { request }),

    deleteInstance: (instanceId: string, deleteRemoteFiles = false): Promise<void> =>
        invoke('plugin:vps|vps_instance_delete', { instanceId, deleteRemoteFiles }),

    unmanageInstance: (instanceId: string): Promise<void> =>
        invoke('plugin:vps|vps_instance_delete', { instanceId, deleteRemoteFiles: false }),

    destroyInstance: (instanceId: string): Promise<void> =>
        invoke('plugin:vps|vps_instance_delete', { instanceId, deleteRemoteFiles: true }),

    startInstance: (instanceId: string): Promise<void> =>
        invoke('plugin:vps|vps_instance_start', { instanceId }),

    stopInstance: (instanceId: string): Promise<void> =>
        invoke('plugin:vps|vps_instance_stop', { instanceId }),

    killInstance: (instanceId: string): Promise<void> =>
        invoke('plugin:vps|vps_instance_kill', { instanceId }),

    restartInstance: (instanceId: string): Promise<void> =>
        invoke('plugin:vps|vps_instance_restart', { instanceId }),

    readInstanceProperties: (instanceId: string): Promise<VpsPropertiesDocument> =>
        invoke('plugin:vps|vps_instance_read_properties', { instanceId }),

    writeInstanceProperties: (instanceId: string, content: string): Promise<VpsInstanceData> =>
        invoke('plugin:vps|vps_instance_write_properties', { instanceId, content }),

    getInstanceMetrics: (instanceId: string): Promise<VpsInstanceMetrics> =>
        invoke('plugin:vps|vps_instance_metrics_snapshot', { instanceId }),

    checkInstancePort: (instanceId: string): Promise<VpsPortCheckResult> =>
        invoke('plugin:vps|vps_instance_check_port', { instanceId }),

    consoleReadTail: (instanceId: string, tailLines = 500): Promise<VpsConsoleChunk> =>
        invoke('plugin:vps|vps_console_read_tail', { instanceId, tailLines }),

    consolePollDelta: (instanceId: string, fromOffset: number): Promise<VpsConsoleChunk> =>
        invoke('plugin:vps|vps_console_poll_delta', { instanceId, fromOffset }),

    consoleLoadOlder: (instanceId: string, beforeOffset: number): Promise<VpsConsoleChunk> =>
        invoke('plugin:vps|vps_console_load_older', { instanceId, beforeOffset }),

    consoleSendCommand: (instanceId: string, command: string): Promise<void> =>
        invoke('plugin:vps|vps_console_send_command', { instanceId, command }),

    consoleExportSanitized: (instanceId: string): Promise<string> =>
        invoke('plugin:vps|vps_console_export_sanitized', { instanceId }),

    consoleStreamStart: (instanceId: string, lease: string): Promise<void> =>
        invoke('plugin:vps|vps_console_stream_start', { instanceId, lease }),

    consoleStreamStop: (instanceId: string, lease: string): Promise<void> =>
        invoke('plugin:vps|vps_console_stream_stop', { instanceId, lease }),

    listMods: (instanceId: string): Promise<VpsModEntry[]> =>
        invoke('plugin:vps|vps_mods_list', { instanceId }),

    toggleMod: (instanceId: string, filename: string, enable: boolean): Promise<VpsModEntry> =>
        invoke('plugin:vps|vps_mods_toggle', { instanceId, filename, enable }),

    uploadMods: (instanceId: string, localPaths: string[]): Promise<VpsModEntry[]> =>
        invoke('plugin:vps|vps_mods_upload', { instanceId, localPaths }),

    deleteMod: (instanceId: string, filename: string): Promise<void> =>
        invoke('plugin:vps|vps_mods_delete', { instanceId, filename }),

    installCommunityContent: (
        request: VpsContentInstallRequest,
    ): Promise<VpsContentInstallResult> => invoke('plugin:vps|vps_content_install', { request }),

    listDatapacks: (instanceId: string): Promise<VpsModEntry[]> =>
        invoke('plugin:vps|vps_datapacks_list', { instanceId }),

    toggleDatapack: (instanceId: string, filename: string, enable: boolean): Promise<VpsModEntry> =>
        invoke('plugin:vps|vps_datapacks_toggle', { instanceId, filename, enable }),

    uploadDatapacks: (instanceId: string, localPaths: string[]): Promise<VpsModEntry[]> =>
        invoke('plugin:vps|vps_datapacks_upload', { instanceId, localPaths }),

    deleteDatapack: (instanceId: string, filename: string): Promise<void> =>
        invoke('plugin:vps|vps_datapacks_delete', { instanceId, filename }),

    listWorlds: (instanceId: string): Promise<VpsWorldEntry[]> =>
        invoke('plugin:vps|vps_worlds_list', { instanceId }),

    activateWorld: (instanceId: string, worldName: string): Promise<VpsInstanceData> =>
        invoke('plugin:vps|vps_worlds_activate', { instanceId, worldName }),

    deleteWorld: (instanceId: string, worldName: string): Promise<void> =>
        invoke('plugin:vps|vps_worlds_delete', { instanceId, worldName }),

    listInstanceFiles: (instanceId: string, relativePath = ''): Promise<VpsFileEntry[]> =>
        invoke('plugin:vps|vps_files_list', { instanceId, relativePath }),

    readInstanceTextFile: (instanceId: string, relativePath: string): Promise<string> =>
        invoke('plugin:vps|vps_files_read_text', { instanceId, relativePath }),

    writeInstanceTextFile: (
        instanceId: string,
        relativePath: string,
        content: string,
    ): Promise<void> =>
        invoke('plugin:vps|vps_files_write_text', { instanceId, relativePath, content }),

    createInstanceFile: (
        instanceId: string,
        relativePath: string,
        isDirectory: boolean,
    ): Promise<void> =>
        invoke('plugin:vps|vps_files_create', { instanceId, relativePath, isDirectory }),

    renameInstanceFile: (
        instanceId: string,
        oldRelativePath: string,
        newRelativePath: string,
    ): Promise<void> =>
        invoke('plugin:vps|vps_files_rename', {
            instanceId,
            oldRelativePath,
            newRelativePath,
        }),

    deleteInstanceFile: (
        instanceId: string,
        relativePath: string,
        recursive: boolean,
    ): Promise<void> =>
        invoke('plugin:vps|vps_files_delete', { instanceId, relativePath, recursive }),

    downloadInstanceFile: (
        instanceId: string,
        relativePath: string,
        localDestination: string,
    ): Promise<void> =>
        invoke('plugin:vps|vps_files_download', {
            instanceId,
            relativePath,
            localDestination,
        }),

    uploadInstanceFiles: (
        instanceId: string,
        relativeDir: string,
        localPaths: string[],
    ): Promise<VpsFileEntry[]> =>
        invoke('plugin:vps|vps_files_upload', {
            instanceId,
            relativeDir,
            localPaths,
        }),
}
