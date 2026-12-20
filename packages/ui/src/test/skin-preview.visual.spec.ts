// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { expect, it } from 'vitest'

import SkinPreviewRenderer from '../components/skin/SkinPreviewRenderer.vue'
import { mountThemed, waitFor } from './visual-harness'

it('renders a transparent, antialiased skin silhouette at the preview resolution', async () => {
    const skin = document.createElement('canvas')
    skin.width = skin.height = 64
    const ctx = skin.getContext('2d')!
    ctx.fillStyle = '#ff4400'
    ctx.fillRect(0, 0, 64, 64)
    const wrapper = await mountThemed(
        SkinPreviewRenderer,
        {
            textureSrc: skin.toDataURL(),
            initialRotation: Math.PI / 8,
        },
        'dark',
        { attrs: { style: 'width:160px;height:240px' } },
    )
    try {
        const canvas = wrapper.get('canvas').element as HTMLCanvasElement
        const gl = canvas.getContext('webgl2')!
        await waitFor(() => canvas.width >= 240 && canvas.classList.contains('opacity-100'), {
            timeoutMs: 20000,
            label: 'skin preview',
        })
        const pixels = new Uint8Array(canvas.width * canvas.height * 4)
        await waitFor(
            () => {
                gl.readPixels(0, 0, canvas.width, canvas.height, gl.RGBA, gl.UNSIGNED_BYTE, pixels)
                return pixels.some((value, index) => index % 4 === 3 && value === 255)
            },
            { timeoutMs: 10000, label: 'opaque player' },
        )
        expect(pixels[3]).toBe(0)
        expect(
            pixels.some(
                (value, index) =>
                    index % 4 === 3 &&
                    // Reject the few coverage levels that 4x MSAA alone can produce.
                    Math.abs(value - Math.round(value / 64) * 64) > 3 &&
                    pixels[index - 3] > pixels[index - 1],
            ),
        ).toBe(true)
    } finally {
        wrapper.unmount()
    }
}, 45000)
