// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import assert from 'node:assert/strict'
import test from 'node:test'

import * as THREE from 'three'

import { createSolidSkinLayerGeometry, type SolidSkinLayerDefinition } from './solid-skin-layer.ts'

const HAT: SolidSkinLayerDefinition = {
    width: 8,
    height: 8,
    depth: 8,
    u: 32,
    v: 0,
    pixelScale: [1.18, 1.18, 1.18],
    centerOffset: [0, 0.00295, 0],
}

function pixels(...entries: Array<[number, number, number]>): Uint8ClampedArray {
    const result = new Uint8ClampedArray(64 * 64 * 4)
    for (const [u, v, alpha] of entries) result[(v * 64 + u) * 4 + 3] = alpha
    return result
}

function geometryFor(
    entries: Array<[number, number, number]>,
    definition: SolidSkinLayerDefinition = HAT,
) {
    const mesh = new THREE.Mesh(new THREE.BoxGeometry(0.5625, 0.5625, 0.5625))
    return createSolidSkinLayerGeometry(mesh, pixels(...entries), definition)!
}

test('maps all six Java atlas faces to the authored GLTF axes', () => {
    // Use off-center pixels to detect reversed U or V, including the back.
    const samples = [
        [42, 3, 5, 7, 4],
        [50, 3, 5, 0, 4],
        [42, 11, 5, 4, 0],
        [58, 11, 2, 4, 7],
        [34, 11, 7, 4, 5],
        [50, 11, 0, 4, 2],
    ]
    for (const [u, v, x, y, z] of samples) {
        const geometry = geometryFor([[u, v, 255]])
        assert.equal(geometry.getAttribute('position').count, 36)
        const center = geometry.boundingBox!.getCenter(new THREE.Vector3())
        for (const [axis, expected] of [x, y, z].entries()) {
            const distance = center.getComponent(axis) - HAT.centerOffset[axis]
            assert.equal(Math.floor((distance * 16) / HAT.pixelScale[axis] + 4), expected)
        }
    }
})

test('uses the canonical three-pixel-wide UV regions for slim arms', () => {
    const slimArm: SolidSkinLayerDefinition = {
        width: 3,
        height: 12,
        depth: 4,
        u: 40,
        v: 32,
        pixelScale: [1.15, 1.035, 1.15],
        centerOffset: [0.004615625, -0.00228125, 0],
    }
    const representativePixels: Array<[number, number, number]> = [
        [45, 33, 255],
        [48, 33, 255],
        [45, 40, 255],
        [52, 40, 255],
        [41, 40, 255],
        [48, 40, 255],
    ]

    for (const representativePixel of representativePixels) {
        const geometry = geometryFor([representativePixel], slimArm)
        assert.equal(geometry.getAttribute('position').count, 36)
    }
})

test('matches the mod default head voxel scale instead of the authored shell size', () => {
    const geometry = geometryFor([
        [40, 8, 255],
        [56, 15, 255],
    ])
    const size = geometry.boundingBox!.getSize(new THREE.Vector3())

    assert.ok(Math.abs(size.x - 8 * 1.18 * (1 / 16)) < 1e-6)
    assert.ok(Math.abs(size.y - 8 * 1.18 * (1 / 16)) < 1e-6)
    assert.ok(Math.abs(size.z - 8 * 1.18 * (1 / 16)) < 1e-6)
})

test('samples every extrusion face from the center of its source texel', () => {
    const geometry = geometryFor([[43, 11, 255]])
    const uv = geometry.getAttribute('uv') as THREE.BufferAttribute

    for (let index = 0; index < uv.count; index++) {
        assert.ok(Math.abs(uv.getX(index) - 43.5 / 64) < 1e-7)
        assert.ok(Math.abs(uv.getY(index) - 11.5 / 64) < 1e-7)
    }
})

test('keeps the opaque side facing a translucent neighbour', () => {
    const opaquePair = geometryFor([
        [42, 10, 255],
        [43, 10, 255],
    ])
    const translucentPair = geometryFor([
        [42, 10, 255],
        [43, 10, 128],
    ])

    assert.equal(
        translucentPair.getAttribute('position').count,
        opaquePair.getAttribute('position').count + 6,
    )
})

test('transparent regions produce no shell and opaque neighbors have no internal faces', () => {
    assert.equal(geometryFor([]).getAttribute('position').count, 0)
    const geometry = geometryFor([
        [42, 10, 255],
        [43, 10, 255],
    ])
    assert.equal(geometry.getAttribute('position').count, 10 * 6)
    for (const attribute of Object.values(geometry.attributes)) {
        assert.ok(attribute.array.every(Number.isFinite))
    }
    const depth = geometry.boundingBox!.getSize(new THREE.Vector3()).z
    assert.ok(Math.abs(depth * 16 - 1.23) < 1e-6)
})

test('three atlas faces paint one corner voxel without overlapping surfaces', () => {
    const geometry = geometryFor([
        [40, 8, 255],
        [39, 8, 255],
        [40, 7, 255],
    ])
    const normal = geometry.getAttribute('normal')
    const uv = geometry.getAttribute('uv')
    assert.equal(normal.count, 36)
    for (let i = 0; i < normal.count; i++) {
        const u = normal.getX(i) === 1 ? 39 : 40
        const v = normal.getZ(i) === -1 || normal.getX(i) === 1 ? 8 : 7
        assert.equal(uv.getX(i), (u + 0.5) / 64)
        assert.equal(uv.getY(i), (v + 0.5) / 64)
    }
})

test('an opaque stepped corner has exactly two oppositely wound triangles per edge', () => {
    const geometry = geometryFor([
        [40, 8, 255],
        [41, 8, 255],
        [40, 9, 255],
        [38, 8, 255],
    ])
    const positions = geometry.getAttribute('position')
    const edges = new Map<string, number>()
    const vertex = (i: number) => new THREE.Vector3().fromBufferAttribute(positions, i)
    for (let i = 0; i < positions.count; i += 3) {
        const triangle = [vertex(i), vertex(i + 1), vertex(i + 2)]
        const normal = new THREE.Triangle(...triangle).getNormal(new THREE.Vector3())
        assert.ok(
            normal.dot(
                new THREE.Vector3().fromBufferAttribute(geometry.getAttribute('normal'), i),
            ) > 0.999,
        )
        for (let j = 0; j < 3; j++) {
            const edge = [triangle[j].toArray(), triangle[(j + 1) % 3].toArray()].join('/')
            edges.set(edge, (edges.get(edge) ?? 0) + 1)
        }
    }
    assert.ok(edges.size > 0)
    for (const [edge, count] of edges) {
        assert.equal(count, 1)
        assert.equal(edges.get(edge.split('/').reverse().join('/')), 1)
    }
})
