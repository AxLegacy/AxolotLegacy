<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import {
    CompassIcon,
    FileArchiveIcon,
    GlobeIcon,
    PackageIcon,
    RightArrowIcon,
    SearchIcon,
} from '@modrinth/assets'
import { Button, defineMessages, StyledInput, useVIntl } from '@modrinth/ui'
import { computed, ref, watch } from 'vue'
import { useRouter } from 'vue-router'

import type { VpsContentKind, VpsInstanceData } from '@/helpers/vps'

const props = defineProps<{
    instance: VpsInstanceData
}>()

const router = useRouter()
const { formatMessage } = useVIntl()

const supportsMods = computed(() =>
    ['fabric', 'forge', 'neoforge', 'quilt'].includes(props.instance.serverType.toLowerCase()),
)

const selectedKind = ref<VpsContentKind>(supportsMods.value ? 'mod' : 'datapack')
const quickQuery = ref('')

watch(supportsMods, (allowed) => {
    if (!allowed && selectedKind.value === 'mod') {
        selectedKind.value = 'datapack'
    }
})

const messages = defineMessages({
    heading: {
        id: 'app.vps.community.heading',
        defaultMessage: 'Get community content from Modrinth & CurseForge',
    },
    searchPlaceholder: {
        id: 'app.vps.community.search-placeholder',
        defaultMessage: 'Search community mods, data packs, or worlds...',
    },
    searchPlaceholderNoMods: {
        id: 'app.vps.community.search-placeholder-no-mods',
        defaultMessage: 'Search community data packs or worlds...',
    },
    searchBtn: { id: 'app.vps.community.search-btn', defaultMessage: 'Search in Discover' },
    modsTitle: { id: 'app.vps.resources.tab.mods', defaultMessage: 'Mods' },
    modsDesc: {
        id: 'app.vps.community.mods-desc',
        defaultMessage:
            'Download and install server-compatible .jar mods straight into mods/ with checksum verification.',
    },
    modsTarget: { id: 'app.vps.community.mods-target', defaultMessage: 'Target: mods/' },
    datapacksTitle: { id: 'app.vps.resources.tab.datapacks', defaultMessage: 'Data Packs' },
    datapacksDesc: {
        id: 'app.vps.community.datapacks-desc',
        defaultMessage:
            "Install .zip data packs directly into the active world's datapacks/ directory.",
    },
    datapacksTarget: {
        id: 'app.vps.community.datapacks-target',
        defaultMessage: 'Target: (world)/datapacks/',
    },
    worldsTitle: { id: 'app.vps.resources.tab.worlds', defaultMessage: 'Worlds' },
    worldsDesc: {
        id: 'app.vps.community.worlds-desc',
        defaultMessage:
            'Install community maps into a safe new world directory and switch level-name automatically without overwriting existing saves.',
    },
    worldsTarget: {
        id: 'app.vps.community.worlds-target',
        defaultMessage: 'Target: new save folder + level-name',
    },
    browseBtn: { id: 'app.vps.community.browse-btn', defaultMessage: 'Open Discover' },
})

function openBrowse(kind: VpsContentKind, query?: string) {
    const trimmed = query?.trim()
    void router.push({
        path: `/browse/${kind}`,
        query: {
            vps: props.instance.id,
            ...(trimmed ? { q: trimmed } : {}),
        },
    })
}

function handleQuickSearch() {
    openBrowse(selectedKind.value, quickQuery.value)
}

const cards = computed(() => {
    const list = []
    if (supportsMods.value) {
        list.push({
            kind: 'mod' as const,
            icon: PackageIcon,
            title: formatMessage(messages.modsTitle),
            desc: formatMessage(messages.modsDesc),
            target: formatMessage(messages.modsTarget),
        })
    }
    list.push(
        {
            kind: 'datapack' as const,
            icon: FileArchiveIcon,
            title: formatMessage(messages.datapacksTitle),
            desc: formatMessage(messages.datapacksDesc),
            target: formatMessage(messages.datapacksTarget),
        },
        {
            kind: 'world' as const,
            icon: GlobeIcon,
            title: formatMessage(messages.worldsTitle),
            desc: formatMessage(messages.worldsDesc),
            target: formatMessage(messages.worldsTarget),
        },
    )
    return list
})
</script>

<template>
    <div class="flex flex-col gap-4">
        <div
            class="flex flex-col gap-3 rounded-xl border border-solid border-surface-4 bg-surface-2 p-4"
        >
            <h3
                class="m-0 flex items-center gap-2 text-base font-semibold text-[var(--color-text-primary)]"
            >
                <CompassIcon class="size-4 text-brand" />
                {{ formatMessage(messages.heading) }}
            </h3>

            <div class="flex flex-wrap items-center gap-2">
                <div class="flex items-center gap-1 rounded-lg bg-surface-3 p-1">
                    <Button
                        v-if="supportsMods"
                        :type="selectedKind === 'mod' ? 'highlight' : 'quiet'"
                        size="2xs"
                        @click="selectedKind = 'mod'"
                    >
                        {{ formatMessage(messages.modsTitle) }}
                    </Button>
                    <Button
                        :type="selectedKind === 'datapack' ? 'highlight' : 'quiet'"
                        size="2xs"
                        @click="selectedKind = 'datapack'"
                    >
                        {{ formatMessage(messages.datapacksTitle) }}
                    </Button>
                    <Button
                        :type="selectedKind === 'world' ? 'highlight' : 'quiet'"
                        size="2xs"
                        @click="selectedKind = 'world'"
                    >
                        {{ formatMessage(messages.worldsTitle) }}
                    </Button>
                </div>

                <StyledInput
                    v-model="quickQuery"
                    :icon="SearchIcon"
                    :placeholder="
                        formatMessage(
                            supportsMods
                                ? messages.searchPlaceholder
                                : messages.searchPlaceholderNoMods,
                        )
                    "
                    wrapper-class="flex-1 min-w-[220px]"
                    clearable
                    @keydown.enter="handleQuickSearch"
                />

                <Button type="colored" color="brand" size="sm" @click="handleQuickSearch">
                    <SearchIcon />
                    {{ formatMessage(messages.searchBtn) }}
                </Button>
            </div>
        </div>

        <div
            class="grid grid-cols-1 gap-3"
            :class="cards.length <= 2 ? 'md:grid-cols-2' : 'md:grid-cols-3'"
        >
            <div
                v-for="card in cards"
                :key="card.kind"
                class="flex flex-col justify-between gap-4 rounded-xl border border-solid border-surface-4 bg-surface-2 p-4"
            >
                <div class="flex flex-col gap-2">
                    <div class="flex items-center gap-2">
                        <span
                            class="flex size-8 shrink-0 items-center justify-center rounded-lg bg-surface-3 text-[var(--color-text-primary)]"
                        >
                            <component :is="card.icon" class="size-4" />
                        </span>
                        <h4 class="m-0 text-sm font-semibold text-[var(--color-text-primary)]">
                            {{ card.title }}
                        </h4>
                    </div>
                    <p class="m-0 text-xs leading-relaxed text-[var(--color-text-tertiary)]">
                        {{ card.desc }}
                    </p>
                </div>

                <div
                    class="flex items-center justify-between gap-2 border-0 border-t border-solid border-surface-4 pt-3"
                >
                    <span class="truncate font-mono text-xs text-[var(--color-text-tertiary)]">
                        {{ card.target }}
                    </span>
                    <Button type="outlined" size="sm" @click="openBrowse(card.kind)">
                        {{ formatMessage(messages.browseBtn) }}
                        <RightArrowIcon />
                    </Button>
                </div>
            </div>
        </div>
    </div>
</template>
