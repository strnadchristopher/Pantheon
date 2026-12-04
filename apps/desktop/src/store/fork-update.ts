import { atom, onMount } from 'nanostores'

import type { ForkUpdateStatus } from '../../electron/fork-update'

const bridge = () => (typeof window === 'undefined' ? undefined : window.hermesDesktop?.forkUpdate)

export const hasForkUpdates = () => Boolean(bridge())
export const $forkUpdate = atom<ForkUpdateStatus>({ phase: 'idle' })

onMount($forkUpdate, () => {
  const updater = bridge()
  if (!updater) return
  let received = false
  let active = true
  const off = updater.onStatus(status => {
    received = true
    $forkUpdate.set(status)
  })
  void updater
    .status()
    .then(status => {
      if (active && !received) $forkUpdate.set(status)
    })
    .catch(() => {})
  return () => {
    active = false
    off()
  }
})

export function actOnForkUpdate() {
  return bridge()?.act()
}

export function checkForkUpdate() {
  return bridge()?.check()
}
