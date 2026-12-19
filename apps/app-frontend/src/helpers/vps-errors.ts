// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { defineMessages, type MessageDescriptor } from '@modrinth/ui'

import { errorText } from '@/helpers/error-text'
import type { VpsInstanceMetrics } from '@/helpers/vps'

type FormatMessageFn = (
    descriptor: MessageDescriptor,
    values?: Record<string, string | number | boolean | null | undefined>,
) => string

export const vpsPermissionMessages = defineMessages({
    externalStopDeniedUnit: {
        id: 'app.vps.error.external-stop-denied-unit',
        defaultMessage:
            'This server is running externally under another user (PID {pid}, systemd service {unit}). The current SSH account cannot stop it — stop it on the server with "sudo systemctl stop {unit}" first.',
    },
    externalStopDeniedPid: {
        id: 'app.vps.error.external-stop-denied-pid',
        defaultMessage:
            'This server is running externally under another user (PID {pid}). The current SSH account does not have permission to stop it.',
    },
    externalKillDeniedUnit: {
        id: 'app.vps.error.external-kill-denied-unit',
        defaultMessage:
            'Cannot force-kill externally managed server (PID {pid}, systemd service {unit}) owned by another user. Stop it on the server with "sudo systemctl stop {unit}".',
    },
    externalKillDeniedPid: {
        id: 'app.vps.error.external-kill-denied-pid',
        defaultMessage:
            'Cannot force-kill externally running server (PID {pid}) owned by another user.',
    },
    readonlyStartDenied: {
        id: 'app.vps.error.readonly-start-denied',
        defaultMessage:
            'The current SSH account does not have write permission to "{dir}", so Axolotl cannot start this server.',
    },
    alreadyRunningExternal: {
        id: 'app.vps.error.already-running-external',
        defaultMessage:
            'A Java server process (PID {pid}) is already running in "{dir}". Stop it before starting via Axolotl.',
    },
    externalConsoleReadonly: {
        id: 'app.vps.error.external-console-readonly',
        defaultMessage:
            'This server was started externally without an Axolotl input pipe. Console viewing is read-only until the server is started by Axolotl.',
    },
    noPermissionTitle: {
        id: 'app.vps.error.no-permission-title',
        defaultMessage: 'Read-only external instance',
    },
    invalidUsernamePosix: {
        id: 'app.vps.error.invalid-username-posix',
        defaultMessage:
            "Username must match POSIX format: lowercase letters, digits, '_' or '-', starting with a letter or '_' (max 32 chars).",
    },
    demoteUsernameRoot: {
        id: 'app.vps.error.demote-username-root',
        defaultMessage: 'Target username cannot be "root".',
    },
    invalidHostLength: {
        id: 'app.vps.error.invalid-host-length',
        defaultMessage: 'Host / IP address must be between 1 and 255 characters.',
    },
    invalidHostChars: {
        id: 'app.vps.error.invalid-host-chars',
        defaultMessage: 'Host / IP address contains invalid characters.',
    },
    nodeNameEmpty: {
        id: 'app.vps.error.node-name-empty',
        defaultMessage: 'Display name cannot be empty.',
    },
    invalidPortRange: {
        id: 'app.vps.error.invalid-port-range',
        defaultMessage: 'Port must be between 1 and 65535.',
    },
    demoteTargetPrivileged: {
        id: 'app.vps.error.demote-target-privileged',
        defaultMessage:
            'Refused to use "{username}": this account has privileged UID/group membership or sudo access on the server. Check /etc/sudoers and default user groups, or try a different username.',
    },
    demoteTargetPrivilegedGeneric: {
        id: 'app.vps.error.demote-target-privileged-generic',
        defaultMessage:
            'Refused to use this account: it has privileged UID/group membership or sudo access on the server. Check /etc/sudoers and default user groups, or try a different username.',
    },
    demoteTargetExists: {
        id: 'app.vps.error.demote-target-exists',
        defaultMessage:
            'User "{username}" already exists on the VPS. Enter an unused username and check again.',
    },
    demoteNoUseradd: {
        id: 'app.vps.error.demote-no-useradd',
        defaultMessage:
            'Could not create user "{username}": neither useradd nor adduser was found on the remote server.',
    },
    demoteNoChpasswd: {
        id: 'app.vps.error.demote-no-chpasswd',
        defaultMessage:
            'Could not set password for "{username}": chpasswd was not found on the remote server. Switch to Ed25519 SSH keypair mode instead.',
    },
    demoteCreateFailed: {
        id: 'app.vps.error.demote-create-failed',
        defaultMessage: 'Failed to create restricted user "{username}" (exit {code}): {detail}',
    },
    demoteChpasswdFailed: {
        id: 'app.vps.error.demote-chpasswd-failed',
        defaultMessage: 'Failed to set password for "{username}" via chpasswd: {detail}',
    },
    demoteVerifyFailed: {
        id: 'app.vps.error.demote-verify-failed',
        defaultMessage:
            'Created remote user "{username}" and configured authentication, but verification login failed (the remote account was NOT deleted — check sshd AllowUsers/AllowGroups/PasswordAuthentication, or add "{username}" manually): {detail}',
    },
    demoteProbeFailed: {
        id: 'app.vps.error.demote-probe-failed',
        defaultMessage:
            'Created and verified remote user "{username}", but probing the host environment failed (the remote account was preserved): {detail}',
    },
    demoteKeyringSaveFailed: {
        id: 'app.vps.error.demote-keyring-save-failed',
        defaultMessage:
            'Created and verified remote user "{username}", but saving credentials to the system keyring failed (the remote account was preserved and no plaintext credentials were written to disk): {detail}',
    },
    demoteDbSaveFailed: {
        id: 'app.vps.error.demote-db-save-failed',
        defaultMessage:
            'Created and verified remote user "{username}", but saving the node to the local database failed (the remote account was preserved): {detail}',
    },
    keyringUnavailable: {
        id: 'app.vps.error.keyring-unavailable',
        defaultMessage: 'System keyring is unavailable or cannot store credentials: {detail}',
    },
    keypairDraftExpired: {
        id: 'app.vps.error.keypair-draft-expired',
        defaultMessage:
            'The generated SSH keypair draft expired or was not found. Please generate a new keypair.',
    },
    javaExecFailed: {
        id: 'app.vps.error.java-exec-failed',
        defaultMessage:
            'Downloaded Java failed to start on the VPS (missing shared libraries such as zlib/libstdc++, libc mismatch, or noexec mount): {detail}',
    },
    javaExtractExit127: {
        id: 'app.vps.error.java-extract-exit-127',
        defaultMessage:
            'Failed to run the extracted Java binary on the VPS (exit 127). This usually means a missing shared library (e.g. zlib1g / libstdc++), a glibc/musl mismatch, or a missing tar/gzip command.',
    },
    javaSha256Failed: {
        id: 'app.vps.error.java-sha256-failed',
        defaultMessage:
            'Downloaded JDK archive failed SHA-256 checksum verification. Try switching download source or retry.',
    },
    javaNoTar: {
        id: 'app.vps.error.java-no-tar',
        defaultMessage:
            'Cannot extract JDK archive: the "tar" command was not found on the remote VPS.',
    },
    javaBinNotFound: {
        id: 'app.vps.error.java-bin-not-found',
        defaultMessage:
            'JDK archive was extracted, but no executable bin/java binary was found inside.',
    },
    javaVersionMismatch: {
        id: 'app.vps.error.java-version-mismatch',
        defaultMessage: 'The extracted Java major version does not match the requested version.',
    },
    javaExtractFailed: {
        id: 'app.vps.error.java-extract-failed',
        defaultMessage: 'Failed to extract isolated Java runtime (exit {code}): {detail}',
    },
})

export function isHostKeyMismatchError(error: unknown): boolean {
    const raw = errorText(error)
    return raw.includes('HOST_KEY_MISMATCH') || raw.includes('HOST_KEY_UNTRUSTED')
}

export function formatVpsActionError(error: unknown, formatMessage: FormatMessageFn): string {
    const raw = errorText(error)

    const stopMatch = raw.match(/VPS_ERR_EXTERNAL_STOP_DENIED:([^:\s]*):([^\s]*)/)
    if (stopMatch) {
        const pid = stopMatch[1] || '?'
        const unit = stopMatch[2]?.trim()
        return unit
            ? formatMessage(vpsPermissionMessages.externalStopDeniedUnit, { pid, unit })
            : formatMessage(vpsPermissionMessages.externalStopDeniedPid, { pid })
    }

    const killMatch = raw.match(/VPS_ERR_EXTERNAL_KILL_DENIED:([^:\s]*):([^\s]*)/)
    if (killMatch) {
        const pid = killMatch[1] || '?'
        const unit = killMatch[2]?.trim()
        return unit
            ? formatMessage(vpsPermissionMessages.externalKillDeniedUnit, { pid, unit })
            : formatMessage(vpsPermissionMessages.externalKillDeniedPid, { pid })
    }

    const roMatch = raw.match(/VPS_ERR_READONLY_DIR:(.+)/)
    if (roMatch) {
        return formatMessage(vpsPermissionMessages.readonlyStartDenied, {
            dir: roMatch[1].trim(),
        })
    }

    const alreadyMatch = raw.match(/VPS_ERR_ALREADY_RUNNING:([^:\s]+):(.+)/)
    if (alreadyMatch) {
        return formatMessage(vpsPermissionMessages.alreadyRunningExternal, {
            pid: alreadyMatch[1],
            dir: alreadyMatch[2].trim(),
        })
    }

    if (raw.includes('VPS_ERR_EXTERNAL_CONSOLE_READONLY')) {
        return formatMessage(vpsPermissionMessages.externalConsoleReadonly)
    }

    if (raw.includes('Username must match POSIX format')) {
        return formatMessage(vpsPermissionMessages.invalidUsernamePosix)
    }

    if (raw.includes("Demotion target username cannot be 'root'")) {
        return formatMessage(vpsPermissionMessages.demoteUsernameRoot)
    }

    if (raw.includes('Host must be between 1 and 255 characters')) {
        return formatMessage(vpsPermissionMessages.invalidHostLength)
    }

    if (raw.includes('Host contains invalid characters')) {
        return formatMessage(vpsPermissionMessages.invalidHostChars)
    }

    if (raw.includes('Node name cannot be empty')) {
        return formatMessage(vpsPermissionMessages.nodeNameEmpty)
    }

    if (raw.includes('Port must be between 1 and 65535')) {
        return formatMessage(vpsPermissionMessages.invalidPortRange)
    }

    const createUserMatch = raw.match(
        /Failed to create restricted user '([^']+)' \(exit (\d+)\):\s*([\s\S]*)/,
    )
    if (createUserMatch) {
        const username = createUserMatch[1]
        const code = createUserMatch[2]
        const detail = createUserMatch[3].trim()
        if (code === '16' || detail.includes('TARGET_USER_PRIVILEGED')) {
            return formatMessage(vpsPermissionMessages.demoteTargetPrivileged, { username })
        }
        if (code === '15' || detail.includes('TARGET_USER_EXISTS')) {
            return formatMessage(vpsPermissionMessages.demoteTargetExists, { username })
        }
        if (code === '12' || detail.includes('NO_USERADD_TOOL')) {
            return formatMessage(vpsPermissionMessages.demoteNoUseradd, { username })
        }
        if (code === '14' || detail.includes('NO_CHPASSWD_TOOL')) {
            return formatMessage(vpsPermissionMessages.demoteNoChpasswd, { username })
        }
        return formatMessage(vpsPermissionMessages.demoteCreateFailed, {
            username,
            code,
            detail: detail || '-',
        })
    }

    if (raw.includes('TARGET_USER_PRIVILEGED')) {
        return formatMessage(vpsPermissionMessages.demoteTargetPrivilegedGeneric)
    }

    const chpasswdMatch = raw.match(
        /Failed to set password for '([^']+)' via chpasswd(?:\s*\(exit \d+\))?:\s*([\s\S]*)/,
    )
    if (chpasswdMatch) {
        return formatMessage(vpsPermissionMessages.demoteChpasswdFailed, {
            username: chpasswdMatch[1],
            detail: chpasswdMatch[2].trim() || '-',
        })
    }

    const verifyMatch = raw.match(
        /\[Completed: created remote user '([^']+)' and configured auth; Pending: SSH verification & local save\][^:]*:\s*([\s\S]+)/,
    )
    if (verifyMatch) {
        return formatMessage(vpsPermissionMessages.demoteVerifyFailed, {
            username: verifyMatch[1],
            detail: verifyMatch[2].trim(),
        })
    }

    const probeMatch = raw.match(
        /\[Completed: created & verified remote user '([^']+)'; Pending: host probe & local save\][^:]*:\s*([\s\S]+)/,
    )
    if (probeMatch) {
        return formatMessage(vpsPermissionMessages.demoteProbeFailed, {
            username: probeMatch[1],
            detail: probeMatch[2].trim(),
        })
    }

    const keyringSaveMatch = raw.match(
        /\[Completed: created & verified remote user '([^']+)'; Failed: OS keyring save\][^:]*:\s*([\s\S]+)/,
    )
    if (keyringSaveMatch) {
        return formatMessage(vpsPermissionMessages.demoteKeyringSaveFailed, {
            username: keyringSaveMatch[1],
            detail: keyringSaveMatch[2].trim(),
        })
    }

    const dbSaveMatch = raw.match(
        /\[Completed: created & verified remote user '([^']+)'; Failed: local database save\][^:]*:\s*([\s\S]+)/,
    )
    if (dbSaveMatch) {
        return formatMessage(vpsPermissionMessages.demoteDbSaveFailed, {
            username: dbSaveMatch[1],
            detail: dbSaveMatch[2].trim(),
        })
    }

    const keyringUnavailableMatch = raw.match(
        /System keyring is unavailable or cannot store credentials:\s*([\s\S]+)/,
    )
    if (keyringUnavailableMatch) {
        return formatMessage(vpsPermissionMessages.keyringUnavailable, {
            detail: keyringUnavailableMatch[1].trim(),
        })
    }

    if (raw.includes('Generated keypair draft expired or not found')) {
        return formatMessage(vpsPermissionMessages.keypairDraftExpired)
    }

    const javaExtractMatch = raw.match(
        /Failed to extract isolated Java runtime \(exit (\d+)\):\s*([\s\S]*)/,
    )
    if (javaExtractMatch) {
        const code = javaExtractMatch[1]
        const detail = javaExtractMatch[2].trim()
        if (code === '58' || detail.includes('JAVA_EXEC_FAILED')) {
            return formatMessage(vpsPermissionMessages.javaExecFailed, {
                detail: detail.replace(/^JAVA_EXEC_FAILED\s*/i, '').trim() || `exit ${code}`,
            })
        }
        if (code === '54' || detail.includes('JDK_SHA256_CHECK_FAILED')) {
            return formatMessage(vpsPermissionMessages.javaSha256Failed)
        }
        if (code === '59' || detail.includes('NO_TAR_TOOL')) {
            return formatMessage(vpsPermissionMessages.javaNoTar)
        }
        if (code === '56' || detail.includes('JAVA_BIN_NOT_FOUND')) {
            return formatMessage(vpsPermissionMessages.javaBinNotFound)
        }
        if (code === '57' || detail.includes('JAVA_VERSION_MISMATCH')) {
            return formatMessage(vpsPermissionMessages.javaVersionMismatch)
        }
        if (code === '127' && !detail) {
            return formatMessage(vpsPermissionMessages.javaExtractExit127)
        }
        return formatMessage(vpsPermissionMessages.javaExtractFailed, {
            code,
            detail: detail || '-',
        })
    }

    return raw
}

export function getUncontrollableWarningText(
    metrics: VpsInstanceMetrics | null | undefined,
    workDir: string,
    action: 'start' | 'stop' | 'restart' | 'kill',
    formatMessage: FormatMessageFn,
): string | null {
    if (!metrics) return null

    if (action === 'start') {
        if (metrics.writable === false) {
            return formatMessage(vpsPermissionMessages.readonlyStartDenied, { dir: workDir })
        }
        return null
    }

    if (metrics.status === 'running' && metrics.controllable === false) {
        const pid = metrics.pid ? String(metrics.pid) : '?'
        const unit = metrics.externalUnit?.trim()
        if (action === 'kill') {
            return unit
                ? formatMessage(vpsPermissionMessages.externalKillDeniedUnit, { pid, unit })
                : formatMessage(vpsPermissionMessages.externalKillDeniedPid, { pid })
        }
        return unit
            ? formatMessage(vpsPermissionMessages.externalStopDeniedUnit, { pid, unit })
            : formatMessage(vpsPermissionMessages.externalStopDeniedPid, { pid })
    }

    return null
}
