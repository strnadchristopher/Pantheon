import { atom } from 'nanostores'
import type { ForkUpdateStatus } from '@/global'

export const $forkUpdate = atom<ForkUpdateStatus | null>(null)

/** Called only by the client update action, before any stock runtime updater. */
let offProgress: (() => void) | undefined

export async function startForkUpdate(): Promise<boolean> {
  const bridge = window.hermesDesktop?.forkUpdate
  if (!bridge || !await bridge.available()) return false
  offProgress?.()
  offProgress = bridge.onStatus(status => $forkUpdate.set(status))
  try {
    $forkUpdate.set(await bridge.start())
  } catch (error) {
    $forkUpdate.set({ runId: 'launch-error', phase: 'error', progress: 0, error: String(error), log: '' })
  }
  return true
}
