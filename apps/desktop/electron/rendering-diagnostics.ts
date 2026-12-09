import fs from 'node:fs'
import path from 'node:path'

import type { App, IpcMain, Shell } from 'electron'

import type { RenderingDiagnostics } from '../src/types/rendering'

import { fileExists } from './fs-probes'

interface RenderingInputs {
  accelerated: boolean
  featureStatus: { gpu_compositing?: string }
  gpuInfo: unknown
  remoteDisplayReason: string | null
  disableGpu: boolean
  disableCompositing: boolean
  windowsFallback: boolean
  linuxFallback: boolean
  nvidiaFallback: boolean
  stickyFallback: boolean
}

interface GpuInfo {
  gpuDevice?: GpuDevice[]
  glVendor?: string
  glRenderer?: string
  auxAttributes?: { glVendor?: string; glRenderer?: string }
}

interface GpuDevice {
  active?: boolean
  vendorId?: number
  deviceId?: number
  vendorString?: string
  deviceString?: string
}

export function describeRendering(input: RenderingInputs): RenderingDiagnostics {
  const reasons = [
    input.remoteDisplayReason,
    input.disableGpu && '--disable-gpu',
    input.disableCompositing && '--disable-gpu-compositing',
    input.windowsFallback && 'Windows stack-cookie fallback',
    input.linuxFallback && 'Linux GPU initialization fallback',
    input.nvidiaFallback && 'Linux NVIDIA EGL fallback'
  ].filter((reason): reason is string => typeof reason === 'string')

  const compositing = input.featureStatus.gpu_compositing
  const softwareCompositing = Boolean(compositing && /software|disabled|unavailable/.test(compositing))
  const mode = input.accelerated && !softwareCompositing && reasons.length === 0 ? 'hardware' : 'software'

  if (mode === 'software' && reasons.length === 0) {
    reasons.push(compositing ? `Chromium GPU compositing: ${compositing}` : 'Chromium disabled hardware acceleration')
  }

  return {
    mode,
    device: adapterLabel(input.gpuInfo as GpuInfo | null),
    reasons,
    canClearFallback: input.stickyFallback
  }
}

const vendors: Record<number, string> = { 0x10de: 'NVIDIA', 0x1002: 'AMD', 0x8086: 'Intel', 0x106b: 'Apple' }

function adapterLabel(info: GpuInfo | null): string | null {
  const gpu = info?.gpuDevice?.find(device => device.active) ?? info?.gpuDevice?.[0]
  const vendor = gpu?.vendorString || (gpu?.vendorId === undefined ? '' : vendors[gpu.vendorId])
  const adapter = gpu?.deviceId === undefined ? '' : `0x${gpu.deviceId.toString(16)}`

  return (
    info?.glRenderer ||
    info?.auxAttributes?.glRenderer ||
    [vendor, gpu?.deviceString || adapter].filter(Boolean).join(' ') ||
    info?.glVendor ||
    info?.auxAttributes?.glVendor ||
    null
  )
}

export function registerRenderingDiagnostics(options: {
  app: App
  ipc: IpcMain
  policy: () => Omit<RenderingInputs, 'accelerated' | 'featureStatus' | 'gpuInfo'>
  clearFallback: () => void
  log: (line: string) => void
}): void {
  const { app, ipc, policy, clearFallback, log } = options
  let snapshot: Promise<RenderingDiagnostics> | undefined

  async function collect() {
    const gpuInfo = await app.getGPUInfo('basic').catch((error: unknown) => {
      log(`[rendering] GPU info unavailable: ${error instanceof Error ? error.message : String(error)}`)

      return null
    })
    const featureStatus = app.getGPUFeatureStatus()
    const rendering = describeRendering({
      ...policy(),
      accelerated: app.isHardwareAccelerationEnabled(),
      featureStatus,
      gpuInfo
    })

    log(`[rendering] ${JSON.stringify({ ...rendering, gpuInfo, featureStatus })}`)

    return rendering
  }

  app.on('gpu-info-update', () => {
    if (app.isReady()) {
      snapshot ??= collect()
    }
  })
  void app.whenReady().then(() => {
    // Some software-only launches never emit the GPU-info event.
    setTimeout(() => {
      snapshot ??= collect()
    }, 3000).unref()
  })
  ipc.handle('hermes:diagnostics:rendering', async () => {
    await app.whenReady()
    snapshot ??= collect()

    return { ...(await snapshot), canClearFallback: policy().stickyFallback }
  })
  ipc.handle('hermes:diagnostics:clear-gpu-fallback', event => {
    if (event.senderFrame === event.sender.mainFrame) {
      clearFallback()
    }
  })
  ipc.on('hermes:diagnostics:log', (_event, area: unknown, detail: unknown) => {
    if ((area === 'gateway' || area === 'rendering') && typeof detail === 'string') {
      log(`[${area}] ${detail.slice(0, 6000)}`)
    }
  })
}

export function registerDesktopLogDiagnostics(
  ipc: IpcMain, shell: Shell, logPath: string, recentLines: () => string[]
): void {
  ipc.handle('hermes:logs:reveal', async () => {
    try {
      await fs.promises.mkdir(path.dirname(logPath), { recursive: true })

      if (!fileExists(logPath)) {
        await fs.promises.appendFile(logPath, '')
      }

      shell.showItemInFolder(logPath)

      return { ok: true, path: logPath }
    } catch (error) {
      return { ok: false, path: logPath, error: error.message }
    }
  })

  ipc.handle('hermes:logs:recent', async () => ({ path: logPath, lines: recentLines() }))
}
