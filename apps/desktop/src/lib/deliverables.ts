/**
 * Deliverables: a chat's measurable or visible outcomes, folded from its `deliverable` tool calls.
 *
 * The backend tool (plugins/hermes-deliverables) is stateless; the calls in the transcript ARE the record. Live
 * tool parts and hydrated history share the session's message array, so one fold serves both: a running call shows
 * at once, a call whose result says `ok: false` drops out, and a resumed chat folds to the same widgets.
 *
 * The parse mirrors the tool's own (plugins/hermes-deliverables/deliverable.py): forgiving on numbers ("1,240")
 * and on `direction: down|up`, strict on shape. Anything it can't read is skipped, never thrown.
 */

export const DELIVERABLE_TOOL_NAME = 'deliverable'

export type DeliverableBetter = 'higher' | 'lower'
export type DeliverableKind = 'image' | 'metric' | 'stats'
export type DeliverableStatus = 'active' | 'done'

export interface DeliverableStatInput {
  better?: DeliverableBetter
  name: string
  unit?: string
  value: number
}

/** One call's checked arguments. */
export interface DeliverableUpdate {
  baseline?: number
  better?: DeliverableBetter
  caption?: string
  domain: string
  id: string
  image?: string
  label?: string
  stats?: DeliverableStatInput[]
  status?: DeliverableStatus
  target?: number
  unit?: string
  value?: number
}

export interface DeliverableSeries {
  better?: DeliverableBetter
  name: string
  unit?: string
  values: number[]
}

export interface DeliverableFrame {
  caption?: string
  image: string
}

export interface Deliverable {
  baseline?: number
  better?: DeliverableBetter
  domain: string
  frames: DeliverableFrame[]
  id: string
  kind: DeliverableKind
  label: string
  stats: DeliverableSeries[]
  status: DeliverableStatus
  target?: number
  unit?: string
  values: number[]
}

export interface DeliverableGroup {
  domain: string
  items: Deliverable[]
}

/** History kept per series: enough for a sparkline, bounded for a long session. */
export const MAX_HISTORY = 120
const MAX_STATS = 8

const BETTER: Record<string, DeliverableBetter> = { down: 'lower', higher: 'higher', lower: 'lower', up: 'higher' }
const NUMBER_RE = /^[+-]?(?:\d+(?:[,_]\d{3})*|\d*)(?:\.\d+)?$/

type Rec = Record<string, unknown>

const isRecord = (value: unknown): value is Rec => Boolean(value) && typeof value === 'object' && !Array.isArray(value)

function jsonRecord(value: unknown): Rec | null {
  if (isRecord(value)) {
    return value
  }

  if (typeof value === 'string' && value.trim().startsWith('{')) {
    try {
      const parsed: unknown = JSON.parse(value)

      return isRecord(parsed) ? parsed : null
    } catch {
      return null
    }
  }

  return null
}

function text(value: unknown, limit: number): string | undefined {
  if (typeof value !== 'string' && (typeof value !== 'number' || !Number.isFinite(value))) {
    return undefined
  }

  const clean = String(value).split(/\s+/).filter(Boolean).join(' ')

  return clean ? clean.slice(0, limit) : undefined
}

export function deliverableNumber(value: unknown): number | undefined {
  if (typeof value === 'number') {
    return Number.isFinite(value) ? value : undefined
  }

  if (typeof value !== 'string') {
    return undefined
  }

  const raw = value.trim()

  if (!raw || raw === '+' || raw === '-' || !NUMBER_RE.test(raw)) {
    return undefined
  }

  const parsed = Number(raw.replace(/[,_]/g, ''))

  return Number.isFinite(parsed) ? parsed : undefined
}

const better = (value: unknown): DeliverableBetter | undefined =>
  typeof value === 'string' ? BETTER[value.trim().toLowerCase()] : undefined

function stats(value: unknown): DeliverableStatInput[] | undefined {
  if (!Array.isArray(value)) {
    return undefined
  }

  const seen = new Set<string>()
  const out: DeliverableStatInput[] = []

  for (const item of value.slice(0, MAX_STATS)) {
    if (!isRecord(item)) {
      continue
    }

    const name = text(item.name, 60)
    const number = deliverableNumber(item.value)

    if (!name || number === undefined || seen.has(name)) {
      continue
    }

    seen.add(name)
    const unit = text(item.unit, 16)
    const dir = better(item.better ?? item.direction)
    out.push({ name, value: number, ...(unit ? { unit } : {}), ...(dir ? { better: dir } : {}) })
  }

  return out.length ? out : undefined
}

function parseDeliverableFields(args: Rec): Omit<DeliverableUpdate, 'domain' | 'id'> {
  const fields: Omit<DeliverableUpdate, 'domain' | 'id'> = {}
  const label = text(args.label, 60)
  const unit = text(args.unit, 16)
  const caption = text(args.caption, 140)
  const value = deliverableNumber(args.value)
  const baseline = deliverableNumber(args.baseline)
  const target = deliverableNumber(args.target)
  const dir = better(args.better ?? args.direction)
  const statList = stats(args.stats)
  const image = typeof args.image === 'string' && args.image.trim() ? args.image.trim() : undefined
  const status = args.status === 'done' || args.status === 'active' ? args.status : undefined

  Object.assign(
    fields,
    label && { label },
    unit && { unit },
    caption && { caption },
    value !== undefined && { value },
    baseline !== undefined && { baseline },
    target !== undefined && { target },
    dir && { better: dir },
    status && { status }
  )

  // One kind per call, the same precedence the tool refuses ambiguity with.
  if (value === undefined && statList) {
    fields.stats = statList
  } else if (value === undefined && image) {
    fields.image = image
  }

  return fields
}

/** The checked update for one call's arguments, or null when it carries nothing the panel can draw. */
export function parseDeliverableArgs(raw: unknown): DeliverableUpdate | null {
  const args = jsonRecord(raw)

  if (!args) {
    return null
  }

  const id = text(args.id, 64)
  const domain = text(args.domain, 48)

  if (!id || !domain) {
    return null
  }

  const fields = parseDeliverableFields(args)
  const drawable = fields.value !== undefined || fields.stats || fields.image || fields.status || fields.label

  return drawable ? { domain, id, ...fields } : null
}

/** `{"ok": false}` from the tool, or a failed part: the call never happened as far as the panel is concerned. */
function refused(result: unknown): boolean {
  const record = jsonRecord(result)

  if (record) {
    return record.ok === false
  }

  return typeof result === 'string' && /"ok"\s*:\s*false/.test(result)
}

/** Entries of a deferred-tool bridge call (`tool_call`): `calls` as an array or JSON string, or the legacy
 *  `{name, arguments}` shape. Mirrors the backend's `normalize_tool_call_entries`. */
function bridgeEntries(args: unknown): { arguments: unknown; name: string }[] {
  const record = jsonRecord(args)

  if (!record) {
    return []
  }

  let calls: unknown = record.calls

  if (typeof calls === 'string') {
    try {
      calls = JSON.parse(calls)
    } catch {
      calls = null
    }
  }

  if (isRecord(calls)) {
    calls = [calls]
  }

  if (!Array.isArray(calls)) {
    calls = typeof record.name === 'string' ? [{ arguments: record.arguments, name: record.name }] : []
  }

  return (calls as unknown[]).flatMap(entry =>
    isRecord(entry) && typeof entry.name === 'string' ? [{ arguments: entry.arguments, name: entry.name.trim() }] : []
  )
}

interface ToolPartLike {
  args?: unknown
  isError?: boolean
  result?: unknown
  toolName?: unknown
  type?: unknown
}

const partCache = new WeakMap<object, readonly DeliverableUpdate[]>()
const NONE: readonly DeliverableUpdate[] = []

/** Updates carried by one transcript part: a direct `deliverable` call, or the deliverable entries of a bridge call. */
export function deliverableUpdatesFromPart(part: unknown): readonly DeliverableUpdate[] {
  if (!isRecord(part) || part.type !== 'tool-call') {
    return NONE
  }

  const cached = partCache.get(part)

  if (cached) {
    return cached
  }

  const tool = part as ToolPartLike
  let out: readonly DeliverableUpdate[] = NONE

  if (!tool.isError && !refused(tool.result)) {
    if (tool.toolName === DELIVERABLE_TOOL_NAME) {
      const update = parseDeliverableArgs(tool.args)
      out = update ? [update] : NONE
    } else if (tool.toolName === 'tool_call') {
      const updates = bridgeEntries(tool.args)
        .filter(entry => entry.name === DELIVERABLE_TOOL_NAME)
        .flatMap(entry => parseDeliverableArgs(entry.arguments) ?? [])

      out = updates.length ? updates : NONE
    }
  }

  partCache.set(part, out)

  return out
}

/** Every update in transcript order. */
export function collectDeliverableUpdates(messages: readonly { parts?: unknown }[]): DeliverableUpdate[] {
  const updates: DeliverableUpdate[] = []

  for (const message of messages) {
    if (Array.isArray(message?.parts)) {
      for (const part of message.parts) {
        updates.push(...deliverableUpdatesFromPart(part))
      }
    }
  }

  return updates
}

const push = (values: number[], value: number) => {
  values.push(value)

  if (values.length > MAX_HISTORY) {
    values.splice(0, values.length - MAX_HISTORY)
  }
}

const kindOf = (update: DeliverableUpdate): DeliverableKind | null =>
  update.value !== undefined ? 'metric' : update.stats ? 'stats' : update.image ? 'image' : null

function apply(current: Deliverable, update: DeliverableUpdate) {
  current.domain = update.domain
  current.label = update.label ?? current.label
  current.unit = update.unit ?? current.unit
  current.better = update.better ?? current.better
  current.target = update.target ?? current.target
  current.baseline = update.baseline ?? current.baseline
  current.status = update.status ?? current.status

  const kind = kindOf(update)
  const empty = !current.values.length && !current.stats.length && !current.frames.length

  if (kind && empty) {
    current.kind = kind
  }

  if (update.value !== undefined) {
    push(current.values, update.value)
  }

  for (const stat of update.stats ?? []) {
    let series = current.stats.find(entry => entry.name === stat.name)

    if (!series) {
      series = { name: stat.name, values: [] }
      current.stats.push(series)
    }

    series.unit = stat.unit ?? series.unit
    series.better = stat.better ?? series.better
    push(series.values, stat.value)
  }

  if (update.image) {
    current.frames.push({ image: update.image, ...(update.caption ? { caption: update.caption } : {}) })

    if (current.frames.length > MAX_HISTORY) {
      current.frames.splice(0, current.frames.length - MAX_HISTORY)
    }
  }
}

/** Fold updates into deliverables in first-seen order. A status-only call for an unknown id is ignored. */
export function reduceDeliverables(updates: readonly DeliverableUpdate[]): Deliverable[] {
  const byId = new Map<string, Deliverable>()

  for (const update of updates) {
    let current = byId.get(update.id)

    if (!current) {
      const kind = kindOf(update)

      if (!kind && !update.label) {
        continue
      }

      current = {
        domain: update.domain,
        frames: [],
        id: update.id,
        kind: kind ?? 'metric',
        label: update.label ?? update.id,
        stats: [],
        status: 'active',
        values: []
      }
      byId.set(update.id, current)
    }

    apply(current, update)
  }

  return [...byId.values()]
}

/** Deliverables under their domain, domains in the order they first appeared. */
export function groupDeliverables(items: readonly Deliverable[]): DeliverableGroup[] {
  const groups = new Map<string, Deliverable[]>()

  for (const item of items) {
    const list = groups.get(item.domain) ?? []
    list.push(item)
    groups.set(item.domain, list)
  }

  return [...groups].map(([domain, list]) => ({ domain, items: list }))
}

export interface DeliverablesSnapshot {
  count: number
  groups: DeliverableGroup[]
  key: string
}

export const EMPTY_DELIVERABLES: DeliverablesSnapshot = { count: 0, groups: [], key: '' }

/** The transcript's deliverables. Returns `previous` itself when nothing a widget draws changed, so a streaming
 *  flush (a new array every ~40ms) costs one cached walk and re-renders nothing. */
export function deliverablesSnapshot(
  messages: readonly { parts?: unknown }[],
  previous: DeliverablesSnapshot = EMPTY_DELIVERABLES
): DeliverablesSnapshot {
  const updates = collectDeliverableUpdates(messages)

  if (!updates.length) {
    return previous.count === 0 ? previous : EMPTY_DELIVERABLES
  }

  const key = JSON.stringify(updates)

  if (key === previous.key) {
    return previous
  }

  const items = reduceDeliverables(updates)

  return items.length ? { count: items.length, groups: groupDeliverables(items), key } : EMPTY_DELIVERABLES
}

// ── display math ─────────────────────────────────────────────────────────────

export type DeliverableTone = 'bad' | 'good' | 'neutral'

/** The better direction: declared, else implied by a target below or above the baseline. */
export function effectiveBetter(
  declared: DeliverableBetter | undefined,
  baseline: number | undefined,
  target: number | undefined
): DeliverableBetter | undefined {
  if (declared) {
    return declared
  }

  if (baseline === undefined || target === undefined || baseline === target) {
    return undefined
  }

  return target < baseline ? 'lower' : 'higher'
}

export interface SeriesChange {
  baseline: number
  current: number
  delta: number
  /** Fraction of the baseline (−0.43 = 43% lower); null when the baseline is 0. */
  ratio: null | number
  tone: DeliverableTone
}

/** Change from the baseline (explicit, else the first value) to the latest value; null before there is a change. */
export function seriesChange(
  values: readonly number[],
  options: { baseline?: number; better?: DeliverableBetter; target?: number } = {}
): null | SeriesChange {
  const current = values.at(-1)
  const baseline = options.baseline ?? values[0]

  if (current === undefined || baseline === undefined || (values.length < 2 && options.baseline === undefined)) {
    return null
  }

  const delta = current - baseline
  const dir = effectiveBetter(options.better, baseline, options.target)

  const tone: DeliverableTone =
    delta === 0 || !dir ? 'neutral' : (delta < 0) === (dir === 'lower') ? 'good' : 'bad'

  return { baseline, current, delta, ratio: baseline === 0 ? null : delta / Math.abs(baseline), tone }
}

/** How far the latest value has come from the baseline toward the target, 0..1; null without both ends. */
export function targetProgress(values: readonly number[], baseline?: number, target?: number): null | number {
  const current = values.at(-1)
  const start = baseline ?? values[0]

  if (current === undefined || start === undefined || target === undefined || start === target) {
    return null
  }

  return Math.min(1, Math.max(0, (current - start) / (target - start)))
}

/** Decimal places that keep every value in a series the same width (0–2). */
export function seriesDecimals(values: readonly number[]): number {
  let decimals = 0

  for (const value of values) {
    const [, fraction = ''] = String(value).split('.')
    decimals = Math.max(decimals, Math.min(2, fraction.length))
  }

  return decimals
}

const MINUS = '−'

export function formatDeliverableNumber(value: number, decimals: number, locale?: string): string {
  const text = new Intl.NumberFormat(locale, {
    maximumFractionDigits: decimals,
    minimumFractionDigits: decimals
  }).format(Math.abs(value))

  return value < 0 ? `${MINUS}${text}` : text
}

/** "−412 · −38%" ("+3" when the baseline is 0). */
export function formatChange(change: SeriesChange, decimals: number, locale?: string): string {
  const sign = change.delta > 0 ? '+' : change.delta < 0 ? MINUS : ''
  const amount = `${sign}${formatDeliverableNumber(Math.abs(change.delta), decimals, locale)}`

  if (change.ratio === null || change.delta === 0) {
    return amount
  }

  const percent = Math.abs(change.ratio * 100)
  const shown = new Intl.NumberFormat(locale, { maximumFractionDigits: percent < 1 ? 1 : 0 }).format(percent)

  return `${amount} · ${sign}${shown}%`
}
