<!-- SPDX-FileCopyrightText: 2026 Axolotl Team -->
<!-- SPDX-License-Identifier: GPL-3.0-only -->

<script lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'

let nextMaskId = 0
</script>

<script setup lang="ts">
const props = defineProps<{ active: boolean; label: string }>()
const emit = defineEmits<{ toggle: []; animationChange: [playing: boolean] }>()
const icon = ref<SVGSVGElement>()
const maskId = `lab-favorite-cut-${++nextMaskId}`
const cut = ref('')
const angle = ref(0)
const scale = ref(1)
let frame = 0

function stopAnimation() {
    cancelAnimationFrame(frame)
    const wasPlaying = cut.value !== ''
    cut.value = ''
    scale.value = 1
    if (wasPlaying) emit('animationChange', false)
}

// The reference curve runs right to left and bows clockwise in SVG coordinates.
// Each side follows the curve normal, with the width fading to zero at both ends.
function ribbon(progress: number) {
    const upper: string[] = []
    const lower: string[] = []
    for (let index = 0; index <= 18; index++) {
        const along = index / 18
        const t = progress * 1.42 - 0.42 + along * 0.42
        const x = 28 - 32 * t
        const y = 12 + 19 * t * (1 - t)
        const tangentY = 19 * (1 - 2 * t)
        const length = Math.hypot(32, tangentY)
        const width = 2.5 * Math.pow(along, 1.35) * Math.sqrt(1 - along) * 2.8
        const dx = (tangentY / length) * width
        const dy = (32 / length) * width
        upper.push(`${x + dx},${y + dy}`)
        lower.push(`${x - dx},${y - dy}`)
    }
    return `M${[...upper, ...lower.reverse()].join('L')}Z`
}

function toggle(event: MouseEvent) {
    stopAnimation()
    const bounds = icon.value?.getBoundingClientRect()
    const pointerType = (event as PointerEvent).pointerType
    const mouseClick = event.detail > 0 && (!pointerType || pointerType === 'mouse')
    if (
        !props.active &&
        bounds &&
        mouseClick &&
        !matchMedia('(prefers-reduced-motion: reduce)').matches
    ) {
        angle.value =
            (Math.atan2(
                event.clientY - (bounds.top + bounds.height / 2),
                event.clientX - (bounds.left + bounds.width / 2),
            ) *
                180) /
            Math.PI
        const started = performance.now()
        cut.value = ribbon(0)
        emit('animationChange', true)
        const tick = (now: number) => {
            const progress = Math.min(1, (now - started) / 400)
            if (progress === 1) {
                stopAnimation()
                return
            }
            cut.value = ribbon(progress * progress * (3 - 2 * progress))
            scale.value = 1 + Math.sin(progress * Math.PI * 2) * (1 - progress) * 0.09
            frame = requestAnimationFrame(tick)
        }
        frame = requestAnimationFrame(tick)
    }
    emit('toggle')
}

watch(
    () => props.active,
    (active) => {
        if (!active) stopAnimation()
    },
)
onBeforeUnmount(stopAnimation)
</script>

<template>
    <button type="button" :aria-label="label" :aria-pressed="active" @click="toggle">
        <svg
            ref="icon"
            aria-hidden="true"
            class="size-5"
            :class="active ? 'text-brand' : 'text-[var(--color-text-tertiary)]'"
            :style="{ transform: `scale(${scale})` }"
            viewBox="0 0 24 24"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
        >
            <defs v-if="cut">
                <mask :id="maskId" maskUnits="userSpaceOnUse" x="0" y="0" width="24" height="24">
                    <rect width="24" height="24" fill="white" stroke="none" />
                    <path
                        :d="cut"
                        :transform="`rotate(${angle} 12 12)`"
                        fill="black"
                        stroke="none"
                    />
                </mask>
            </defs>
            <polygon
                points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2"
                :fill="active ? 'currentColor' : 'none'"
                :mask="cut ? `url(#${maskId})` : undefined"
            />
        </svg>
    </button>
</template>
