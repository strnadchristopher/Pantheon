import { describe, expect, it } from 'vitest'

import {
  collectDeliverableUpdates,
  deliverablesSnapshot,
  deliverableUpdatesFromPart,
  EMPTY_DELIVERABLES,
  formatChange,
  MAX_HISTORY,
  parseDeliverableArgs,
  reduceDeliverables,
  seriesChange,
  seriesDecimals,
  targetProgress
} from './deliverables'

const call = (args: unknown, extra: Record<string, unknown> = {}) => ({
  type: 'tool-call',
  toolName: 'deliverable',
  args,
  ...extra
})

const bridged = (calls: unknown, extra: Record<string, unknown> = {}) => ({
  type: 'tool-call',
  toolName: 'tool_call',
  args: { calls },
  ...extra
})

const message = (...parts: unknown[]) => ({ parts })

describe('parseDeliverableArgs', () => {
  it('reads a metric call and forgives numeric strings and direction', () => {
    expect(parseDeliverableArgs({ id: 'tests', domain: 'Pantheon tests', value: '1,240', direction: 'down' })).toEqual({
      better: 'lower',
      domain: 'Pantheon tests',
      id: 'tests',
      value: 1240
    })
  })

  it('reads JSON-string arguments (hydrated rows)', () => {
    expect(parseDeliverableArgs('{"id":"a","domain":"b","value":2}')).toMatchObject({ value: 2 })
  })

  it('needs an id and a domain', () => {
    expect(parseDeliverableArgs({ domain: 'b', value: 1 })).toBeNull()
    expect(parseDeliverableArgs({ id: 'a', value: 1 })).toBeNull()
    expect(parseDeliverableArgs(null)).toBeNull()
    expect(parseDeliverableArgs('not json')).toBeNull()
  })

  it('drops a call with nothing to draw and unreadable numbers', () => {
    expect(parseDeliverableArgs({ id: 'a', domain: 'b' })).toBeNull()
    expect(parseDeliverableArgs({ id: 'a', domain: 'b', value: '12 tests' })).toBeNull()
    expect(parseDeliverableArgs({ id: 'a', domain: 'b', value: Number.NaN })).toBeNull()
  })

  it('keeps valid stats, skipping malformed and repeated names', () => {
    expect(
      parseDeliverableArgs({
        id: 'fps',
        domain: 'Archie',
        stats: [{ name: 'avg', value: 58.4, better: 'higher' }, { name: 'avg', value: 1 }, { name: 'x' }, 'junk']
      })?.stats
    ).toEqual([{ better: 'higher', name: 'avg', value: 58.4 }])
  })
})

describe('deliverableUpdatesFromPart', () => {
  it('reads direct calls and deferred bridge calls, single or batched', () => {
    const args = { id: 'a', domain: 'D', value: 1 }

    expect(deliverableUpdatesFromPart(call(args))).toHaveLength(1)
    expect(deliverableUpdatesFromPart(bridged([{ name: 'deliverable', arguments: args }]))).toHaveLength(1)
    expect(
      deliverableUpdatesFromPart(
        bridged(JSON.stringify([{ name: 'deliverable', arguments: args }, { name: 'web_search', arguments: {} }]))
      )
    ).toHaveLength(1)
    expect(
      deliverableUpdatesFromPart({ type: 'tool-call', toolName: 'tool_call', args: { name: 'deliverable', arguments: args } })
    ).toHaveLength(1)
  })

  it('drops a call the tool refused or that failed, but shows a running one', () => {
    const args = { id: 'a', domain: 'D', value: 1 }

    expect(deliverableUpdatesFromPart(call(args, { result: '{"ok": false, "error": "x"}' }))).toHaveLength(0)
    expect(deliverableUpdatesFromPart(call(args, { result: { ok: false } }))).toHaveLength(0)
    expect(deliverableUpdatesFromPart(call(args, { isError: true }))).toHaveLength(0)
    expect(deliverableUpdatesFromPart(call(args))).toHaveLength(1)
    expect(deliverableUpdatesFromPart(call(args, { result: '{"ok": true, "id": "a"}' }))).toHaveLength(1)
  })

  it('ignores other tools and non-tool parts', () => {
    expect(deliverableUpdatesFromPart({ type: 'text', text: 'deliverable' })).toHaveLength(0)
    expect(deliverableUpdatesFromPart({ type: 'tool-call', toolName: 'todo_list', args: {} })).toHaveLength(0)
  })
})

describe('reduceDeliverables', () => {
  it('appends history, keeps the first value as baseline and applies done', () => {
    const [tests] = reduceDeliverables([
      { id: 'tests', domain: 'P', label: 'Tests', value: 1240, better: 'lower' },
      { id: 'tests', domain: 'P', value: 980 },
      { id: 'tests', domain: 'P', value: 712, status: 'done' }
    ])

    expect(tests).toMatchObject({ kind: 'metric', label: 'Tests', status: 'done', values: [1240, 980, 712] })
    expect(seriesChange(tests.values, { better: tests.better })).toMatchObject({ delta: -528, tone: 'good' })
  })

  it('keeps per-stat history and frames in order', () => {
    const [fps, page] = reduceDeliverables([
      { id: 'fps', domain: 'A', stats: [{ name: 'avg', value: 40 }, { name: 'hitches', value: 9 }] },
      { id: 'page', domain: 'G', image: '/a.png', caption: 'Hero' },
      { id: 'fps', domain: 'A', stats: [{ name: 'avg', value: 58 }] },
      { id: 'page', domain: 'G', image: '/b.png' }
    ])

    expect(fps.stats).toEqual([
      { name: 'avg', values: [40, 58] },
      { name: 'hitches', values: [9] }
    ])
    expect(page.frames).toEqual([{ caption: 'Hero', image: '/a.png' }, { image: '/b.png' }])
  })

  it('ignores a status-only call for an id it has never seen and bounds history', () => {
    expect(reduceDeliverables([{ id: 'ghost', domain: 'X', status: 'done' }])).toEqual([])

    const many = Array.from({ length: MAX_HISTORY + 10 }, (_, value) => ({ id: 'n', domain: 'D', value }))
    const [n] = reduceDeliverables(many)

    expect(n.values).toHaveLength(MAX_HISTORY)
    expect(n.values.at(-1)).toBe(MAX_HISTORY + 9)
  })
})

describe('deliverablesSnapshot', () => {
  const transcript = [
    message({ type: 'text', text: 'Cut the tests' }),
    message(
      bridged([{ name: 'deliverable', arguments: { id: 'tests', domain: 'Pantheon tests', value: 1240 } }]),
      call({ id: 'page', domain: 'Gimme', image: '/tmp/1.png' }),
      call({ id: 'tests', domain: 'Pantheon tests', value: 980 })
    )
  ]

  it('groups by domain in first-seen order', () => {
    const snapshot = deliverablesSnapshot(transcript)

    expect(snapshot.count).toBe(2)
    expect(snapshot.groups.map(group => group.domain)).toEqual(['Pantheon tests', 'Gimme'])
    expect(snapshot.groups[0].items[0].values).toEqual([1240, 980])
  })

  it('hands back the previous snapshot while nothing drawable changed (streaming flushes)', () => {
    const first = deliverablesSnapshot(transcript)
    const flushed = [...transcript, message({ type: 'text', text: 'still typing…' })]

    expect(deliverablesSnapshot(flushed, first)).toBe(first)
    expect(deliverablesSnapshot([message({ type: 'text', text: 'hi' })])).toBe(EMPTY_DELIVERABLES)
  })

  it('collects updates in transcript order', () => {
    expect(collectDeliverableUpdates(transcript).map(update => update.id)).toEqual(['tests', 'page', 'tests'])
  })
})

describe('display math', () => {
  it('formats the change against the baseline with a true minus and percent', () => {
    const change = seriesChange([1240, 980, 712], { better: 'lower' })!

    expect(formatChange(change, 0, 'en')).toBe('−528 · −43%')
    expect(change.tone).toBe('good')
  })

  it('colours by the direction a target implies when none is declared', () => {
    expect(seriesChange([40, 58], { target: 60 })?.tone).toBe('good')
    expect(seriesChange([40, 30], { target: 60 })?.tone).toBe('bad')
    expect(seriesChange([40, 30])?.tone).toBe('neutral')
  })

  it('needs two points or an explicit baseline before showing a change', () => {
    expect(seriesChange([5])).toBeNull()
    expect(seriesChange([5], { baseline: 10 })).toMatchObject({ delta: -5 })
  })

  it('measures progress toward the target from the baseline', () => {
    expect(targetProgress([1240, 712], undefined, 600)).toBeCloseTo(528 / 640)
    expect(targetProgress([1240, 500], undefined, 600)).toBe(1)
    expect(targetProgress([1240], undefined, undefined)).toBeNull()
  })

  it('keeps decimals consistent across a series', () => {
    expect(seriesDecimals([60, 58.4, 41.25])).toBe(2)
    expect(seriesDecimals([1240, 980])).toBe(0)
  })
})
