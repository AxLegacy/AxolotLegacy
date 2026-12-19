<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import { RefreshCwIcon, SaveIcon, ServerIcon, XIcon } from '@modrinth/assets'
import {
    Admonition,
    Button,
    Combobox,
    commonMessages,
    defineMessages,
    injectNotificationManager,
    NewModal,
    Slider,
    StyledInput,
    useVIntl,
} from '@modrinth/ui'
import { computed, ref } from 'vue'

import { errorText } from '@/helpers/error-text'
import { vpsApi, type VpsInstanceData, type VpsJavaRuntime } from '@/helpers/vps'

const props = defineProps<{
    nodeId: string
    instance: VpsInstanceData
    isRunning: boolean
}>()

const emit = defineEmits<{
    updated: [instance: VpsInstanceData]
}>()

const { formatMessage } = useVIntl()
const { addNotification } = injectNotificationManager()

const modal = ref<InstanceType<typeof NewModal> | null>(null)
const runtimes = ref<VpsJavaRuntime[]>([])
const loadingRuntimes = ref(false)
const hostMaxMemoryMb = ref<number | null>(null)

const name = ref('')
const javaPath = ref('')
const memoryMb = ref(2048)
const memoryInput = ref('2048')
const jvmArgsText = ref('')
const port = ref('25565')
const saving = ref(false)
const formError = ref<string | null>(null)
let openGeneration = 0

const messages = defineMessages({
    title: {
        id: 'app.vps.instance.settings.title',
        defaultMessage: 'Instance runtime settings',
    },
    runningNotice: {
        id: 'app.vps.instance.settings.running-notice',
        defaultMessage:
            'Changes to Java runtime, memory, JVM arguments, or port take effect the next time you restart this server.',
    },
    nameLabel: {
        id: 'app.vps.instance.settings.name',
        defaultMessage: 'Instance name',
    },
    javaLabel: {
        id: 'app.vps.instance.settings.java',
        defaultMessage: 'Java runtime',
    },
    javaRefresh: {
        id: 'app.vps.instance.settings.java-refresh',
        defaultMessage: 'Detect',
    },
    javaPathLabel: {
        id: 'app.vps.instance.settings.java-path',
        defaultMessage: 'Java executable path',
    },
    javaPathHint: {
        id: 'app.vps.instance.settings.java-path-hint',
        defaultMessage: 'Must be an absolute Linux path starting with / (e.g. /usr/bin/java).',
    },
    javaCustomOption: {
        id: 'app.vps.instance.settings.java-custom',
        defaultMessage: 'Current — {path}',
    },
    memoryLabel: {
        id: 'app.vps.instance.settings.memory',
        defaultMessage: 'Memory allocation (-Xms / -Xmx)',
    },
    memoryValue: {
        id: 'app.servers.wizard.memory-value',
        defaultMessage: '{value} MB',
    },
    memoryHostHint: {
        id: 'app.vps.instance.settings.memory-host-hint',
        defaultMessage: 'Host total RAM: {total} MB (allowed range: 256 – 131072 MB)',
    },
    memoryRangeHint: {
        id: 'app.vps.instance.settings.memory-range-hint',
        defaultMessage: 'Allowed range: 256 – 131072 MB',
    },
    jvmArgsLabel: {
        id: 'app.vps.instance.settings.jvm-args',
        defaultMessage: 'Extra JVM arguments',
    },
    jvmArgsPlaceholder: {
        id: 'app.vps.instance.settings.jvm-args-placeholder',
        defaultMessage: '-XX:+UseG1GC -XX:+ParallelRefProcEnabled',
    },
    jvmArgsHint: {
        id: 'app.vps.instance.settings.jvm-args-hint',
        defaultMessage:
            'Separate arguments with spaces or new lines. Do not include -Xms or -Xmx here.',
    },
    portLabel: {
        id: 'app.vps.instance.settings.port',
        defaultMessage: 'Server port',
    },
    portHint: {
        id: 'app.vps.instance.settings.port-hint',
        defaultMessage: 'Changing the port also updates server-port in remote server.properties.',
    },
    invalidName: {
        id: 'app.vps.instance.settings.invalid-name',
        defaultMessage: 'Instance name cannot be empty.',
    },
    invalidJavaPath: {
        id: 'app.vps.instance.settings.invalid-java-path',
        defaultMessage: 'Java executable path must be an absolute path starting with /.',
    },
    invalidMemory: {
        id: 'app.vps.instance.settings.invalid-memory',
        defaultMessage: 'Memory allocation must be a whole number between 256 and 131072 MB.',
    },
    invalidPort: {
        id: 'app.vps.instance.settings.invalid-port',
        defaultMessage: 'Port must be a whole number between 1 and 65535.',
    },
    savedToast: {
        id: 'app.vps.instance.settings.saved',
        defaultMessage: 'Instance runtime settings updated',
    },
    savedRestartHint: {
        id: 'app.vps.instance.settings.saved-restart-hint',
        defaultMessage: 'Restart the server to apply the updated runtime parameters.',
    },
})

function parseJvmArgs(raw: string): string[] {
    const args: string[] = []
    let current = ''
    let quote: '"' | "'" | null = null
    for (let i = 0; i < raw.length; i += 1) {
        const ch = raw[i]
        if (quote) {
            if (ch === quote) {
                quote = null
            } else {
                current += ch
            }
            continue
        }
        if (ch === '"' || ch === "'") {
            quote = ch
            continue
        }
        if (/\s/.test(ch)) {
            if (current.length > 0) {
                args.push(current)
                current = ''
            }
        } else {
            current += ch
        }
    }
    if (current.length > 0) {
        args.push(current)
    }
    return args
}

function formatJvmArgs(args: string[]): string {
    return args.map((arg) => (/\s/.test(arg) ? `"${arg.replace(/"/g, '\\"')}"` : arg)).join('\n')
}

const sliderMaxMemoryMb = computed(() => {
    const hostCap = hostMaxMemoryMb.value
        ? Math.max(512, Math.floor(hostMaxMemoryMb.value / 256) * 256)
        : 16384
    return Math.min(131072, Math.max(hostCap, memoryMb.value, 1024))
})

const sliderMemoryValue = computed({
    get: () => Math.min(sliderMaxMemoryMb.value, Math.max(256, memoryMb.value)),
    set: (val: number) => {
        memoryMb.value = val
        memoryInput.value = String(val)
    },
})

const parsedMemory = computed(() => {
    const trimmed = memoryInput.value.trim()
    if (!/^\d+$/.test(trimmed)) return null
    const value = Number.parseInt(trimmed, 10)
    return Number.isInteger(value) && value >= 256 && value <= 131072 ? value : null
})

const parsedPort = computed(() => {
    const trimmed = port.value.trim()
    if (!/^\d+$/.test(trimmed)) return null
    const value = Number.parseInt(trimmed, 10)
    return Number.isInteger(value) && value >= 1 && value <= 65535 ? value : null
})

const javaOptions = computed(() => {
    const options = runtimes.value.map((rt) => ({
        value: rt.javaPath,
        label: `Java ${rt.majorVersion} (${rt.version}) — ${rt.javaPath}`,
    }))
    const current = javaPath.value.trim()
    if (current && !options.some((opt) => opt.value === current)) {
        options.unshift({
            value: current,
            label: formatMessage(messages.javaCustomOption, { path: current }),
        })
    }
    return options
})

function handleMemoryInputUpdate(raw: string) {
    memoryInput.value = raw
    const trimmed = raw.trim()
    if (/^\d+$/.test(trimmed)) {
        const value = Number.parseInt(trimmed, 10)
        if (value >= 256 && value <= 131072) {
            memoryMb.value = value
        }
    }
}

async function loadHostContext(gen: number) {
    loadingRuntimes.value = true
    try {
        const [list, metrics] = await Promise.all([
            vpsApi.listJava(props.nodeId).catch(() => [] as VpsJavaRuntime[]),
            vpsApi.getNodeMetrics(props.nodeId).catch(() => null),
        ])
        if (gen !== openGeneration) return
        runtimes.value = list
        if (metrics && metrics.memTotalBytes > 0) {
            hostMaxMemoryMb.value = Math.floor(metrics.memTotalBytes / (1024 * 1024))
        }
    } finally {
        if (gen === openGeneration) {
            loadingRuntimes.value = false
        }
    }
}

async function handleDetectJava() {
    const gen = openGeneration
    loadingRuntimes.value = true
    formError.value = null
    try {
        const detected = await vpsApi.detectJava(props.nodeId)
        if (gen !== openGeneration) return
        runtimes.value = detected
    } catch (error) {
        if (gen === openGeneration) {
            formError.value = errorText(error)
        }
    } finally {
        if (gen === openGeneration) {
            loadingRuntimes.value = false
        }
    }
}

async function handleSave() {
    if (saving.value) return
    formError.value = null

    const trimmedName = name.value.trim()
    if (!trimmedName) {
        formError.value = formatMessage(messages.invalidName)
        return
    }
    const trimmedJava = javaPath.value.trim()
    if (!trimmedJava.startsWith('/')) {
        formError.value = formatMessage(messages.invalidJavaPath)
        return
    }
    if (parsedMemory.value === null) {
        formError.value = formatMessage(messages.invalidMemory)
        return
    }
    if (parsedPort.value === null) {
        formError.value = formatMessage(messages.invalidPort)
        return
    }

    const nextJvmArgs = parseJvmArgs(jvmArgsText.value)
    const runtimeChanged =
        trimmedJava !== props.instance.javaPath ||
        parsedMemory.value !== props.instance.memoryMb ||
        parsedPort.value !== props.instance.port ||
        nextJvmArgs.length !== props.instance.jvmArgs.length ||
        nextJvmArgs.some((arg, idx) => arg !== props.instance.jvmArgs[idx])

    saving.value = true
    try {
        const updated = await vpsApi.updateInstance({
            instanceId: props.instance.id,
            name: trimmedName,
            javaPath: trimmedJava,
            memoryMb: parsedMemory.value,
            jvmArgs: nextJvmArgs,
            port: parsedPort.value,
        })
        emit('updated', updated)
        addNotification({
            type: 'success',
            title: formatMessage(messages.savedToast),
            text:
                props.isRunning && runtimeChanged
                    ? formatMessage(messages.savedRestartHint)
                    : undefined,
        })
        modal.value?.hide()
    } catch (error) {
        formError.value = errorText(error)
    } finally {
        saving.value = false
    }
}

function show() {
    const gen = ++openGeneration
    formError.value = null
    saving.value = false
    name.value = props.instance.name
    javaPath.value = props.instance.javaPath
    memoryMb.value = props.instance.memoryMb
    memoryInput.value = String(props.instance.memoryMb)
    jvmArgsText.value = formatJvmArgs(props.instance.jvmArgs)
    port.value = String(props.instance.port)
    modal.value?.show()
    void loadHostContext(gen)
}

function hide() {
    modal.value?.hide()
}

defineExpose({ show, hide })
</script>

<template>
    <NewModal
        ref="modal"
        :header="formatMessage(messages.title)"
        max-width="560px"
        scrollable
        :closable="!saving"
        :close-on-click-outside="!saving"
        :disable-close="saving"
    >
        <div class="flex flex-col gap-4">
            <Admonition v-if="formError" type="critical" :header="formError" />

            <Admonition
                v-if="isRunning"
                type="info"
                :header="formatMessage(messages.runningNotice)"
            />

            <div class="flex flex-col gap-1">
                <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                    formatMessage(messages.nameLabel)
                }}</label>
                <StyledInput v-model="name" :icon="ServerIcon" :disabled="saving" />
            </div>

            <div class="flex flex-col gap-2">
                <div class="flex items-center justify-between gap-2">
                    <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                        formatMessage(messages.javaLabel)
                    }}</label>
                    <Button
                        type="quiet"
                        size="sm"
                        :loading="loadingRuntimes"
                        :disabled="saving"
                        @click="handleDetectJava"
                    >
                        <RefreshCwIcon />
                        {{ formatMessage(messages.javaRefresh) }}
                    </Button>
                </div>
                <Combobox
                    v-if="javaOptions.length > 0"
                    :model-value="javaPath"
                    :options="javaOptions"
                    :disabled="saving"
                    @update:model-value="javaPath = String($event)"
                />
                <div class="flex flex-col gap-1">
                    <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                        formatMessage(messages.javaPathLabel)
                    }}</label>
                    <StyledInput
                        v-model="javaPath"
                        placeholder="/usr/bin/java"
                        :disabled="saving"
                    />
                    <span class="text-xs text-[var(--color-text-tertiary)]">
                        {{ formatMessage(messages.javaPathHint) }}
                    </span>
                </div>
            </div>

            <div class="flex flex-col gap-2">
                <div class="flex items-center justify-between gap-3">
                    <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                        formatMessage(messages.memoryLabel)
                    }}</label>
                    <div class="flex items-center gap-2">
                        <StyledInput
                            :model-value="memoryInput"
                            wrapper-class="w-28"
                            input-class="text-right font-mono"
                            :disabled="saving"
                            @update:model-value="handleMemoryInputUpdate(String($event))"
                        />
                        <span class="text-xs font-medium text-[var(--color-text-tertiary)]"
                            >MB</span
                        >
                    </div>
                </div>
                <Slider
                    v-model="sliderMemoryValue"
                    :min="256"
                    :max="sliderMaxMemoryMb"
                    :step="256"
                    :disabled="saving"
                />
                <span class="text-xs text-[var(--color-text-tertiary)]">
                    {{
                        hostMaxMemoryMb
                            ? formatMessage(messages.memoryHostHint, { total: hostMaxMemoryMb })
                            : formatMessage(messages.memoryRangeHint)
                    }}
                </span>
            </div>

            <div class="flex flex-col gap-1">
                <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                    formatMessage(messages.jvmArgsLabel)
                }}</label>
                <textarea
                    v-model="jvmArgsText"
                    rows="3"
                    :disabled="saving"
                    :placeholder="formatMessage(messages.jvmArgsPlaceholder)"
                    class="w-full resize-y rounded-lg border border-solid border-surface-5 bg-surface-3 p-2.5 font-mono text-xs text-[var(--color-text-primary)] outline-none focus:border-brand"
                />
                <span class="text-xs text-[var(--color-text-tertiary)]">
                    {{ formatMessage(messages.jvmArgsHint) }}
                </span>
            </div>

            <div class="flex flex-col gap-1">
                <label class="text-xs font-medium text-[var(--color-text-tertiary)]">{{
                    formatMessage(messages.portLabel)
                }}</label>
                <StyledInput v-model="port" placeholder="25565" :disabled="saving" />
                <span class="text-xs text-[var(--color-text-tertiary)]">
                    {{ formatMessage(messages.portHint) }}
                </span>
            </div>
        </div>

        <template #actions>
            <div class="flex justify-end gap-2">
                <Button type="outlined" :disabled="saving" @click="hide">
                    <XIcon />
                    {{ formatMessage(commonMessages.cancelButton) }}
                </Button>
                <Button type="colored" color="brand" :loading="saving" @click="handleSave">
                    <SaveIcon />
                    {{ formatMessage(commonMessages.saveButton) }}
                </Button>
            </div>
        </template>
    </NewModal>
</template>
