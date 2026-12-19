// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { I18N_INJECTION_KEY } from '@modrinth/ui'
import { tooltipDirective } from '@modrinth/ui/directives/tooltip.ts'
import { mount } from '@vue/test-utils'
import { expect, it, vi } from 'vitest'
import { page } from 'vitest/browser'
import { ref } from 'vue'

import { createWithPackFallback } from '@/components/multiplayer/remote/create-vps-server-flow'
import { servers } from '@/helpers/servers'
import { vpsApi } from '@/helpers/vps'

import DropModpackTarget from './DropModpackTarget.vue'

const { showLocal } = vi.hoisted(() => ({ showLocal: vi.fn() }))

vi.mock('vue-router', async (original) => ({
    ...(await original<typeof import('vue-router')>()),
    useRoute: () => ({ params: { nodeId: 'active' } }),
    useRouter: () => ({ push: vi.fn() }),
}))
vi.mock('@/helpers/servers', async (original) => ({
    ...(await original<typeof import('@/helpers/servers')>()),
    servers: { inspectPack: vi.fn() },
}))
vi.mock('@/helpers/vps', async (original) => ({
    ...(await original<typeof import('@/helpers/vps')>()),
    vpsApi: {
        createInstance: vi.fn(),
        listNodes: async () => [{ id: 'active', name: 'Tokyo', connectionState: 'connected' }],
        listJava: vi.fn().mockResolvedValue([{ javaPath: '/bin/java' }]),
    },
}))
vi.mock('@/components/multiplayer/remote/AddVpsNodeModal.vue', () => ({
    default: { render: () => null },
}))
vi.mock('@/components/multiplayer/remote/AddVpsInstanceModal.vue', () => ({
    default: { methods: { show: vi.fn() }, render: () => null },
}))
vi.mock('@/components/multiplayer/servers/modpack/CreateModpackServerModal.vue', () => ({
    default: { methods: { showLocal }, render: () => null },
}))

it('only sends the pack from this computer after approval and never loops', async () => {
    const request = {
        nodeId: 'active',
        modpackPath: 'pack.mrpack',
        serverType: 'forge',
        gameVersion: '1.7.10',
        loaderVersion: '10.13.4.1614',
        javaPath: '/bin/java',
        downloadUrl: 'https://example.com/installer.jar',
        jarName: 'installer.jar',
        memoryMb: 4096,
        port: 25565,
        eulaAccepted: true,
    }
    const create = vi.mocked(vpsApi.createInstance)
    const confirm = vi.fn().mockResolvedValue(false)
    create.mockRejectedValueOnce(new Error('remote failure'))
    await expect(createWithPackFallback(request, confirm)).rejects.toThrow('remote failure')
    expect(confirm).toHaveBeenCalledWith('remote failure')
    expect(create).toHaveBeenCalledExactlyOnceWith(request, expect.any(Function), undefined)
    for (const accepted of [false, true]) {
        create.mockReset().mockImplementationOnce(async (_, repair) => {
            if (!(await repair!('mods/missing.jar', { missing: 1, total: 500 }))) {
                throw new Error('cancelled')
            }
            return { id: 'repaired' } as Awaited<ReturnType<typeof vpsApi.createInstance>>
        })
        confirm.mockClear().mockResolvedValue(accepted)
        const result = createWithPackFallback(request, confirm)
        if (accepted) await expect(result).resolves.toMatchObject({ id: 'repaired' })
        else await expect(result).rejects.toThrow('cancelled')
        expect(create).toHaveBeenCalledTimes(1)
        expect(confirm).toHaveBeenCalledExactlyOnceWith('mods/missing.jar', {
            missing: 1,
            total: 500,
        })
    }
    create
        .mockReset()
        .mockRejectedValueOnce(new Error('remote failure'))
        .mockRejectedValueOnce(new Error('upload failure'))
    confirm.mockClear().mockResolvedValue(true)
    await expect(createWithPackFallback(request, confirm)).rejects.toThrow('upload failure')
    expect(create).toHaveBeenCalledTimes(2)
    expect(create).toHaveBeenLastCalledWith(
        { ...request, localPackDownload: true },
        undefined,
        undefined,
    )
    expect(confirm).toHaveBeenCalledTimes(1)
    confirm.mockClear()
    create.mockReset().mockRejectedValueOnce(new Error('standalone failure'))
    await expect(
        createWithPackFallback({ ...request, modpackPath: undefined }, confirm),
    ).rejects.toThrow('standalone failure')
    expect(confirm).not.toHaveBeenCalled()
})

it('returns to target selection and passes a dropped pack to the current VPS', async () => {
    const path = 'D:/Packs/Test.mrpack'
    vi.mocked(servers.inspectPack).mockResolvedValue({
        path,
        name: 'Test',
        serverType: 'forge',
        gameVersion: '1.7.10',
        loaderVersion: '10.13.4.1614',
    })
    const teleports = document.createElement('div')
    teleports.id = 'teleports'
    document.body.append(teleports)
    const wrapper = mount(DropModpackTarget, {
        attachTo: document.body,
        global: {
            directives: { tooltip: tooltipDirective },
            provide: {
                [I18N_INJECTION_KEY]: { locale: ref('en-US'), t: (id: string) => id },
            },
        },
    })
    try {
        const result = wrapper.vm.choose(path, 'Test.mrpack')
        const server = page.getByText('Server', { exact: true })
        await server.click()
        await expect.element(page.getByText('Current node')).toBeVisible()
        await page.getByRole('button', { name: 'Back' }).click()
        await server.click()
        await expect.element(page.getByText(/10\.13\.4\.1614/)).toBeVisible()
        await page.getByText('Tokyo').click()
        await expect(result).resolves.toBe('server')
        expect(servers.inspectPack).toHaveBeenCalledWith(path)
        expect(vpsApi.listJava).toHaveBeenCalledWith('active')

        const next = wrapper.vm.choose(path, 'Test.mrpack')
        await server.click()
        await page.getByText('Local server', { exact: true }).click()
        await expect(next).resolves.toBe('server')
        expect(showLocal).toHaveBeenCalledWith(
            expect.objectContaining({ path, gameVersion: '1.7.10' }),
        )
    } finally {
        wrapper.unmount()
        teleports.remove()
    }
})
