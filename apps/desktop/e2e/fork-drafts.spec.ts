import fs from 'node:fs'
import { expect, test } from '@playwright/test'

import { composer, createCoreSandbox, coreAppEnv, launchCoreApp, waitForInteractive, writeProviderHome } from './core/harness'
import { startScriptedProvider } from './core/provider'

const shots = process.env.FORK_SHOTS || '/home/christopher/.hermes/cache/fork-releases-run/shots'
const draft = 'Crash-proof draft about the weekly release'
const reply = 'Draft delivered after the crash.'

test.setTimeout(300_000)

// Fork contract: an unsent new-chat draft is listed as a session and survives SIGKILL.
test('an unsent new-chat draft survives a hard kill and becomes exactly one session on send', async () => {
  fs.mkdirSync(shots, { recursive: true })
  const sandbox = createCoreSandbox('fork-drafts')
  const provider = await startScriptedProvider()
  provider.scriptPrompt('draft', draft, [{ text: [reply] }])
  writeProviderHome(sandbox.hermesHome, provider.url)
  const env = coreAppEnv(sandbox)
  const draftRows = (page: import('@playwright/test').Page) =>
    page.locator('[data-slot="row-button"]').filter({ hasText: draft })

  let { app, page } = await launchCoreApp(env)
  await waitForInteractive(app, page)
  await page.keyboard.press('Control+n')
  await composer(page).click()
  await page.keyboard.type(draft)
  await expect(draftRows(page)).toHaveCount(1, { timeout: 5_000 })
  await page.screenshot({ path: `${shots}/draft-listed.png` })

  // No graceful shutdown: the renderer gets no unload, the main process no quit.
  app.process().kill('SIGKILL')
  await new Promise(resolve => setTimeout(resolve, 1_500))

  ;({ app, page } = await launchCoreApp(env))
  try {
    await waitForInteractive(app, page)
    await expect(draftRows(page)).toHaveCount(1, { timeout: 15_000 })
    await draftRows(page).first().click()
    await expect(composer(page)).toHaveText(draft, { timeout: 10_000 })
    await page.screenshot({ path: `${shots}/draft-restored-after-kill.png` })

    await composer(page).press('Enter')
    await expect(page.getByText(reply, { exact: true })).toBeVisible({ timeout: 60_000 })
    await expect(composer(page)).toHaveText('')
    const records = await page.evaluate(() => {
      const desktop = window as Window & {
        hermesDesktop?: { forkDrafts?: { snapshot(): { text: string | null }[] | null } }
      }
      return desktop.hermesDesktop?.forkDrafts?.snapshot() ?? []
    })
    expect(records.filter((r: { text: string | null }) => r.text?.includes(draft))).toEqual([])
    // The real session may be titled from this text; the draft row must not remain beside it.
    expect(await draftRows(page).count()).toBeLessThanOrEqual(1)
    await page.screenshot({ path: `${shots}/draft-sent.png` })
  } finally {
    await app.close().catch(() => undefined)
    await provider.close?.()
  }
})
