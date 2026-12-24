<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script setup lang="ts">
withDefaults(defineProps<{ size?: number }>(), { size: undefined })
</script>

<template>
    <svg
        xmlns="http://www.w3.org/2000/svg"
        viewBox="0 0 24 24"
        fill="currentColor"
        fill-rule="evenodd"
        :style="size ? { height: `${size}px`, width: `${size}px` } : undefined"
        aria-hidden="true"
    >
        <path d="M0.6 2h12l-2.16 3H0.6V2zm22.8 20h-12l2.16-3h9.84v3zM24 2L9.6 22H0L14.4 2H24z" />
    </svg>
</template>
