// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

import { reactive, ref } from 'vue'

import { vpsApi, type VpsNodeData, type VpsNodeMetrics } from '@/helpers/vps'

const nodes = ref<VpsNodeData[]>([])
const isRefreshing = ref(false)
const hasLoaded = ref(false)
const loadError = ref<string | null>(null)
const metricsByNode = reactive<Record<string, VpsNodeMetrics | undefined>>({})
const busyNodeIds = reactive<Record<string, boolean>>({})

async function refresh(): Promise<void> {
    isRefreshing.value = true
    loadError.value = null
    try {
        nodes.value = await vpsApi.listNodes()
        hasLoaded.value = true
    } catch (error) {
        loadError.value = error instanceof Error ? error.message : String(error)
        throw error
    } finally {
        isRefreshing.value = false
    }
}

async function connectNode(nodeId: string): Promise<VpsNodeData> {
    busyNodeIds[nodeId] = true
    try {
        const updated = await vpsApi.connectNode(nodeId)
        upsertLocalNode(updated)
        void fetchNodeMetrics(nodeId).catch(() => {})
        return updated
    } finally {
        busyNodeIds[nodeId] = false
    }
}

async function disconnectNode(nodeId: string): Promise<void> {
    busyNodeIds[nodeId] = true
    try {
        await vpsApi.disconnectNode(nodeId)
        const target = nodes.value.find((n) => n.id === nodeId)
        if (target) target.connectionState = 'disconnected'
        metricsByNode[nodeId] = undefined
    } finally {
        busyNodeIds[nodeId] = false
    }
}

async function deleteNode(nodeId: string): Promise<void> {
    busyNodeIds[nodeId] = true
    try {
        await vpsApi.deleteNode(nodeId)
        nodes.value = nodes.value.filter((n) => n.id !== nodeId)
        metricsByNode[nodeId] = undefined
    } finally {
        busyNodeIds[nodeId] = false
    }
}

async function fetchNodeMetrics(nodeId: string): Promise<VpsNodeMetrics> {
    const snapshot = await vpsApi.getNodeMetrics(nodeId)
    metricsByNode[nodeId] = snapshot
    return snapshot
}

function upsertLocalNode(node: VpsNodeData) {
    const idx = nodes.value.findIndex((entry) => entry.id === node.id)
    if (idx >= 0) {
        nodes.value[idx] = node
    } else {
        nodes.value = [...nodes.value, node].sort((a, b) =>
            a.name.toLowerCase().localeCompare(b.name.toLowerCase()),
        )
    }
}

export function useVpsNodes() {
    return {
        nodes,
        isRefreshing,
        hasLoaded,
        loadError,
        metricsByNode,
        busyNodeIds,
        refresh,
        connectNode,
        disconnectNode,
        deleteNode,
        fetchNodeMetrics,
        upsertLocalNode,
    }
}
