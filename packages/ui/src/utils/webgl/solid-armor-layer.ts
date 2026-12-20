// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import * as THREE from 'three'

import type { ArmorBodyPart, ArmorGeometryLayer } from './armor-geometry'

const TEXTURE_WIDTH = 64
const TEXTURE_HEIGHT = 32
const MODEL_PIXEL_SIZE = 1 / 16
const CLASSIC_ARM_WIDTH = 4 * MODEL_PIXEL_SIZE

// Raised 3D relief for armor trims. Every adjacent part's Z/Y depth step below
// exceeds this value so one part's trim can never interleave with a neighbor's base.
export const TRIM_RELIEF_OFFSET = 0.08 * MODEL_PIXEL_SIZE

interface PartPaddingPixels {
    negX: number
    posX: number
    negY: number
    posY: number
    negZ: number
    posZ: number
}

// Per-side outward padding (in model pixels) chosen so:
// 1. Every armor shell clears the 3D skin outer layers (Hat +0.72, Body +0.30, Arm +0.316, Leg +0.284).
// 2. Contact seams (armpit, waist, inner thigh/ankle) stay compact instead of stabbing through neighbors.
// 3. Depth order is strictly non-interleaving even with +0.08px trim relief:
//    leftLeg leggings (0.34..0.42) < rightLeg leggings (0.44..0.52) < body leggings (0.54..0.62)
//    < leftLeg boots (0.70..0.78) < rightLeg boots (0.80..0.88)
//    < body chestplate (0.84..0.92) < arm pauldrons (0.96..1.04).
const ARMOR_PADDING: Record<ArmorGeometryLayer, Record<ArmorBodyPart, PartPaddingPixels>> = {
    outer: {
        head: { negX: 0.95, posX: 0.95, negY: 0.85, posY: 0.95, negZ: 0.95, posZ: 0.95 },
        body: { negX: 0.42, posX: 0.42, negY: 0.38, posY: 0.5, negZ: 0.84, posZ: 0.84 },
        // In player GLTF, +X is the player's right (outside of rightArm) and -X is left (outside of leftArm).
        rightArm: { negX: 0.22, posX: 0.88, negY: 0.35, posY: 0.62, negZ: 0.96, posZ: 0.96 },
        leftArm: { negX: 0.88, posX: 0.22, negY: 0.35, posY: 0.62, negZ: 0.96, posZ: 0.96 },
        rightLeg: { negX: 0.16, posX: 0.8, negY: 0.6, posY: 0.35, negZ: 0.8, posZ: 0.8 },
        leftLeg: { negX: 0.76, posX: 0.16, negY: 0.6, posY: 0.35, negZ: 0.7, posZ: 0.7 },
    },
    leggings: {
        head: { negX: 0.5, posX: 0.5, negY: 0.5, posY: 0.5, negZ: 0.5, posZ: 0.5 },
        body: { negX: 0.28, posX: 0.28, negY: 0.28, posY: 0.28, negZ: 0.54, posZ: 0.54 },
        rightArm: { negX: 0.22, posX: 0.5, negY: 0.3, posY: 0.3, negZ: 0.54, posZ: 0.54 },
        leftArm: { negX: 0.5, posX: 0.22, negY: 0.3, posY: 0.3, negZ: 0.54, posZ: 0.54 },
        rightLeg: { negX: 0.12, posX: 0.44, negY: 0.25, posY: 0.25, negZ: 0.44, posZ: 0.44 },
        leftLeg: { negX: 0.4, posX: 0.12, negY: 0.25, posY: 0.25, negZ: 0.34, posZ: 0.34 },
    },
}

type Face = 'down' | 'up' | 'north' | 'south' | 'west' | 'east'
type VoxelPosition = { x: number; y: number; z: number }
type UvPosition = { u: number; v: number }
type Point = [number, number, number]

interface ArmorPartAtlasDefinition {
    width: number
    height: number
    depth: number
    u: number
    v: number
    mirrored: boolean
}

const ARMOR_PART_ATLAS: Record<ArmorBodyPart, ArmorPartAtlasDefinition> = {
    head: { width: 8, height: 8, depth: 8, u: 0, v: 0, mirrored: false },
    body: { width: 8, height: 12, depth: 4, u: 16, v: 16, mirrored: false },
    rightArm: { width: 4, height: 12, depth: 4, u: 40, v: 16, mirrored: false },
    leftArm: { width: 4, height: 12, depth: 4, u: 40, v: 16, mirrored: true },
    rightLeg: { width: 4, height: 12, depth: 4, u: 0, v: 16, mirrored: false },
    leftLeg: { width: 4, height: 12, depth: 4, u: 0, v: 16, mirrored: true },
}

const FACES: readonly Face[] = ['down', 'up', 'north', 'south', 'west', 'east']
const FACE_STEP: Record<Face, VoxelPosition> = {
    down: { x: 0, y: -1, z: 0 },
    up: { x: 0, y: 1, z: 0 },
    north: { x: 0, y: 0, z: -1 },
    south: { x: 0, y: 0, z: 1 },
    west: { x: -1, y: 0, z: 0 },
    east: { x: 1, y: 0, z: 0 },
}
const GEOMETRY_FACE: Record<Face, Face> = {
    down: 'up',
    up: 'down',
    north: 'north',
    south: 'south',
    west: 'east',
    east: 'west',
}

const CORNERS: Record<Face, Point[]> = {
    north: [
        [1, 0, 0],
        [0, 0, 0],
        [0, 1, 0],
        [1, 1, 0],
    ],
    south: [
        [0, 0, 1],
        [1, 0, 1],
        [1, 1, 1],
        [0, 1, 1],
    ],
    down: [
        [0, 0, 0],
        [1, 0, 0],
        [1, 0, 1],
        [0, 0, 1],
    ],
    up: [
        [0, 1, 1],
        [1, 1, 1],
        [1, 1, 0],
        [0, 1, 0],
    ],
    west: [
        [0, 0, 0],
        [0, 0, 1],
        [0, 1, 1],
        [0, 1, 0],
    ],
    east: [
        [1, 0, 1],
        [1, 0, 0],
        [1, 1, 0],
        [1, 1, 1],
    ],
}

interface Cell {
    position: VoxelPosition
    texels: Partial<Record<Face, UvPosition>>
    fill: UvPosition
}

function isArm(bodyPart: ArmorBodyPart): boolean {
    return bodyPart === 'rightArm' || bodyPart === 'leftArm'
}

function alpha(pixels: Uint8ClampedArray, uv: UvPosition): number {
    if (uv.u < 0 || uv.v < 0 || uv.u >= TEXTURE_WIDTH || uv.v >= TEXTURE_HEIGHT) return 0
    return pixels[(uv.v * TEXTURE_WIDTH + uv.u) * 4 + 3]
}

function faceSize(d: ArmorPartAtlasDefinition, face: Face): UvPosition {
    if (face === 'down' || face === 'up') return { u: d.width, v: d.depth }
    if (face === 'north' || face === 'south') return { u: d.width, v: d.height }
    return { u: d.depth, v: d.height }
}

function textureUv(d: ArmorPartAtlasDefinition, face: Face, uv: UvPosition): UvPosition {
    if (face === 'down') return { u: d.u + d.depth + uv.u, v: d.v + uv.v }
    if (face === 'up') return { u: d.u + d.depth + d.width + uv.u, v: d.v + uv.v }
    if (face === 'north') return { u: d.u + d.depth + uv.u, v: d.v + d.depth + uv.v }
    if (face === 'south') {
        return { u: d.u + d.depth + d.width + d.depth + uv.u, v: d.v + d.depth + uv.v }
    }
    if (face === 'west') return { u: d.u + uv.u, v: d.v + d.depth + uv.v }
    return { u: d.u + d.depth + d.width + uv.u, v: d.v + d.depth + uv.v }
}

function uvToVoxel(d: ArmorPartAtlasDefinition, face: Face, uv: UvPosition): VoxelPosition {
    if (face === 'down') return { x: uv.u, y: 0, z: d.depth - 1 - uv.v }
    if (face === 'up') return { x: uv.u, y: d.height - 1, z: d.depth - 1 - uv.v }
    if (face === 'north') return { x: uv.u, y: uv.v, z: 0 }
    if (face === 'south') return { x: d.width - 1 - uv.u, y: uv.v, z: d.depth - 1 }
    if (face === 'west') return { x: 0, y: uv.v, z: d.depth - 1 - uv.u }
    return { x: d.width - 1, y: uv.v, z: uv.u }
}

function mirrorFace(face: Face): Face {
    if (face === 'west') return 'east'
    if (face === 'east') return 'west'
    return face
}

function pixelUv(uv: UvPosition): [number, number] {
    return [(uv.u + 0.5) / TEXTURE_WIDTH, (uv.v + 0.5) / TEXTURE_HEIGHT]
}

function uniformGrid(min: number, max: number, count: number): number[] {
    const step = (max - min) / count
    return Array.from({ length: count + 1 }, (_, index) => min + index * step)
}

function computeTargetBounds(
    source: THREE.BufferGeometry,
    layer: ArmorGeometryLayer,
    bodyPart: ArmorBodyPart,
    reliefOffset: number,
): { min: THREE.Vector3; max: THREE.Vector3 } {
    const position = source.getAttribute('position') as THREE.BufferAttribute | undefined
    if (!position) throw new Error('Armor source geometry has no position attribute')

    const bounds = new THREE.Box3().setFromBufferAttribute(position)
    const min = bounds.min.clone()
    const max = bounds.max.clone()
    const sourceWidth = max.x - min.x

    if (isArm(bodyPart) && sourceWidth < CLASSIC_ARM_WIDTH) {
        const missingWidth = CLASSIC_ARM_WIDTH - sourceWidth
        // Slim arms share their inner edge with classic arms; expand outward.
        if (bodyPart === 'rightArm') {
            max.x += missingWidth
        } else {
            min.x -= missingWidth
        }
    }

    const pad = ARMOR_PADDING[layer][bodyPart]
    min.x -= pad.negX * MODEL_PIXEL_SIZE + reliefOffset
    max.x += pad.posX * MODEL_PIXEL_SIZE + reliefOffset
    min.y -= pad.negY * MODEL_PIXEL_SIZE + reliefOffset
    max.y += pad.posY * MODEL_PIXEL_SIZE + reliefOffset
    min.z -= pad.negZ * MODEL_PIXEL_SIZE + reliefOffset
    max.z += pad.posZ * MODEL_PIXEL_SIZE + reliefOffset

    return { min, max }
}

export interface SolidArmorGeometryOptions {
    /** Extra outward offset (in model units) for raised trim relief voxels. */
    reliefOffset?: number
}

/**
 * Builds a watertight 3D voxel shell for a 64x32 vanilla armor or trim atlas.
 * Each opaque texel becomes a solid voxel with shared lattice vertices and
 * culled interior faces so visors, collars, pauldrons, and trims have physical
 * thickness without T-junction seams.
 */
export function createSolidArmorGeometry(
    source: THREE.BufferGeometry,
    pixels: Uint8ClampedArray,
    layer: ArmorGeometryLayer,
    bodyPart: ArmorBodyPart,
    options: SolidArmorGeometryOptions = {},
): THREE.BufferGeometry | null {
    if (pixels.length < TEXTURE_WIDTH * TEXTURE_HEIGHT * 4) return null

    const definition = ARMOR_PART_ATLAS[bodyPart]
    const reliefOffset = options.reliefOffset ?? 0
    const { min, max } = computeTargetBounds(source, layer, bodyPart, reliefOffset)
    const xs = uniformGrid(min.x, max.x, definition.width)
    const ys = uniformGrid(min.y, max.y, definition.height)
    const zs = uniformGrid(min.z, max.z, definition.depth)

    const key = (x: number, y: number, z: number) =>
        x + (definition.width + 2) * (y + (definition.height + 2) * z)
    const cells = new Map<number, Cell>()

    for (const face of FACES) {
        const faceDimensions = faceSize(definition, face)
        for (let u = 0; u < faceDimensions.u; u++) {
            for (let v = 0; v < faceDimensions.v; v++) {
                const texel = textureUv(definition, face, { u, v })
                const opacity = alpha(pixels, texel)
                if (!opacity) continue

                const pos = uvToVoxel(definition, face, { u, v })
                const targetFace = definition.mirrored ? mirrorFace(face) : face
                if (definition.mirrored) {
                    pos.x = definition.width - 1 - pos.x
                }

                const id = key(pos.x, pos.y, pos.z)
                let cell = cells.get(id)
                if (!cell) {
                    cell = { position: pos, texels: {}, fill: texel }
                    cells.set(id, cell)
                }
                cell.texels[targetFace] = texel
                if (opacity > alpha(pixels, cell.fill)) cell.fill = texel
            }
        }
    }

    const positions: number[] = []
    const normals: number[] = []
    const uvs: number[] = []
    let translucent = false

    for (const {
        position: { x, y, z },
        texels,
        fill,
    } of cells.values()) {
        for (const face of FACES) {
            const step = FACE_STEP[face]
            const neighbor = cells.get(key(x + step.x, y + step.y, z + step.z))
            if (neighbor && alpha(pixels, neighbor.fill) === 255) continue

            const texel = texels[face] ?? fill
            translucent ||= alpha(pixels, texel) < 255
            const [u, v] = pixelUv(texel)
            const direction = GEOMETRY_FACE[face]
            const normal = FACE_STEP[direction]
            const quad = CORNERS[direction]

            for (const index of [0, 1, 2, 0, 2, 3]) {
                const [dx, dy, dz] = quad[index]
                positions.push(
                    xs[definition.width - 1 - x + dx],
                    ys[definition.height - 1 - y + dy],
                    zs[z + dz],
                )
                normals.push(normal.x, normal.y, normal.z)
                uvs.push(u, v)
            }
        }
    }

    const geometry = new THREE.BufferGeometry()
    geometry.userData.hasTranslucentPixels = translucent
    geometry.setAttribute('position', new THREE.Float32BufferAttribute(positions, 3))
    geometry.setAttribute('normal', new THREE.Float32BufferAttribute(normals, 3))
    geometry.setAttribute('uv', new THREE.Float32BufferAttribute(uvs, 2))
    geometry.computeBoundingBox()
    geometry.computeBoundingSphere()
    return geometry
}
