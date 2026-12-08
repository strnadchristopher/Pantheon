import { describe, expect, it } from 'vitest'

import { describeRendering } from './rendering-diagnostics'

const hardware = {
  accelerated: true,
  featureStatus: { gpu_compositing: 'enabled' },
  gpuInfo: { gpuDevice: [{ vendorId: 0x8086 }, { active: true, vendorId: 0x10de, deviceString: 'RTX 4070' }] },
  remoteDisplayReason: null,
  disableGpu: false,
  disableCompositing: false,
  windowsFallback: false,
  linuxFallback: false,
  nvidiaFallback: false,
  stickyFallback: false
}

describe('rendering diagnostics', () => {
  it('identifies the active NVIDIA adapter on a machine with integrated graphics', () => {
    expect(describeRendering(hardware)).toEqual({
      mode: 'hardware',
      device: 'NVIDIA RTX 4070',
      reasons: [],
      canClearFallback: false
    })
  })

  it('reports every active fallback and exposes a sticky marker for recovery', () => {
    expect(
      describeRendering({
        ...hardware,
        accelerated: false,
        disableGpu: true,
        disableCompositing: true,
        remoteDisplayReason: 'override (HERMES_DESKTOP_DISABLE_GPU)',
        windowsFallback: true,
        stickyFallback: true
      })
    ).toMatchObject({
      mode: 'software',
      reasons: [
        'override (HERMES_DESKTOP_DISABLE_GPU)',
        '--disable-gpu',
        '--disable-gpu-compositing',
        'Windows stack-cookie fallback'
      ],
      canClearFallback: true
    })
  })

  it('reports Chromium software compositing when no launch policy forced it', () => {
    expect(
      describeRendering({
        ...hardware,
        featureStatus: { gpu_compositing: 'unavailable_software' }
      })
    ).toMatchObject({
      mode: 'software',
      reasons: ['Chromium GPU compositing: unavailable_software']
    })
  })
})
