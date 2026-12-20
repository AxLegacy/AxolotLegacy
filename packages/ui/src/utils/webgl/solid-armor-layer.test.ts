// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import assert from 'node:assert/strict'
import test from 'node:test'

import * as THREE from 'three'

import { createSolidArmorGeometry, TRIM_RELIEF_OFFSET } from './solid-armor-layer.ts'

function armorPixels(...entries: Array<[number, number, number]>): Uint8ClampedArray {
    const result = new Uint8ClampedArray(64 * 32 * 4)
    for (const [u, v, alpha] of entries) {
        result[(v * 64 + u) * 4 + 3] = alpha
    }
    return result
}

function filledArmorPixels(): Uint8ClampedArray {
    return new Uint8ClampedArray(64 * 32 * 4).fill(255)
}

test('outer helmet clears the 3D hat layer and samples 64x32 texel centers', () => {
    const source = new THREE.BoxGeometry(8 / 16, 8 / 16, 8 / 16)
    const full = createSolidArmorGeometry(source, filledArmorPixels(), 'outer', 'head')!
    const size = full.boundingBox!.getSize(new THREE.Vector3())

    assert.ok(Math.abs(size.x - 9.9 / 16) < 1e-6)
    assert.ok(Math.abs(size.y - 9.8 / 16) < 1e-6)
    assert.ok(Math.abs(size.z - 9.9 / 16) < 1e-6)

    const single = createSolidArmorGeometry(source, armorPixels([10, 10, 255]), 'outer', 'head')!
    assert.equal(single.getAttribute('position').count, 36)
    const uv = single.getAttribute('uv') as THREE.BufferAttribute
    for (let index = 0; index < uv.count; index++) {
        assert.ok(Math.abs(uv.getX(index) - 10.5 / 64) < 1e-7)
        assert.ok(Math.abs(uv.getY(index) - 10.5 / 32) < 1e-7)
    }
})

test('slim arms expand outward cleanly and keep pauldrons outside chestplate trims', () => {
    const rightSource = new THREE.BoxGeometry(3 / 16, 12 / 16, 4 / 16).translate(11 / 32, 0, 0)
    const leftSource = new THREE.BoxGeometry(3 / 16, 12 / 16, 4 / 16).translate(-11 / 32, 0, 0)
    const bodySource = new THREE.BoxGeometry(8 / 16, 12 / 16, 4 / 16)

    const right = createSolidArmorGeometry(
        rightSource,
        filledArmorPixels(),
        'outer',
        'rightArm',
    )!.boundingBox!
    const left = createSolidArmorGeometry(
        leftSource,
        filledArmorPixels(),
        'outer',
        'leftArm',
    )!.boundingBox!
    const bodyTrim = createSolidArmorGeometry(bodySource, filledArmorPixels(), 'outer', 'body', {
        reliefOffset: TRIM_RELIEF_OFFSET,
    })!.boundingBox!

    // Outer shoulder edges mirror symmetrically; inner armpit stays tight around x = ±4px.
    assert.ok(Math.abs(right.max.x + left.min.x) < 1e-6)
    assert.ok(Math.abs(right.min.x + left.max.x) < 1e-6)
    assert.ok(right.min.x > 3.5 / 16)
    // Pauldron base stays strictly outside chestplate trim on front/back and shoulder top.
    assert.ok(right.max.z > bodyTrim.max.z)
    assert.ok(right.max.y > bodyTrim.max.y)
})

test('left arm and left leg mirror horizontal positions and outside faces', () => {
    const limbSource = new THREE.BoxGeometry(4 / 16, 12 / 16, 4 / 16)

    // Front-top pixel on the shared outside region of arms (u=43, v=20).
    const rightArm = createSolidArmorGeometry(
        limbSource,
        armorPixels([43, 20, 255]),
        'outer',
        'rightArm',
    )!
    const leftArm = createSolidArmorGeometry(
        limbSource,
        armorPixels([43, 20, 255]),
        'outer',
        'leftArm',
    )!
    assert.ok(rightArm.boundingBox!.getCenter(new THREE.Vector3()).x > 0)
    assert.ok(leftArm.boundingBox!.getCenter(new THREE.Vector3()).x < 0)
    assert.ok(rightArm.boundingBox!.getCenter(new THREE.Vector3()).z < 0)
    assert.ok(leftArm.boundingBox!.getCenter(new THREE.Vector3()).z < 0)

    // Front-top pixel on the shared outside region of legs (u=3, v=20).
    const rightLeg = createSolidArmorGeometry(
        limbSource,
        armorPixels([3, 20, 255]),
        'leggings',
        'rightLeg',
    )!
    const leftLeg = createSolidArmorGeometry(
        limbSource,
        armorPixels([3, 20, 255]),
        'leggings',
        'leftLeg',
    )!
    assert.ok(rightLeg.boundingBox!.getCenter(new THREE.Vector3()).x > 0)
    assert.ok(leftLeg.boundingBox!.getCenter(new THREE.Vector3()).x < 0)
})

test('adjacent armor parts and trims follow a strict non-interleaving depth hierarchy', () => {
    const bodySource = new THREE.BoxGeometry(8 / 16, 12 / 16, 4 / 16)
    const armSource = new THREE.BoxGeometry(4 / 16, 12 / 16, 4 / 16)
    const legSource = new THREE.BoxGeometry(4 / 16, 12 / 16, 4 / 16)

    const depth = (
        source: THREE.BufferGeometry,
        layer: 'outer' | 'leggings',
        part: 'body' | 'rightArm' | 'rightLeg' | 'leftLeg',
        reliefOffset = 0,
    ) =>
        createSolidArmorGeometry(source, filledArmorPixels(), layer, part, {
            reliefOffset,
        })!.boundingBox!.max.z

    const leftLeggingsTrim = depth(legSource, 'leggings', 'leftLeg', TRIM_RELIEF_OFFSET)
    const rightLeggingsBase = depth(legSource, 'leggings', 'rightLeg')
    const rightLeggingsTrim = depth(legSource, 'leggings', 'rightLeg', TRIM_RELIEF_OFFSET)
    const bodyLeggingsBase = depth(bodySource, 'leggings', 'body')
    const bodyLeggingsTrim = depth(bodySource, 'leggings', 'body', TRIM_RELIEF_OFFSET)
    const leftBootsBase = depth(legSource, 'outer', 'leftLeg')
    const leftBootsTrim = depth(legSource, 'outer', 'leftLeg', TRIM_RELIEF_OFFSET)
    const rightBootsBase = depth(legSource, 'outer', 'rightLeg')
    const chestBodyBase = depth(bodySource, 'outer', 'body')
    const chestBodyTrim = depth(bodySource, 'outer', 'body', TRIM_RELIEF_OFFSET)
    const chestArmBase = depth(armSource, 'outer', 'rightArm')

    assert.ok(leftLeggingsTrim < rightLeggingsBase)
    assert.ok(rightLeggingsTrim < bodyLeggingsBase)
    assert.ok(bodyLeggingsTrim < leftBootsBase)
    assert.ok(leftBootsTrim < rightBootsBase)
    assert.ok(bodyLeggingsTrim < chestBodyBase)
    assert.ok(chestBodyTrim < chestArmBase)

    // Leggings body trim stays strictly inside chestplate body on X as well.
    const bodyLeggingsTrimX = createSolidArmorGeometry(
        bodySource,
        filledArmorPixels(),
        'leggings',
        'body',
        { reliefOffset: TRIM_RELIEF_OFFSET },
    )!.boundingBox!.max.x
    const chestBodyX = createSolidArmorGeometry(
        bodySource,
        filledArmorPixels(),
        'outer',
        'body',
    )!.boundingBox!.max.x
    assert.ok(bodyLeggingsTrimX < chestBodyX)
})

test('produces watertight manifold voxels with culled internal faces and empty geometry when transparent', () => {
    const bodySource = new THREE.BoxGeometry(8 / 16, 12 / 16, 4 / 16)
    assert.equal(
        createSolidArmorGeometry(bodySource, armorPixels(), 'outer', 'body')!.getAttribute(
            'position',
        ).count,
        0,
    )

    const pair = createSolidArmorGeometry(
        bodySource,
        armorPixels([20, 20, 255], [21, 20, 255]),
        'outer',
        'body',
    )!
    assert.equal(pair.getAttribute('position').count, 10 * 6)
    assert.equal(pair.userData.hasTranslucentPixels, false)

    const corner = createSolidArmorGeometry(
        bodySource,
        armorPixels([20, 20, 255], [21, 20, 255], [20, 21, 255], [19, 20, 255]),
        'outer',
        'body',
    )!
    for (const attribute of Object.values(corner.attributes)) {
        assert.ok(attribute.array.every(Number.isFinite))
    }

    const positions = corner.getAttribute('position')
    const normals = corner.getAttribute('normal')
    const edges = new Map<string, number>()
    const vertex = (i: number) => new THREE.Vector3().fromBufferAttribute(positions, i)
    for (let i = 0; i < positions.count; i += 3) {
        const triangle = [vertex(i), vertex(i + 1), vertex(i + 2)]
        const normal = new THREE.Triangle(...triangle).getNormal(new THREE.Vector3())
        assert.ok(normal.dot(new THREE.Vector3().fromBufferAttribute(normals, i)) > 0.999)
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
