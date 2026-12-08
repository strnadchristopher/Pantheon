import { useStore } from '@nanostores/react'
import { computed, type ReadableAtom } from 'nanostores'
import { useEffect, useState } from 'react'

import { usePaneVisible } from '@/components/pane-shell/pane-visibility'
import { deliverablesSnapshot, type DeliverablesSnapshot, EMPTY_DELIVERABLES } from '@/lib/deliverables'

import type { SessionView } from '../session-view'

const snapshots = new WeakMap<SessionView, ReadableAtom<DeliverablesSnapshot>>()

/** One derived atom per chat surface, shared by its toggle and its panel. It republishes only when a widget would
 *  change (`deliverablesSnapshot` hands back the previous value otherwise), so a streaming flush notifies nobody. */
export function deliverablesAtom(view: SessionView): ReadableAtom<DeliverablesSnapshot> {
  let $snapshot = snapshots.get(view)

  if (!$snapshot) {
    let previous = EMPTY_DELIVERABLES
    $snapshot = computed(view.$messages, messages => (previous = deliverablesSnapshot(messages, previous)))
    snapshots.set(view, $snapshot)
  }

  return $snapshot
}

/** This surface's deliverables, live only while its pane is visible (a hidden tab catches up on reveal, the same
 *  rule the transcript follows). */
export function useDeliverables(view: SessionView): DeliverablesSnapshot {
  const $snapshot = deliverablesAtom(view)
  const visible = usePaneVisible()
  const [snapshot, setSnapshot] = useState(() => $snapshot.get())

  useEffect(() => (visible ? $snapshot.subscribe(setSnapshot) : undefined), [$snapshot, visible])

  return snapshot
}

/** The key the panel's open/unseen state lives under: the chat's stored id, else its runtime id. */
export function useDeliverablesKey(view: SessionView): string {
  const storedId = useStore(view.$storedId)
  const runtimeId = useStore(view.$runtimeId)

  return storedId || runtimeId || ''
}
