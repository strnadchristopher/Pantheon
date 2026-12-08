import { atom } from 'nanostores'

/**
 * Deliverables panel UI state, keyed by chat (stored session id, else runtime id). The deliverables themselves
 * are not stored anywhere: they are folded from the chat's transcript (`lib/deliverables.ts`).
 *
 * In memory on purpose: a reopened chat starts closed and without the "new" dot, so restoring a session never
 * reads as fresh news.
 */
export const $deliverablesOpen = atom<Readonly<Record<string, true>>>({})
export const $deliverablesUnseen = atom<Readonly<Record<string, true>>>({})

function setFlag(store: typeof $deliverablesOpen, key: string, on: boolean) {
  const current = store.get()

  if (on === Boolean(current[key])) {
    return
  }

  if (on) {
    store.set({ ...current, [key]: true })
  } else {
    const { [key]: _drop, ...rest } = current
    store.set(rest)
  }
}

export function setDeliverablesOpen(key: string, open: boolean) {
  if (!key) {
    return
  }

  setFlag($deliverablesOpen, key, open)

  if (open) {
    setFlag($deliverablesUnseen, key, false)
  }
}

export const toggleDeliverables = (key: string) => setDeliverablesOpen(key, !$deliverablesOpen.get()[key])

/** A deliverable arrived during a live turn while the panel was closed. */
export function markDeliverablesUnseen(key: string) {
  if (key && !$deliverablesOpen.get()[key]) {
    setFlag($deliverablesUnseen, key, true)
  }
}

// Last deliverable count each chat was seen with. Not reactive: it only decides whether a change is growth.
const counted = new Map<string, number>()

/** Record a chat's deliverable count. Only growth during a running turn is news (`live`); a chat opening onto its
 *  history, or hydrating after a reload, just sets the mark. */
export function noteDeliverablesCount(key: string, count: number, live: boolean) {
  if (!key) {
    return
  }

  const previous = counted.get(key)
  counted.set(key, count)

  if (previous !== undefined && count > previous && live) {
    markDeliverablesUnseen(key)
  }
}
