export interface FrameTimeSample {
  durationMs: number
  frames: number
  p50Ms: number | null
  p95Ms: number | null
}

let activeSample: Promise<FrameTimeSample> | undefined

export function sampleFrameTimes(source: 'startup' | 'about'): Promise<FrameTimeSample> {
  if (activeSample) {
    return activeSample
  }

  activeSample = new Promise<FrameTimeSample>(resolve => {
    const start = performance.now()
    const deltas: number[] = []
    let previous: number | null = null
    let frame = 0

    const observe = (now: number) => {
      if (previous !== null) {
        deltas.push(now - previous)
      }

      previous = now
      frame = requestAnimationFrame(observe)
    }

    frame = requestAnimationFrame(observe)
    setTimeout(() => {
      cancelAnimationFrame(frame)
      deltas.sort((a, b) => a - b)
      const percentile = (fraction: number) =>
        deltas.length ? Math.round(deltas[Math.ceil(deltas.length * fraction) - 1] * 100) / 100 : null

      resolve({
        durationMs: Math.round(performance.now() - start),
        frames: deltas.length,
        p50Ms: percentile(0.5),
        p95Ms: percentile(0.95)
      })
    }, 10_000)
  }).then(sample => {
    window.hermesDesktop?.diagnostics?.log('rendering', JSON.stringify({ source, ...sample }))
    activeSample = undefined
    return sample
  })

  return activeSample
}
