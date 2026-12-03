import { atom } from 'nanostores'

import type { AgentProfileRoute } from '@/store/profile'
import type { TileDock } from '@/store/session-states'

export interface NewTileRequest {
  pane: string
  pos: TileDock
  profile?: string
  route?: AgentProfileRoute | null
}
/** Core session creation owns async completion and post-mount composer focus. */
export const $createTilingChat = atom<((request: NewTileRequest) => Promise<void>) | null>(null)
export const $newTilingChat = atom<
  ((target?: { profile?: string; route?: AgentProfileRoute | null }, anchor?: string) => boolean) | null
>(null)
