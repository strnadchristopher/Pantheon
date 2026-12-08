import { beforeEach, describe, expect, it } from 'vitest'

import {
  $deliverablesOpen,
  $deliverablesUnseen,
  markDeliverablesUnseen,
  setDeliverablesOpen,
  toggleDeliverables
} from './store'

describe('deliverables panel state', () => {
  beforeEach(() => {
    $deliverablesOpen.set({})
    $deliverablesUnseen.set({})
  })

  it('keeps each chat open or closed on its own', () => {
    setDeliverablesOpen('a', true)
    toggleDeliverables('b')
    toggleDeliverables('a')

    expect($deliverablesOpen.get()).toEqual({ b: true })
  })

  it('marks a closed chat unseen and clears it on open; an open chat never gets the dot', () => {
    markDeliverablesUnseen('a')
    expect($deliverablesUnseen.get()).toEqual({ a: true })

    setDeliverablesOpen('a', true)
    expect($deliverablesUnseen.get()).toEqual({})

    markDeliverablesUnseen('a')
    expect($deliverablesUnseen.get()).toEqual({})
  })

  it('does not republish when nothing changes', () => {
    const before = $deliverablesOpen.get()

    setDeliverablesOpen('a', false)
    setDeliverablesOpen('', true)

    expect($deliverablesOpen.get()).toBe(before)
  })
})
