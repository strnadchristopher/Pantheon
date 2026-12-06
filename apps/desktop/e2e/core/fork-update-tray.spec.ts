import { createServer } from 'node:http'

import { type ElectronApplication, expect, test } from '@playwright/test'

import { coreAppEnv, createCoreSandbox, launchCoreApp, waitForInteractive, writeProviderHome } from './harness'
import { startScriptedProvider } from './provider'

test('the fork updater announces one actionable row in the native notifications tray', async () => {
  test.skip(process.arch !== 'x64' || !['linux', 'win32'].includes(process.platform), 'fork updater platforms')
  const sandbox = createCoreSandbox('fork-update-tray')
  const provider = await startScriptedProvider()
  let feedChecked = false
  const feed = createServer((_request, response) => {
    feedChecked = true
    response.writeHead(404).end()
  })
  let app: ElectronApplication | undefined

  try {
    writeProviderHome(sandbox.hermesHome, provider.url)
    await new Promise<void>((resolve, reject) => {
      feed.once('error', reject).listen(0, '127.0.0.1', resolve)
    })
    const address = feed.address()
    if (!address || typeof address === 'string') {throw new Error('Expected a loopback feed port')}
    const launched = await launchCoreApp(coreAppEnv(sandbox, {
      HERMES_FORK_UPDATE_FEED: `http://127.0.0.1:${address.port}/latest.json`
    }))
    app = launched.app
    const { page } = launched
    const actions = await app.evaluateHandle(({ ipcMain }) => {
      const counts = { fork: 0, vendor: 0 }
      ipcMain.removeHandler('hermes:fork-update:act')
      ipcMain.handle('hermes:fork-update:act', () => { counts.fork++ })
      ipcMain.removeHandler('hermes:updates:apply')
      ipcMain.handle('hermes:updates:apply', () => { counts.vendor++ })
      return counts
    })
    const publish = (status: { phase: string; buildId?: string; progress?: number; waiting?: boolean }) =>
      launched.app.evaluate(({ BrowserWindow }, state) => {
        for (const window of BrowserWindow.getAllWindows()) {
          window.webContents.send('hermes:fork-update:status', state)
        }
      }, status)

    await waitForInteractive(app, page)
    // Let the updater's first scheduled check settle before sending fixture statuses.
    await expect.poll(() => feedChecked).toBe(true)
    await expect.poll(() => page.evaluate(async () => {
      const { hermesDesktop } = window as unknown as {
        hermesDesktop: { forkUpdate: { status(): Promise<{ phase: string }> } }
      }
      return (await hermesDesktop.forkUpdate.status()).phase
    })).toBe('idle')
    const bell = page.getByRole('button', { name: 'Notifications', exact: true })
    const tray = page.getByRole('dialog', { name: 'Notifications' })
    const update = tray.getByRole('button', { name: 'Update', exact: true })
    const row = tray.getByRole('article').filter({ has: page.getByRole('button', { name: 'Update', exact: true }) })
    await bell.click()
    await expect(tray).toBeVisible()
    await expect(update).toHaveCount(0)
    await bell.click()
    await expect(bell.locator('[data-slot="rail-alert"]')).toHaveCount(0)

    const buildId = 'fixture-build'
    await publish({ phase: 'available', buildId })
    await expect(bell.locator('[data-slot="rail-alert"]')).toBeVisible()
    await expect(page.getByRole('button', { name: 'Update available', exact: true })).toHaveCount(0)
    await bell.click()
    await expect(update).toBeVisible()
    await expect(row.getByText('New', { exact: true })).toBeVisible()
    await page.screenshot({ path: test.info().outputPath('fork-update-notification.png') })
    await update.click()
    await expect.poll(() => actions.jsonValue()).toEqual({ fork: 1, vendor: 0 })

    await publish({ phase: 'downloading', buildId, progress: 42 })
    await expect(tray.getByRole('button', { name: 'Downloading… 42%' })).toBeDisabled()
    await publish({ phase: 'ready_to_restart', buildId, waiting: false })
    await expect(tray.getByRole('button', { name: 'Restart to finish updating' })).toBeVisible()
    expect(await actions.jsonValue()).toEqual({ fork: 1, vendor: 0 })

    await publish({ phase: 'idle' })
    await expect(tray.getByRole('heading', { name: 'Update available' })).toHaveCount(0)
    await bell.click()
    await publish({ phase: 'available', buildId })
    await bell.click()
    await expect(update).toHaveCount(1)
    await expect(row.getByText('New', { exact: true })).toHaveCount(0)
    await expect(bell.locator('[data-slot="rail-alert"]')).toHaveCount(0)
  } finally {
    await app?.close().catch(() => undefined)
    await new Promise<void>(resolve => feed.close(() => resolve()))
    await provider.close()
    sandbox.cleanup()
  }
})
