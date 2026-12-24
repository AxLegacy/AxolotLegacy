<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
import { CheckIcon } from '@modrinth/assets'
import { ConfirmModal, defineMessages, useVIntl } from '@modrinth/ui'
import { ref } from 'vue'

import { useActionConfirmation } from '@/composables/useActionConfirmation'

const { formatMessage } = useVIntl()
const messages = defineMessages({
    title: { id: 'app.java.external.title', defaultMessage: 'Use Java from this storage device?' },
    body: {
        id: 'app.java.external.body',
        defaultMessage:
            'This Java installation is on external, network or unrecognized storage. Games cannot start while it is unavailable.\n\n{path}',
    },
    use: { id: 'app.java.external.use', defaultMessage: 'Use this Java' },
})

const { modal: confirmation, ask, onHide, proceed } = useActionConfirmation()
const path = ref('')
let asking = false

async function confirm(runtimePath: string): Promise<boolean> {
    if (asking) return false
    asking = true
    path.value = runtimePath
    try {
        return await ask()
    } finally {
        asking = false
    }
}

defineExpose({ confirm })
</script>

<template>
    <ConfirmModal
        ref="confirmation"
        :danger="false"
        :title="formatMessage(messages.title)"
        :proceed-icon="CheckIcon"
        :proceed-label="formatMessage(messages.use)"
        :on-hide="onHide"
        @proceed="proceed"
    >
        <p class="m-0 whitespace-pre-wrap break-words">
            {{ formatMessage(messages.body, { path }) }}
        </p>
    </ConfirmModal>
</template>
