import * as fs from 'node:fs'
import * as path from 'node:path'

import { _electron, type ElectronApplication, expect, test } from '@playwright/test'

import { coreAppEnv, createCoreSandbox, sandboxProcesses, waitForInteractive, writeProviderHome } from './core/harness'
import { startScriptedProvider } from './core/provider'

interface Palette {
  accent: string
  background: string
  foreground: string
  selection_contrast: number
  selection_text: string
  surface: string
  worst_case_body_contrast: number
}

const evidenceDir = process.env.HERMES_WALGLASS_EVIDENCE_DIR
const packagedDir = process.env.HERMES_E2E_PACKAGED_DIR
const compositor = process.env.HERMES_WALGLASS_COMPOSITOR === '1'

test.skip(!evidenceDir || !packagedDir, 'native WalGlass fixture requires isolated evidence and packaged paths')
test.setTimeout(240_000)

const palette = (accent: string): Palette => ({
  background: '#0c1318',
  surface: '#1c2329',
  foreground: '#f5f6f8',
  accent,
  selection_text: '#06090a',
  selection_contrast: 7.35,
  worst_case_body_contrast: 10.14
})

function writeAtomic(file: string, value: string): void {
  fs.mkdirSync(path.dirname(file), { recursive: true })
  const temporary = `${file}.fixture-tmp`
  fs.writeFileSync(temporary, value)
  fs.renameSync(temporary, file)
}

async function launch(executable: string, env: Record<string, string>, cwd: string) {
  const app = await _electron.launch({
    executablePath: executable,
    args: [
      '--disable-gpu',
      '--no-sandbox',
      ...(compositor ? ['--ozone-platform=wayland', '--class=HermesArchieFixture'] : ['--ozone-platform=x11'])
    ],
    env,
    cwd
  })

  const page = await app.firstWindow()
  await waitForInteractive(app, page, 60_000)

  return { app, page }
}

async function painted(page: Awaited<ReturnType<typeof launch>>['page']) {
  return page.evaluate(() => ({
    accent: document.documentElement.style.getPropertyValue('--theme-primary'),
    background: document.documentElement.style.getPropertyValue('--theme-background-seed'),
    stored: window.localStorage.getItem('hermes-desktop-theme-v2'),
    theme: document.documentElement.dataset.hermesTheme ?? ''
  }))
}

test('packaged picker selects Archie and live fixed-file updates preserve intent', async () => {
  const provider = await startScriptedProvider()
  const sandbox = createCoreSandbox('walglass-native')
  writeProviderHome(sandbox.hermesHome, provider.url)
  const paletteFile = path.join(sandbox.home, '.local', 'share', 'wal-glass', 'palette.json')
  const executable = path.join(packagedDir!, 'Hermes')
  const env = coreAppEnv(sandbox)
  fs.mkdirSync(evidenceDir!, { recursive: true })
  const results: Record<string, unknown> = {}
  let app: ElectronApplication | undefined

  try {
    writeAtomic(paletteFile, JSON.stringify(palette('#6aa2d4')))
    let launched = await launch(executable, env, sandbox.root)
    app = launched.app
    let page = launched.page

    await page.getByRole('button', { name: 'Open settings' }).click()

    if (compositor) {
      await page.getByRole('button', { name: 'Appearance', exact: true }).click()
      await page.getByRole('button', { name: 'Theme', exact: true }).click()
    } else {
      await page.getByRole('button', { name: /Main model/ }).click()
      await page.getByRole('menuitem', { name: 'Theme', exact: true }).click()
    }

    const archie = page.locator('button').filter({ hasText: 'Archie' }).first()
    await expect(archie).toBeVisible()
    await archie.click()
    await expect.poll(async () => (await painted(page)).accent).toBe('#6aa2d4')

    const nativeWindow = await app.browserWindow(page)
    const measureNative = () => nativeWindow.evaluate(async win => {
      const shot = await win.webContents.capturePage()
      const pixels = shot.toBitmap()
      let translucent = 0

      for (let i = 3; i < pixels.length; i += 4) {
        if (pixels[i] > 0 && pixels[i] < 255) {translucent++}
      }

      return { background: win.getBackgroundColor(), opacity: win.getOpacity(), translucent, total: pixels.length / 4 }
    })

    if (compositor) {
      await expect.poll(async () => {
        const sample = await measureNative()
        return sample.translucent / sample.total
      }).toBeGreaterThan(0.1)
    }
    const native = await measureNative()
    fs.writeFileSync(path.join(evidenceDir!, 'native-alpha.json'), JSON.stringify(native))
    expect(native.opacity).toBe(1)
    // Electron's getter normalizes the clear native backing to RGB on Linux;
    // the captured pixel alpha below is the transparency contract.
    expect(native.background).toMatch(/^#000000(?:00)?$/)

    if (compositor) {expect(native.translucent).toBeGreaterThan(native.total * 0.1)}
    expect(await page.evaluate(() => getComputedStyle(document.body).backgroundColor)).toMatch(/0\.82\)/)

    const inkAlpha = await page.evaluate(() => {
      const probe = document.createElement('span')
      document.body.append(probe)
      const canvas = document.createElement('canvas')
      canvas.width = canvas.height = 1
      const ctx = canvas.getContext('2d')!

      const alpha = ['--ui-text-primary', '--ui-text-secondary', '--ui-text-tertiary', '--ui-text-quaternary'].map(
        token => {
          probe.style.color = `var(${token})`
          ctx.clearRect(0, 0, 1, 1)
          ctx.fillStyle = getComputedStyle(probe).color
          ctx.fillRect(0, 0, 1, 1)

          return ctx.getImageData(0, 0, 1, 1).data[3]
        }
      )

      probe.remove()

      return alpha
    })

    expect(inkAlpha).toEqual([255, 255, 255, 255])
    await page.screenshot({ path: path.join(evidenceDir!, 'native-archie-selected.png'), fullPage: true })
    results.clicked = await painted(page)

    writeAtomic(paletteFile, JSON.stringify(palette('#d48b6a')))
    await expect.poll(async () => (await painted(page)).accent).toBe('#d48b6a')
    results.liveRepaint = await painted(page)

    const nous = page.locator('button').filter({ hasText: /^Nous/ }).first()
    await nous.click()
    await expect(page.locator('html')).not.toHaveAttribute('data-archie-glass')
    const stockAlpha = await page.evaluate(() => {
      const canvas = document.createElement('canvas')
      canvas.width = canvas.height = 1
      const ctx = canvas.getContext('2d')!
      ctx.fillStyle = getComputedStyle(document.body).backgroundColor
      ctx.fillRect(0, 0, 1, 1)

      return ctx.getImageData(0, 0, 1, 1).data[3]
    })
    expect(stockAlpha).toBe(255)
    const nonSelectedBefore = await painted(page)
    writeAtomic(paletteFile, JSON.stringify(palette('#7cbf73')))
    await expect.poll(async () => (await painted(page)).theme).toBe('nous')
    const nonSelectedAfter = await painted(page)
    expect(nonSelectedAfter.accent).toBe(nonSelectedBefore.accent)
    results.nonSelectedUpdate = { before: nonSelectedBefore, after: nonSelectedAfter }

    await archie.click()
    await expect.poll(async () => (await painted(page)).accent).toBe('#7cbf73')
    writeAtomic(paletteFile, '{malformed')
    await nous.click()
    await archie.click()
    await expect.poll(async () => (await painted(page)).accent).toBe('#7cbf73')
    results.malformedLiveRetainsLastGood = await painted(page)

    writeAtomic(paletteFile, JSON.stringify(palette('#7cbf73')))
    await app.close()
    app = undefined

    launched = await launch(executable, env, sandbox.root)
    app = launched.app
    page = launched.page
    await expect.poll(async () => (await painted(page)).theme).toBe('archie')
    results.restartPersistence = await painted(page)
    await app.close()
    app = undefined

    fs.unlinkSync(paletteFile)
    launched = await launch(executable, env, sandbox.root)
    app = launched.app
    page = launched.page
    await expect.poll(async () => (await painted(page)).theme).not.toBe('archie')
    results.missingFallback = await painted(page)
    await app.close()
    app = undefined

    writeAtomic(paletteFile, '{malformed')
    launched = await launch(executable, env, sandbox.root)
    app = launched.app
    page = launched.page
    await expect.poll(async () => (await painted(page)).theme).not.toBe('archie')
    results.malformedInitialFallback = await painted(page)

    fs.writeFileSync(path.join(evidenceDir!, 'native-fixture-results.json'), `${JSON.stringify(results, null, 2)}\n`)
  } finally {
    await app?.close().catch(() => undefined)
    await provider.close()

    for (const proc of sandboxProcesses(sandbox)) {
      try {
        process.kill(proc.pid, 'SIGKILL')
      } catch {
        // already gone
      }
    }

    sandbox.cleanup()
  }
})
