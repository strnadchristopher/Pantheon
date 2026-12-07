/**
 * Fork: full pages (Capabilities, Library, Routines, …) open as closable overlays over the chat.
 * The session in the main pane stays where it was, and every overlay has a close button.
 */
import { type ElectronApplication, expect, type Page, test } from '@playwright/test'

import {
  coreAppEnv,
  createCoreSandbox,
  currentSessionId,
  launchCoreApp,
  recordWebSockets,
  send,
  waitForInteractive,
  writeProviderHome
} from './harness'
import { startScriptedProvider } from './provider'

const marker = 'U1-pageoverlay'
const reply = 'Synthetic overlay fixture reply'

async function openFromRail(page: Page, name: string) {
  await page.locator('[data-slot="global-nav"]').getByRole('button', { name, exact: true }).first().click()
}

test('rail pages open as closable overlays and the session stays put', async () => {
  const sandbox = createCoreSandbox('page-overlays')
  const provider = await startScriptedProvider()
  let app: ElectronApplication | undefined

  try {
    writeProviderHome(sandbox.hermesHome, provider.url)
    provider.script(marker, [{ text: [reply] }])
    const launched = await launchCoreApp(coreAppEnv(sandbox))
    app = launched.app
    const { page } = launched
    const ws = recordWebSockets(page)
    await page.setViewportSize({ width: 1280, height: 800 }).catch(() => undefined)
    await waitForInteractive(app, page)
    // A fresh install opens the welcome surface over the composer; dismiss it the ordinary way.
    await expect(page.locator('[data-slot="discovery-splash"]')).toBeVisible()
    await page.keyboard.press('Escape')
    await expect(page.locator('[data-slot="discovery-splash"]')).toBeHidden()

    await send(page, `${marker} overlay fixture prompt`, 'Enter', ws)
    await expect(page.getByText(reply).first()).toBeVisible({ timeout: 60_000 })
    expect(provider.completions.filter(c => c.marker === marker && c.step === 0)).toHaveLength(1)
    const session = await currentSessionId(page)
    expect(session).not.toBe('')

    const overlay = page.locator('[data-overlay-surface]')
    const close = overlay.locator('[data-slot="overlay-chrome-end"]').getByRole('button', { name: /^Close/ })
    const shots = test.info()

    for (const [label, slug] of [
      ['Capabilities', 'capabilities'],
      ['Connections', 'connections'],
      ['Library', 'library'],
      ['Routines', 'routines'],
      ['Agents', 'agents']
    ] as const) {
      await openFromRail(page, label)
      await expect(overlay).toBeVisible()
      await expect(close).toBeVisible()
      await page.waitForTimeout(400)
      // The close button never sits on top of the page's own controls.
      const collisions = await close.evaluate(button => {
        const box = button.getBoundingClientRect()
        const surface = button.closest('[data-overlay-surface]')!

        return [...surface.querySelectorAll<HTMLElement>('button, input, [role="button"], [role="tab"], a[href]')]
          .filter(el => el !== button && !button.parentElement!.contains(el) && el.checkVisibility())
          .filter(el => {
            const r = el.getBoundingClientRect()

            return r.width > 0 && r.left < box.right && r.right > box.left && r.top < box.bottom && r.bottom > box.top
          })
          .map(el => el.getAttribute('aria-label') || el.textContent?.trim() || el.tagName)
      })
      expect(collisions).toEqual([])
      await page.screenshot({ path: shots.outputPath(`overlay-${slug}.png`) })
      await close.click()
      await expect(overlay).toHaveCount(0)
      // Closing returns to the same session, still loaded in the main pane.
      expect(await currentSessionId(page)).toBe(session)
      await expect(page.getByText(reply).first()).toBeVisible()
    }

    // Escape closes a page overlay too.
    await openFromRail(page, 'Capabilities')
    await expect(overlay).toBeVisible()
    await page.keyboard.press('Escape')
    await expect(overlay).toHaveCount(0)
    expect(await currentSessionId(page)).toBe(session)
    await expect(page.getByText(reply)).toHaveCount(1)
    await page.screenshot({ path: shots.outputPath('overlay-closed-session.png') })
  } finally {
    await app?.close().catch(() => undefined)
    await provider.close()
  }
})
