<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import { DownloadIcon, ServerIcon } from '@modrinth/assets'
import { requiredJavaMajorVersion } from '@modrinth/server'
import {
    Admonition,
    Button,
    Checkbox,
    Combobox,
    defineMessages,
    Slider,
    StyledInput,
    useVIntl,
} from '@modrinth/ui'
import { computed, onMounted } from 'vue'

import { injectVpsCreateServerFlow } from './create-vps-server-flow'

const { formatMessage } = useVIntl()
const ctx = injectVpsCreateServerFlow()

const messages = defineMessages({
    name: { id: 'app.servers.wizard.name', defaultMessage: 'Server name' },
    namePlaceholder: {
        id: 'app.servers.wizard.name-placeholder',
        defaultMessage: 'Survival server',
    },
    javaPath: { id: 'app.vps.create-instance.java', defaultMessage: 'Bound Java runtime' },
    installNeededJava: {
        id: 'app.vps.create-instance.install-java',
        defaultMessage: 'Install isolated Java {major}',
    },
    memory: { id: 'app.servers.settings.memory', defaultMessage: 'Memory' },
    memoryValue: { id: 'app.servers.wizard.memory-value', defaultMessage: '{value} MB' },
    port: { id: 'app.vps.create-instance.port', defaultMessage: 'Server Port' },
    eulaLabel: {
        id: 'app.vps.create-instance.eula',
        defaultMessage: 'I agree to the Minecraft EULA (writes eula=true)',
    },
})

const requiredJava = computed(() =>
    requiredJavaMajorVersion(ctx.selectedGameVersion.value || '1.21'),
)

const javaOptions = computed(() =>
    ctx.runtimes.value.map((rt) => ({
        value: rt.javaPath,
        label: `Java ${rt.majorVersion} (${rt.version}) — ${rt.javaPath}`,
    })),
)

const hasMatchingJava = computed(() =>
    ctx.runtimes.value.some((rt) => rt.majorVersion >= requiredJava.value),
)

function selectJavaPath(path: string) {
    const match = ctx.runtimes.value.find((rt) => rt.javaPath === path)
    ctx.selectedJava.value = match
        ? { path: match.javaPath, version: match.version }
        : { path, version: '' }
}

function suggestName() {
    const type = ctx.serverType.value
    const version = ctx.selectedGameVersion.value
    const flag = Math.random().toString(16).slice(2, 6)
    const segments = [type, version]
    if (ctx.selectedLoaderVersion.value) segments.push(ctx.selectedLoaderVersion.value)
    segments.push(flag)
    ctx.name.value = segments.filter(Boolean).join('-')
}

onMounted(() => {
    void ctx.loadDefaultJava()
    if (!ctx.name.value.trim() && ctx.selectedGameVersion.value) {
        suggestName()
    }
})
</script>

<template>
    <div class="flex flex-col gap-5">
        <Admonition
            v-if="ctx.javaInstallError.value"
            type="critical"
            :header="ctx.javaInstallError.value"
        />

        <label class="flex min-w-0 flex-col gap-2" for="vps-wizard-server-name">
            <span class="font-semibold text-[var(--color-text-primary)]">{{
                formatMessage(messages.name)
            }}</span>
            <StyledInput
                id="vps-wizard-server-name"
                v-model="ctx.name.value"
                :icon="ServerIcon"
                :placeholder="formatMessage(messages.namePlaceholder)"
            />
        </label>

        <div class="flex min-w-0 flex-col gap-2">
            <div class="flex items-center justify-between gap-2">
                <span class="font-semibold text-[var(--color-text-primary)]">{{
                    formatMessage(messages.javaPath)
                }}</span>
                <Button
                    v-if="!hasMatchingJava"
                    type="outlined"
                    size="sm"
                    :loading="ctx.installingJava.value"
                    @click="ctx.quickInstallJava(false)"
                >
                    <DownloadIcon />
                    {{ formatMessage(messages.installNeededJava, { major: requiredJava }) }}
                </Button>
            </div>
            <Combobox
                :model-value="ctx.selectedJava.value.path"
                :options="javaOptions"
                :disabled="javaOptions.length === 0 || ctx.installingJava.value"
                @update:model-value="selectJavaPath"
            />
        </div>

        <div class="flex min-w-0 flex-col gap-2">
            <div class="flex items-center justify-between gap-3">
                <span class="font-semibold text-[var(--color-text-primary)]">{{
                    formatMessage(messages.memory)
                }}</span>
                <span
                    class="rounded-md border border-solid border-surface-5 bg-surface-3 px-2 py-1 text-xs font-semibold leading-none text-[var(--color-text-primary)]"
                >
                    {{ formatMessage(messages.memoryValue, { value: ctx.memoryMb.value }) }}
                </span>
            </div>
            <Slider
                v-model="ctx.memoryMb.value"
                :min="512"
                :max="ctx.maxMemoryMb.value"
                :step="512"
            />
        </div>

        <label class="flex min-w-0 flex-col gap-2" for="vps-wizard-server-port">
            <span class="font-semibold text-[var(--color-text-primary)]">{{
                formatMessage(messages.port)
            }}</span>
            <StyledInput id="vps-wizard-server-port" v-model="ctx.port.value" placeholder="25565" />
        </label>

        <Checkbox v-model="ctx.eulaAccepted.value" :label="formatMessage(messages.eulaLabel)" />
    </div>
</template>
