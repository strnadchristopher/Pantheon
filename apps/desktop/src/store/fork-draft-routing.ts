import { findGroupOfPane, type LayoutNode } from '@/components/pane-shell/tree/model'
import { $layoutTree, $userPlacedPanes, persistTree } from '@/components/pane-shell/tree/store'

import type { ForkDraftOwner } from '../../electron/fork-draft-record'
import { $activeGatewayProfile, $newChatProfile, resolveNewChatOwnerRoute } from './profile'
import { $newChatWorkspaceTarget } from './session'
import { rememberForkDraftOwner } from './fork-drafts'

export function rememberFreshForkDraft(key: string): void {
  const route = resolveNewChatOwnerRoute()
  rememberForkDraftOwner(key, {
    kind: 'fresh',
    profile: $newChatProfile.get() || $activeGatewayProfile.get(),
    ...route,
    cwd: $newChatWorkspaceTarget.get()
  })
}

export function forkDraftRoute(owner?: ForkDraftOwner) {
  if (!owner?.profile || !owner.connectionId) return null
  const { connectionId, profile, targetProfile } = owner
  return { connectionId, profile, ...(targetProfile && { targetProfile }) }
}

// A legacy gateway may lose the empty runtime. Keep the draft's tab in
// its actual slot (including any user drag) when the tile gets a new id.
export function restoreDraftPaneIdentity(from: string, to: string) {
  const before = `session-tile:${from}`
  const after = `session-tile:${to}`
  const tree = $layoutTree.get()
  if (!tree || !findGroupOfPane(tree, before) || findGroupOfPane(tree, after)) return

  const renamePane = (node: LayoutNode): LayoutNode =>
    node.type === 'split'
      ? { ...node, children: node.children.map(renamePane) }
      : node.panes.includes(before)
        ? {
            ...node,
            panes: node.panes.map(id => (id === before ? after : id)),
            active: node.active === before ? after : node.active
          }
        : node

  const placed = $userPlacedPanes.get()
  if (placed.has(before)) $userPlacedPanes.set(new Set([...placed].map(id => (id === before ? after : id))))
  $layoutTree.set(renamePane(tree))
  persistTree()
}
