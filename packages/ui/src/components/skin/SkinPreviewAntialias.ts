// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { useLoop } from '@tresjs/core'
import { ShaderMaterial, Vector2, WebGLRenderTarget } from 'three'
import { FullScreenQuad } from 'three/examples/jsm/postprocessing/Pass.js'
import { FXAAShader } from 'three/examples/jsm/shaders/FXAAShader.js'
import { defineComponent, onBeforeUnmount } from 'vue'

// Drive FXAA with coverage instead of brightness. A fully opaque neighborhood
// bypasses the filter, even across sharp black and white skin pixels.
const fragmentShader = FXAAShader.fragmentShader
    .replace(/return dot\( Sample\( tex2D, uv \)\.rgb,.*?;/, 'return Sample( tex2D, uv ).a;')
    .replace(
        'gl_FragColor = ApplyFXAA( tDiffuse, resolution.xy, vUv );',
        `
        vec4 sampleColor = ApplyFXAA(tDiffuse, resolution.xy, vUv);
        // MSAA resolves into premultiplied linear RGB. Encode straight color
        // before restoring coverage for the transparent browser canvas.
        gl_FragColor = vec4(sampleColor.rgb / max(sampleColor.a, 0.00001), sampleColor.a);
        #include <colorspace_fragment>
        gl_FragColor.rgb *= gl_FragColor.a;
    `,
    )

export default defineComponent({
    name: 'SkinPreviewAntialias',
    setup() {
        const target = new WebGLRenderTarget(1, 1, { samples: 4 })
        const size = new Vector2()
        const resolution = new Vector2()
        const material = new ShaderMaterial({
            uniforms: { tDiffuse: { value: target.texture }, resolution: { value: resolution } },
            vertexShader: FXAAShader.vertexShader,
            fragmentShader,
            depthTest: false,
            depthWrite: false,
        })
        const quad = new FullScreenQuad(material)
        const { off } = useLoop().render(({ camera, scene, renderer }) => {
            if (!camera) return
            renderer.getDrawingBufferSize(size)
            if (!size.x || !size.y) return
            target.setSize(size.x, size.y)
            resolution.set(1 / size.x, 1 / size.y)
            const previous = renderer.getRenderTarget()
            renderer.setRenderTarget(target)
            try {
                renderer.render(scene, camera)
            } finally {
                renderer.setRenderTarget(previous)
            }
            quad.render(renderer)
        })
        onBeforeUnmount(() => {
            off()
            quad.dispose()
            material.dispose()
            target.dispose()
        })
        return () => null
    },
})
