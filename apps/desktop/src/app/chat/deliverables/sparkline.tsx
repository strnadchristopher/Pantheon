import { cn } from '@/lib/utils'

const TONE_CLASS = {
  bad: 'bg-(--ui-red)',
  good: 'bg-(--ui-green)',
  neutral: 'bg-(--ui-text-secondary)'
} as const

/**
 * A series' path as one hairline, latest point marked. The SVG stretches to its box (non-scaling stroke keeps the
 * line crisp at any width); the end dot is HTML so it stays round.
 */
export function Sparkline({
  className,
  tone = 'neutral',
  values
}: {
  className?: string
  tone?: keyof typeof TONE_CLASS
  values: readonly number[]
}) {
  if (values.length < 2) {
    return null
  }

  const min = Math.min(...values)
  const max = Math.max(...values)
  const span = max - min || 1
  // Inset so the stroke and the dot are never clipped at the extremes.
  const y = (value: number) => 2 + (1 - (value - min) / span) * 20
  const x = (index: number) => (index / (values.length - 1)) * 100
  const points = values.map((value, index) => `${x(index).toFixed(2)},${y(value).toFixed(2)}`).join(' ')
  const last = values.length - 1

  return (
    <span aria-hidden="true" className={cn('relative block h-6 w-full', className)}>
      <svg className="absolute inset-0 size-full overflow-visible" preserveAspectRatio="none" viewBox="0 0 100 24">
        <polyline
          className="stroke-(--ui-text-tertiary)"
          fill="none"
          points={points}
          strokeLinecap="round"
          strokeLinejoin="round"
          strokeWidth={1.25}
          vectorEffect="non-scaling-stroke"
        />
      </svg>
      <span
        className={cn('absolute size-1.5 -translate-x-1/2 -translate-y-1/2 rounded-full', TONE_CLASS[tone])}
        style={{ left: `${x(last)}%`, top: `${(y(values[last]) / 24) * 100}%` }}
      />
    </span>
  )
}
