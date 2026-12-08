import { afterEach, expect, it, vi } from 'vitest'

import { sampleFrameTimes } from './frame-time-sample'

afterEach(() => {
  vi.unstubAllGlobals()
  vi.useRealTimers()
})

it('logs the 10-second startup and on-demand frame samples with percentiles', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'performance'] })

  const log = vi.fn()
  const frames: FrameRequestCallback[] = []
  vi.stubGlobal('hermesDesktop', { diagnostics: { log } })
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => frames.push(callback))
  vi.stubGlobal('cancelAnimationFrame', () => undefined)

  for (const source of ['startup', 'about'] as const) {
    frames.length = 0
    const result = sampleFrameTimes(source)

    for (const timestamp of [100, 116, 132, 149, 198]) {
      frames.shift()?.(timestamp)
    }
    await vi.advanceTimersByTimeAsync(10_000)

    const sample = { durationMs: 10_000, frames: 4, p50Ms: 16, p95Ms: 49 }
    await expect(result).resolves.toEqual(sample)
    expect(log).toHaveBeenLastCalledWith('rendering', JSON.stringify({ source, ...sample }))
  }
})
