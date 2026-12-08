import { useState } from 'react'

import { ZoomableImage } from '@/components/chat/zoomable-image'
import { Codicon } from '@/components/ui/codicon'
import { StatusPulse } from '@/components/ui/status-pulse'
import { useMediaImage } from '@/hooks/use-media-image'
import { useI18n } from '@/i18n'
import {
  type Deliverable,
  type DeliverableFrame,
  type DeliverableSeries,
  effectiveBetter,
  formatChange,
  formatDeliverableNumber,
  type SeriesChange,
  seriesChange,
  seriesDecimals,
  targetProgress
} from '@/lib/deliverables'
import { cn } from '@/lib/utils'

import { Odometer } from './odometer'
import { Sparkline } from './sparkline'

const TONE_TEXT = {
  bad: 'text-(--ui-red)',
  good: 'text-(--ui-green)',
  neutral: 'text-(--ui-text-tertiary)'
} as const

export function DeliverableWidget({ item, live }: { item: Deliverable; live: boolean }) {
  return (
    <article
      className="flex flex-col gap-3 rounded-lg bg-(--ui-widget-surface-background) p-4"
      data-deliverable-id={item.id}
      data-deliverable-kind={item.kind}
      data-status={item.status}
    >
      <WidgetHeader item={item} live={live} />
      {item.kind === 'image' ? (
        <ImageBody frames={item.frames} label={item.label} />
      ) : item.kind === 'stats' ? (
        <StatsBody stats={item.stats} />
      ) : (
        <MetricBody item={item} />
      )}
    </article>
  )
}

function WidgetHeader({ item, live }: { item: Deliverable; live: boolean }) {
  const { t } = useI18n()
  const copy = t.deliverables
  const done = item.status === 'done'

  return (
    <header className="flex min-w-0 items-center gap-2">
      <h3 className="min-w-0 flex-1 truncate text-xs font-medium text-(--ui-text-secondary)">{item.label}</h3>
      {done ? (
        <span className="flex shrink-0 items-center gap-1 text-[0.6875rem] text-(--ui-text-tertiary)">
          <Codicon name="check" size="0.75rem" />
          {copy.done}
        </span>
      ) : (
        live && (
          <span aria-label={copy.updating} className="relative grid size-2 shrink-0 place-items-center" role="status">
            <StatusPulse className="absolute inset-0 rounded-full bg-(--theme-primary)" kind="ping" opacity={0.5} />
            <span className="relative size-1.5 rounded-full bg-(--theme-primary)" />
          </span>
        )
      )}
    </header>
  )
}

function Change({ change, className, decimals }: { change: null | SeriesChange; className?: string; decimals: number }) {
  const { locale } = useI18n()

  if (!change) {
    return null
  }

  return (
    <span className={cn('tabular-nums', TONE_TEXT[change.tone], className)} data-slot="deliverable-change">
      {formatChange(change, decimals, locale)}
    </span>
  )
}

function MetricBody({ item }: { item: Deliverable }) {
  const { locale, t } = useI18n()
  const current = item.values.at(-1)

  if (current === undefined) {
    return null
  }

  const decimals = seriesDecimals([...item.values, ...(item.target === undefined ? [] : [item.target])])
  const better = effectiveBetter(item.better, item.baseline ?? item.values[0], item.target)
  const change = seriesChange(item.values, { baseline: item.baseline, better, target: item.target })
  const progress = targetProgress(item.values, item.baseline, item.target)

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-col gap-1">
        <div className="flex min-w-0 items-baseline gap-1.5">
          <Odometer
            className="text-[2rem] leading-none font-semibold tracking-tight text-(--ui-text-primary)"
            text={formatDeliverableNumber(current, decimals, locale)}
            value={current}
          />
          {item.unit && <span className="truncate text-sm text-(--ui-text-tertiary)">{item.unit}</span>}
        </div>
        <Change change={change} className="text-xs" decimals={decimals} />
      </div>
      {progress !== null && item.target !== undefined && (
        <div className="flex items-center gap-3">
          <span
            aria-valuemax={100}
            aria-valuemin={0}
            aria-valuenow={Math.round(progress * 100)}
            className="h-1 flex-1 overflow-hidden rounded-full bg-(--ui-stroke-tertiary)"
            role="progressbar"
          >
            <span
              className="deliverable-progress block h-full origin-left rounded-full bg-(--ui-text-secondary)"
              style={{ transform: `scaleX(${progress})` }}
            />
          </span>
          <span className="shrink-0 text-[0.6875rem] tabular-nums text-(--ui-text-tertiary)">
            {t.deliverables.target(formatDeliverableNumber(item.target, decimals, locale))}
          </span>
        </div>
      )}
      <Sparkline tone={change?.tone} values={item.values} />
    </div>
  )
}

function StatsBody({ stats }: { stats: readonly DeliverableSeries[] }) {
  return (
    <div className="grid grid-cols-[repeat(auto-fit,minmax(5rem,1fr))] gap-x-4 gap-y-4">
      {stats.map(stat => (
        <Stat key={stat.name} stat={stat} />
      ))}
    </div>
  )
}

function Stat({ stat }: { stat: DeliverableSeries }) {
  const { locale } = useI18n()
  const current = stat.values.at(-1)

  if (current === undefined) {
    return null
  }

  const decimals = seriesDecimals(stat.values)
  const change = seriesChange(stat.values, { better: stat.better })

  return (
    <div className="flex min-w-0 flex-col gap-1" data-stat={stat.name}>
      <span className="truncate text-[0.6875rem] text-(--ui-text-tertiary)">{stat.name}</span>
      <span className="flex min-w-0 items-baseline gap-1">
        <Odometer
          className="text-lg leading-none font-semibold tracking-tight text-(--ui-text-primary)"
          text={formatDeliverableNumber(current, decimals, locale)}
          value={current}
        />
        {stat.unit && <span className="truncate text-[0.6875rem] text-(--ui-text-tertiary)">{stat.unit}</span>}
      </span>
      <Change change={change} className="text-[0.6875rem]" decimals={decimals} />
      <Sparkline className="mt-1 h-4" tone={change?.tone} values={stat.values} />
    </div>
  )
}

function ImageBody({ frames, label }: { frames: readonly DeliverableFrame[]; label: string }) {
  const { t } = useI18n()
  // null follows the newest frame; picking an older one pins it until the newest is picked again.
  const [picked, setPicked] = useState<null | number>(null)
  const index = picked !== null && picked < frames.length - 1 ? picked : frames.length - 1
  const frame = frames[index]

  if (!frame) {
    return null
  }

  return (
    <div className="flex flex-col gap-2">
      <FrameImage alt={frame.caption || label} frame={frame} key={`${index}:${frame.image}`} />
      {frame.caption && <p className="text-xs text-pretty text-(--ui-text-secondary)">{frame.caption}</p>}
      {frames.length > 1 && (
        <div className="-mx-1 flex gap-1.5 overflow-x-auto px-1 py-1" role="list">
          {frames.map((entry, position) => (
            <button
              aria-current={position === index ? 'true' : undefined}
              aria-label={t.deliverables.frame(position + 1, frames.length)}
              className={cn(
                'relative h-9 w-14 shrink-0 cursor-pointer overflow-hidden rounded-[4px] outline-1 -outline-offset-1 outline-black/10 transition-[opacity,box-shadow] duration-100 active:scale-[0.96] dark:outline-white/10',
                position === index
                  ? 'opacity-100 ring-1 ring-(--ui-text-secondary) ring-offset-1 ring-offset-(--ui-widget-surface-background)'
                  : 'opacity-60 hover:opacity-100 hover:transition-none'
              )}
              data-frame={position + 1}
              key={`${position}:${entry.image}`}
              onClick={() => setPicked(position === frames.length - 1 ? null : position)}
              role="listitem"
              type="button"
            >
              <Thumb image={entry.image} />
            </button>
          ))}
        </div>
      )}
    </div>
  )
}

function FrameImage({ alt, frame }: { alt: string; frame: DeliverableFrame }) {
  const media = useMediaImage(frame.image, 16 / 10)

  return (
    <div className="aspect-[16/10] w-full overflow-hidden rounded-md bg-(--ui-stroke-quaternary) outline-1 -outline-offset-1 outline-black/10 dark:outline-white/10">
      {media.src && !media.failed && (
        <ZoomableImage
          alt={alt}
          buttonClassName="block size-full cursor-zoom-in"
          className="size-full object-contain"
          containerClassName="block size-full"
          data-slot="deliverable-frame"
          onError={media.onError}
          onLoad={event => media.onLoad(event.currentTarget)}
          src={media.src}
        />
      )}
    </div>
  )
}

function Thumb({ image }: { image: string }) {
  const media = useMediaImage(image, 16 / 10)

  return media.src && !media.failed ? (
    <img alt="" className="size-full object-cover" onError={media.onError} src={media.src} />
  ) : (
    <span className="block size-full bg-(--ui-stroke-quaternary)" />
  )
}
