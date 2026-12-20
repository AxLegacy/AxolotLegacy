// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import * as THREE from 'three'

import {
    type ArmorTextureLayer,
    getArmorTextureUrl,
    getLeatherOverlayUrl,
    getTrimPaletteUrl,
    getTrimPatternTextureUrl,
    getTrimSourcePaletteUrl,
} from '../../composables/skin-rendering/armor-preview-assets'
import type {
    ArmorMaterial,
    ArmorPreviewConfig,
    ArmorSlot,
    ArmorTrimMaterial,
} from '../../composables/skin-rendering/armor-preview-types'
import { type ArmorBodyPart, type ArmorGeometryLayer, createArmorGeometry } from './armor-geometry'
import { ARMOR_PREVIEW_MARKER } from './armor-preview-object'
import { createSolidArmorGeometry, TRIM_RELIEF_OFFSET } from './solid-armor-layer'

const DEFAULT_LEATHER_COLOR = 0xa06540
const ARMOR_TEXTURE_WIDTH = 64
const ARMOR_TEXTURE_HEIGHT = 32
const ARMOR_TRANSLUCENT_ALPHA_TEST = 0.5 / 255

interface ArmorPartDefinition {
    sourceName: string
    bodyPart: ArmorBodyPart
}

interface ArmorTextureAsset {
    texture: THREE.Texture
    pixels: Uint8ClampedArray
}

interface PreparedArmorPiece {
    base: ArmorTextureAsset
    trim?: ArmorTextureAsset
}

export type PreparedArmorPreview = Partial<Record<ArmorSlot, PreparedArmorPiece>>

const ARMOR_PARTS: Record<ArmorSlot, readonly ArmorPartDefinition[]> = {
    helmet: [{ sourceName: 'Head_2', bodyPart: 'head' }],
    chestplate: [
        { sourceName: 'Body_2', bodyPart: 'body' },
        { sourceName: 'Right_Arm_2', bodyPart: 'rightArm' },
        { sourceName: 'Left_Arm_2', bodyPart: 'leftArm' },
    ],
    leggings: [
        { sourceName: 'Body_2', bodyPart: 'body' },
        { sourceName: 'Right_Leg_2', bodyPart: 'rightLeg' },
        { sourceName: 'Left_Leg_2', bodyPart: 'leftLeg' },
    ],
    boots: [
        { sourceName: 'Right_Leg_2', bodyPart: 'rightLeg' },
        { sourceName: 'Left_Leg_2', bodyPart: 'leftLeg' },
    ],
}

const imageCache = new Map<string, Promise<HTMLImageElement>>()
const armorAssetCache = new Map<string, Promise<ArmorTextureAsset>>()
const leatherAssetCache = new Map<string, Promise<ArmorTextureAsset>>()
const trimAssetCache = new Map<string, Promise<ArmorTextureAsset>>()

function textureLayerForSlot(slot: ArmorSlot): ArmorTextureLayer {
    return slot === 'leggings' ? 'leggings' : 'humanoid'
}

function geometryLayerForSlot(slot: ArmorSlot): ArmorGeometryLayer {
    return slot === 'leggings' ? 'leggings' : 'outer'
}

function createCanvasTexture(canvas: HTMLCanvasElement): THREE.CanvasTexture {
    const texture = new THREE.CanvasTexture(canvas)
    texture.colorSpace = THREE.SRGBColorSpace
    texture.flipY = false
    texture.magFilter = THREE.NearestFilter
    texture.minFilter = THREE.NearestFilter
    texture.generateMipmaps = false
    texture.needsUpdate = true
    return texture
}

function loadImage(url: string): Promise<HTMLImageElement> {
    const cached = imageCache.get(url)
    if (cached) return cached

    const promise = new Promise<HTMLImageElement>((resolve, reject) => {
        const image = new Image()
        image.crossOrigin = 'anonymous'
        image.onload = () => resolve(image)
        image.onerror = () => reject(new Error(`Failed to load armor preview image: ${url}`))
        image.src = url
    })
    imageCache.set(url, promise)
    return promise
}

function imagePixels(image: CanvasImageSource, width: number, height: number): ImageData {
    const canvas = document.createElement('canvas')
    canvas.width = width
    canvas.height = height
    const context = canvas.getContext('2d', { willReadFrequently: true })
    if (!context) throw new Error('Unable to read armor preview texture pixels')
    context.imageSmoothingEnabled = false
    context.drawImage(image, 0, 0, width, height)
    return context.getImageData(0, 0, width, height)
}

function createTextureAssetFromImageData(imageData: ImageData): ArmorTextureAsset {
    const canvas = document.createElement('canvas')
    canvas.width = imageData.width
    canvas.height = imageData.height
    const context = canvas.getContext('2d')
    if (!context) throw new Error('Unable to create armor preview texture canvas')
    context.putImageData(imageData, 0, 0)
    return {
        texture: createCanvasTexture(canvas),
        pixels: imageData.data,
    }
}

function loadArmorAsset(url: string): Promise<ArmorTextureAsset> {
    const cached = armorAssetCache.get(url)
    if (cached) return cached

    const promise = loadImage(url).then((image) =>
        createTextureAssetFromImageData(
            imagePixels(image, ARMOR_TEXTURE_WIDTH, ARMOR_TEXTURE_HEIGHT),
        ),
    )
    armorAssetCache.set(url, promise)
    return promise
}

function loadLeatherAsset(baseUrl: string, overlayUrl: string): Promise<ArmorTextureAsset> {
    const cacheKey = `${baseUrl}|${overlayUrl}`
    const cached = leatherAssetCache.get(cacheKey)
    if (cached) return cached

    const tintRed = (DEFAULT_LEATHER_COLOR >> 16) & 0xff
    const tintGreen = (DEFAULT_LEATHER_COLOR >> 8) & 0xff
    const tintBlue = DEFAULT_LEATHER_COLOR & 0xff

    const promise = Promise.all([loadImage(baseUrl), loadImage(overlayUrl)]).then(
        ([baseImage, overlayImage]) => {
            const base = imagePixels(baseImage, ARMOR_TEXTURE_WIDTH, ARMOR_TEXTURE_HEIGHT)
            const overlay = imagePixels(overlayImage, ARMOR_TEXTURE_WIDTH, ARMOR_TEXTURE_HEIGHT)

            for (let index = 0; index < base.data.length; index += 4) {
                let baseAlpha = base.data[index + 3]
                if (baseAlpha > 0) {
                    base.data[index] = Math.round((base.data[index] * tintRed) / 255)
                    base.data[index + 1] = Math.round((base.data[index + 1] * tintGreen) / 255)
                    base.data[index + 2] = Math.round((base.data[index + 2] * tintBlue) / 255)
                }

                const overlayAlpha = overlay.data[index + 3]
                if (overlayAlpha === 0) continue

                if (overlayAlpha === 255 || baseAlpha === 0) {
                    base.data[index] = overlay.data[index]
                    base.data[index + 1] = overlay.data[index + 1]
                    base.data[index + 2] = overlay.data[index + 2]
                    base.data[index + 3] = overlayAlpha
                    continue
                }

                const srcA = overlayAlpha / 255
                const dstA = baseAlpha / 255
                const outA = srcA + dstA * (1 - srcA)
                base.data[index] = Math.round(
                    (overlay.data[index] * srcA + base.data[index] * dstA * (1 - srcA)) / outA,
                )
                base.data[index + 1] = Math.round(
                    (overlay.data[index + 1] * srcA + base.data[index + 1] * dstA * (1 - srcA)) /
                        outA,
                )
                base.data[index + 2] = Math.round(
                    (overlay.data[index + 2] * srcA + base.data[index + 2] * dstA * (1 - srcA)) /
                        outA,
                )
                baseAlpha = Math.round(outA * 255)
                base.data[index + 3] = baseAlpha
            }

            return createTextureAssetFromImageData(base)
        },
    )
    leatherAssetCache.set(cacheKey, promise)
    return promise
}

function closestPaletteIndex(
    red: number,
    green: number,
    blue: number,
    palette: Uint8ClampedArray,
): number {
    let closest = 0
    let closestDistance = Number.POSITIVE_INFINITY
    for (let index = 0; index < palette.length; index += 4) {
        const redDistance = red - palette[index]
        const greenDistance = green - palette[index + 1]
        const blueDistance = blue - palette[index + 2]
        const distance =
            redDistance * redDistance + greenDistance * greenDistance + blueDistance * blueDistance
        if (distance < closestDistance) {
            closest = index
            closestDistance = distance
        }
    }
    return closest
}

function createTrimAsset(patternUrl: string, paletteUrl: string): Promise<ArmorTextureAsset> {
    const cacheKey = `${patternUrl}|${paletteUrl}`
    const cached = trimAssetCache.get(cacheKey)
    if (cached) return cached

    const promise = Promise.all([
        loadImage(patternUrl),
        loadImage(getTrimSourcePaletteUrl()),
        loadImage(paletteUrl),
    ]).then(([patternImage, sourcePaletteImage, targetPaletteImage]) => {
        const pattern = imagePixels(patternImage, ARMOR_TEXTURE_WIDTH, ARMOR_TEXTURE_HEIGHT)
        const sourcePalette = imagePixels(
            sourcePaletteImage,
            sourcePaletteImage.naturalWidth,
            sourcePaletteImage.naturalHeight,
        ).data
        const targetPalette = imagePixels(
            targetPaletteImage,
            targetPaletteImage.naturalWidth,
            targetPaletteImage.naturalHeight,
        ).data

        for (let index = 0; index < pattern.data.length; index += 4) {
            if (pattern.data[index + 3] === 0) continue
            const paletteIndex = closestPaletteIndex(
                pattern.data[index],
                pattern.data[index + 1],
                pattern.data[index + 2],
                sourcePalette,
            )
            pattern.data[index] = targetPalette[paletteIndex]
            pattern.data[index + 1] = targetPalette[paletteIndex + 1]
            pattern.data[index + 2] = targetPalette[paletteIndex + 2]
        }

        return createTextureAssetFromImageData(pattern)
    })
    trimAssetCache.set(cacheKey, promise)
    return promise
}

function usesDarkerTrim(material: ArmorMaterial, trimMaterial: ArmorTrimMaterial): boolean {
    return (
        material !== 'leather' &&
        material !== 'chainmail' &&
        material !== 'turtle' &&
        material === trimMaterial
    )
}

async function prepareArmorPiece(
    slot: ArmorSlot,
    selection: ArmorPreviewConfig[ArmorSlot],
): Promise<PreparedArmorPiece | undefined> {
    if (!selection.material) return undefined
    const layer = textureLayerForSlot(slot)
    const basePromise =
        selection.material === 'leather'
            ? loadLeatherAsset(getArmorTextureUrl('leather', layer), getLeatherOverlayUrl(layer))
            : loadArmorAsset(getArmorTextureUrl(selection.material, layer))

    const trimPromise = selection.trimPattern
        ? createTrimAsset(
              getTrimPatternTextureUrl(selection.trimPattern, layer),
              getTrimPaletteUrl(
                  selection.trimMaterial,
                  usesDarkerTrim(selection.material, selection.trimMaterial),
              ),
          )
        : Promise.resolve(undefined)

    const [base, trim] = await Promise.all([basePromise, trimPromise])
    return { base, trim }
}

export async function prepareArmorPreview(
    config: ArmorPreviewConfig,
): Promise<PreparedArmorPreview> {
    const entries = await Promise.all(
        (Object.entries(config) as Array<[ArmorSlot, ArmorPreviewConfig[ArmorSlot]]>).map(
            async ([slot, selection]) => [slot, await prepareArmorPiece(slot, selection)] as const,
        ),
    )
    return Object.fromEntries(entries.filter((entry) => entry[1])) as PreparedArmorPreview
}

function createArmorMaterial(
    texture: THREE.Texture,
    options: {
        hasTranslucentPixels: boolean
        voxelLayer: boolean
        polygonOffset?: number
        renderOrder: number
    },
): THREE.MeshStandardMaterial {
    const material = new THREE.MeshStandardMaterial({
        map: texture,
        alphaTest: options.hasTranslucentPixels
            ? ARMOR_TRANSLUCENT_ALPHA_TEST
            : options.voxelLayer
              ? 0
              : 0.1,
        alphaToCoverage: !options.voxelLayer && !options.hasTranslucentPixels,
        color: 0xffffff,
        depthTest: true,
        depthWrite: true,
        flatShading: true,
        metalness: 0,
        roughness: 1,
        side: THREE.FrontSide,
        toneMapped: false,
        transparent: options.hasTranslucentPixels,
    })
    if (options.polygonOffset !== undefined) {
        material.polygonOffset = true
        material.polygonOffsetFactor = options.polygonOffset
        material.polygonOffsetUnits = options.polygonOffset
    }
    material.userData.armorPreviewRenderOrder = options.renderOrder
    return material
}

function attachArmorMesh(
    source: THREE.Mesh,
    geometry: THREE.BufferGeometry,
    material: THREE.MeshStandardMaterial,
    name: string,
): void {
    const mesh = new THREE.Mesh(geometry, material)
    mesh.name = name
    mesh.position.copy(source.position)
    mesh.quaternion.copy(source.quaternion)
    mesh.scale.copy(source.scale)
    mesh.renderOrder = material.userData.armorPreviewRenderOrder as number
    mesh.frustumCulled = source.frustumCulled
    mesh.userData[ARMOR_PREVIEW_MARKER] = true
    source.parent?.add(mesh)
}

function attachArmorLayer(
    source: THREE.Mesh,
    slot: ArmorSlot,
    bodyPart: ArmorBodyPart,
    asset: ArmorTextureAsset,
    options: {
        name: string
        renderOrder: number
        reliefOffset?: number
        fallbackPolygonOffset?: number
    },
): void {
    const layer = geometryLayerForSlot(slot)
    const solidGeometry = createSolidArmorGeometry(source.geometry, asset.pixels, layer, bodyPart, {
        reliefOffset: options.reliefOffset,
    })

    if (solidGeometry) {
        const position = solidGeometry.getAttribute('position')
        if (!position || position.count === 0) {
            solidGeometry.dispose()
            return
        }
        attachArmorMesh(
            source,
            solidGeometry,
            createArmorMaterial(asset.texture, {
                hasTranslucentPixels: Boolean(solidGeometry.userData.hasTranslucentPixels),
                voxelLayer: true,
                renderOrder: options.renderOrder,
            }),
            options.name,
        )
        return
    }

    const fallbackGeometry = createArmorGeometry(source.geometry, layer, bodyPart)
    attachArmorMesh(
        source,
        fallbackGeometry,
        createArmorMaterial(asset.texture, {
            hasTranslucentPixels: false,
            voxelLayer: false,
            polygonOffset: options.fallbackPolygonOffset,
            renderOrder: options.renderOrder,
        }),
        options.name,
    )
}

function attachArmorPart(
    source: THREE.Mesh,
    slot: ArmorSlot,
    bodyPart: ArmorBodyPart,
    prepared: PreparedArmorPiece,
): void {
    attachArmorLayer(source, slot, bodyPart, prepared.base, {
        name: `Armor_${slot}_${source.name}`,
        renderOrder: 2,
    })

    if (prepared.trim) {
        attachArmorLayer(source, slot, bodyPart, prepared.trim, {
            name: `Armor_${slot}_${source.name}_Trim`,
            renderOrder: 3,
            reliefOffset: TRIM_RELIEF_OFFSET,
            fallbackPolygonOffset: -2,
        })
    }
}

export function removeArmorPreview(root: THREE.Object3D): void {
    const owned: THREE.Mesh[] = []
    root.traverse((object) => {
        const mesh = object as THREE.Mesh
        if (mesh.isMesh && mesh.userData[ARMOR_PREVIEW_MARKER]) owned.push(mesh)
    })
    for (const mesh of owned) {
        mesh.parent?.remove(mesh)
        mesh.geometry.dispose()
        const materials = Array.isArray(mesh.material) ? mesh.material : [mesh.material]
        materials.forEach((material) => material.dispose())
    }
}

export function applyPreparedArmorPreview(
    root: THREE.Object3D,
    _config: ArmorPreviewConfig,
    prepared: PreparedArmorPreview,
): void {
    removeArmorPreview(root)
    for (const [slot, piece] of Object.entries(prepared) as Array<
        [ArmorSlot, PreparedArmorPiece]
    >) {
        for (const part of ARMOR_PARTS[slot]) {
            const source = root.getObjectByName(part.sourceName) as THREE.Mesh | undefined
            if (!source?.isMesh || !source.parent) continue
            attachArmorPart(source, slot, part.bodyPart, piece)
        }
    }
}
