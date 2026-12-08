import { useEffect, useState } from 'react'

import { Button } from '@/components/ui/button'
import { type FrameTimeSample, sampleFrameTimes } from '@/lib/frame-time-sample'
import type { RenderingDiagnostics } from '@/types/rendering'

import { ListRow } from './primitives'

export function RenderingSettingsRow() {
  const [rendering, setRendering] = useState<RenderingDiagnostics>()
  const [sample, setSample] = useState<FrameTimeSample>()
  const [sampling, setSampling] = useState(false)
  const [fallbackStatus, setFallbackStatus] = useState<'cleared' | 'error'>()
  const diagnostics = window.hermesDesktop?.diagnostics

  useEffect(() => {
    void diagnostics
      ?.rendering()
      .then(setRendering)
      .catch(() => undefined)
  }, [diagnostics])

  if (!diagnostics || !rendering) {
    return null
  }

  const mode =
    rendering.mode === 'hardware'
      ? `Hardware${rendering.device ? ` (${rendering.device})` : ''}`
      : `Software (${rendering.reasons.join(', ')})`
  const frameTimes = sample
    ? sample.p50Ms === null
      ? 'No frames sampled'
      : `p50 ${sample.p50Ms} ms · p95 ${sample.p95Ms} ms`
    : ''
  const fallback =
    fallbackStatus === 'cleared'
      ? 'GPU fallback cleared. Restart Hermes to apply.'
      : fallbackStatus === 'error'
        ? 'Could not clear the GPU fallback.'
        : ''

  return (
    <ListRow
      action={
        <div className="flex flex-wrap gap-2">
          {rendering.canClearFallback && fallbackStatus !== 'cleared' && (
            <Button
              onClick={() =>
                void diagnostics.clearGpuFallback().then(
                  () => setFallbackStatus('cleared'),
                  () => setFallbackStatus('error')
                )
              }
              size="sm"
              variant="outline"
            >
              Re-enable GPU
            </Button>
          )}
          <Button
            disabled={sampling}
            onClick={() => {
              setSampling(true)
              void sampleFrameTimes('about')
                .then(setSample)
                .finally(() => setSampling(false))
            }}
            size="sm"
            variant="outline"
          >
            {sampling ? 'Sampling…' : 'Sample frame times'}
          </Button>
        </div>
      }
      description={[mode, frameTimes, fallback].filter(Boolean).join(' · ')}
      title="Rendering"
    />
  )
}
