// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import * as THREE from 'three'

export interface SolidSkinLayerDefinition {
    width: number
    height: number
    depth: number
    u: number
    v: number
    pixelScale: readonly [number, number, number]
    centerOffset: readonly [number, number, number]
}

type Face = 'down' | 'up' | 'north' | 'south' | 'west' | 'east'
type VoxelPosition = { x: number; y: number; z: number }
type UvPosition = { u: number; v: number }
type Point = [number, number, number]

const TEXTURE_SIZE = 64
const MODEL_PIXEL_SIZE = 1 / 16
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

function alpha(pixels: Uint8ClampedArray, uv: UvPosition): number {
    if (uv.u < 0 || uv.v < 0 || uv.u >= TEXTURE_SIZE || uv.v >= TEXTURE_SIZE) return 0
    return pixels[(uv.v * TEXTURE_SIZE + uv.u) * 4 + 3]
}

function faceSize(d: SolidSkinLayerDefinition, face: Face): UvPosition {
    if (face === 'down' || face === 'up') return { u: d.width, v: d.depth }
    if (face === 'north' || face === 'south') return { u: d.width, v: d.height }
    return { u: d.depth, v: d.height }
}

function textureUv(d: SolidSkinLayerDefinition, face: Face, uv: UvPosition): UvPosition {
    if (face === 'down') return { u: d.u + d.depth + uv.u, v: d.v + uv.v }
    if (face === 'up') return { u: d.u + d.depth + d.width + uv.u, v: d.v + uv.v }
    if (face === 'north') return { u: d.u + d.depth + uv.u, v: d.v + d.depth + uv.v }
    if (face === 'south') {
        return { u: d.u + d.depth + d.width + d.depth + uv.u, v: d.v + d.depth + uv.v }
    }
    if (face === 'west') return { u: d.u + uv.u, v: d.v + d.depth + uv.v }
    return { u: d.u + d.depth + d.width + uv.u, v: d.v + d.depth + uv.v }
}

function uvToVoxel(d: SolidSkinLayerDefinition, face: Face, uv: UvPosition): VoxelPosition {
    if (face === 'down') return { x: uv.u, y: 0, z: d.depth - 1 - uv.v }
    if (face === 'up') return { x: uv.u, y: d.height - 1, z: d.depth - 1 - uv.v }
    if (face === 'north') return { x: uv.u, y: uv.v, z: 0 }
    if (face === 'south') return { x: d.width - 1 - uv.u, y: uv.v, z: d.depth - 1 }
    if (face === 'west') return { x: 0, y: uv.v, z: d.depth - 1 - uv.u }
    return { x: d.width - 1, y: uv.v, z: uv.u }
}

function pixelUv(uv: UvPosition): [number, number] {
    return [(uv.u + 0.5) / TEXTURE_SIZE, (uv.v + 0.5) / TEXTURE_SIZE]
}

// Each corner is a lattice index. Adjacent quads use exactly the same
// coordinates even across atlas seams, with independent normals and UVs.
const corners: Record<Face, Point[]> = {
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

// Extend the first and last cells inwards without moving the outer silhouette.
// Moving shared grid planes (rather than growing individual cubes) keeps every
// edge aligned, including those around cutouts and on three-pixel arms.
function grid(center: number, count: number, scale: number) {
    return Array.from({ length: count + 1 }, (_, i) => {
        const inset = i === 1 ? 0.05 : i === count - 1 ? -0.05 : 0
        return center + ((i - count / 2) * scale + inset) * MODEL_PIXEL_SIZE
    })
}

export function createSolidSkinLayerGeometry(
    mesh: THREE.Mesh,
    pixels: Uint8ClampedArray,
    d: SolidSkinLayerDefinition,
): THREE.BufferGeometry | null {
    const position = mesh.geometry.getAttribute('position') as THREE.BufferAttribute | undefined
    if (!position || pixels.length < TEXTURE_SIZE * TEXTURE_SIZE * 4) return null

    const center = new THREE.Box3()
        .setFromBufferAttribute(position)
        .getCenter(new THREE.Vector3())
        .add(new THREE.Vector3(...d.centerOffset))
    const xs = grid(center.x, d.width, d.pixelScale[0])
    const ys = grid(center.y, d.height, d.pixelScale[1])
    const zs = grid(center.z, d.depth, d.pixelScale[2])

    // One empty cell of padding prevents neighbors wrapping to the next row.
    const key = (x: number, y: number, z: number) => x + (d.width + 2) * (y + (d.height + 2) * z)
    const cells = new Map<number, Cell>()
    for (const face of FACES) {
        const size = faceSize(d, face)
        for (let u = 0; u < size.u; u++) {
            for (let v = 0; v < size.v; v++) {
                const texel = textureUv(d, face, { u, v })
                const opacity = alpha(pixels, texel)
                if (!opacity) continue
                const pos = uvToVoxel(d, face, { u, v })
                const id = key(pos.x, pos.y, pos.z)
                // Two or three atlas faces can paint the same edge voxel.
                // Emit it once, retaining each outward face's authored color.
                let cell = cells.get(id)
                if (!cell) {
                    cell = { position: pos, texels: {}, fill: texel }
                    cells.set(id, cell)
                }
                cell.texels[face] = texel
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
            const quad = corners[direction]
            for (const index of [0, 1, 2, 0, 2, 3]) {
                const [dx, dy, dz] = quad[index]
                positions.push(xs[d.width - 1 - x + dx], ys[d.height - 1 - y + dy], zs[z + dz])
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
