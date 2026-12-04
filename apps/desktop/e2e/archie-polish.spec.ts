import fs from 'node:fs'
import path from 'node:path'
import { _electron, expect, test, type Page } from '@playwright/test'
import { coreAppEnv, createCoreSandbox, waitForInteractive, writeProviderHome } from './core/harness'
import { resolveElectronBinary } from './electron-binary'
import { startScriptedProvider } from './core/provider'

const shots = '/home/christopher/.hermes/cache/polish-shots'
const phase = process.env.POLISH_PHASE || 'after'
async function expectSessionTileHeaders(page: Page) {
  const surfaces = page.locator('[data-chat-surface]')
  await expect(surfaces).toHaveCount(3, { timeout: 30_000 })
  for (const surface of await surfaces.all()) {
    const zone = surface.locator('xpath=ancestor::*[@data-tree-group][1]')
    const header = zone.locator(':scope > [data-panel-header] [data-session-tile-header]')
    const title = header.getByRole('button').filter({ has: page.locator('[data-slot="session-tile-title"]') })
    await expect(title).toHaveText(/\S/)
    await expect(header.getByRole('button', { name: 'Close', exact: true })).toHaveCount(1)
    await expect(zone.locator(':scope > [data-panel-header]').getByRole('button')).toHaveCount(2)
    await expect(zone.locator(':scope > [data-slot="portal-simple-panel-toggle"]')).toHaveCount(0)
  }
}

test.setTimeout(240_000)
test('Archie portal tiling and glass in both orientations', async () => {
  const sandbox = createCoreSandbox('archie-polish')
  const provider = await startScriptedProvider()
  provider.scriptPrompt('glass', 'A fixture conversation about glass surfaces.', [
    { text: ['The glass surface uses the wallpaper palette. Layouts keep every conversation visible.'] }
  ])
  const titlePrompt = 'Check the tiled session header.'
  const titleReply = 'The session is ready for a long title.'
  const longTitle =
    'Workstation walkthrough with Windows window controls, wide workspaces, and weekly release readiness'
  provider.scriptPrompt('tile-header', titlePrompt, [{ text: [titleReply] }])
  writeProviderHome(sandbox.hermesHome, provider.url)
  const paletteFile = path.join(sandbox.home, '.local/share/wal-glass/palette.json')
  fs.mkdirSync(path.dirname(paletteFile), { recursive: true })
  fs.writeFileSync(
    paletteFile,
    JSON.stringify({
      background: '#181515',
      surface: '#292525',
      foreground: '#f5f6f8',
      accent: '#a8a8a8',
      selection_text: '#06090a',
      selection_contrast: 8,
      worst_case_body_contrast: 14
    })
  )
  const contribution = path.join(sandbox.hermesHome, 'desktop-plugins/polish-contribution')
  fs.mkdirSync(contribution, { recursive: true })
  fs.writeFileSync(
    path.join(contribution, 'plugin.js'),
    `import { jsx } from 'react/jsx-runtime'; export default { id: 'polish-contribution', name: 'Fixture action', register(ctx) { ctx.register({ id: 'action', area: 'composer.actions', render: () => jsx('button', { 'aria-label': 'Fixture action', style: { width: 24, height: 24, flexShrink: 0 }, children: '✦' }) }) } }`
  )
  fs.writeFileSync(
    path.join(sandbox.hermesHome, 'ui-preferences.json'),
    JSON.stringify({
      version: 1,
      generation: 'polish-fixture',
      revision: 1,
      values: {
        'hermes-desktop-theme-v2': 'archie',
        'hermes-desktop-mode-v1': 'dark',
        'hermes.desktop.portalArtwork.v1': 'none'
      }
    })
  )
  fs.mkdirSync(shots, { recursive: true })
  const packaged = process.env.HERMES_E2E_PACKAGED_DIR
  const app = await _electron.launch({
    executablePath: packaged
      ? path.join(packaged, 'Hermes')
      : resolveElectronBinary([path.resolve('.'), path.resolve('../..')]),
    args: [
      ...(packaged ? [] : [process.env.POLISH_APP || path.resolve('.')]),
      '--disable-gpu',
      '--no-sandbox',
      '--ozone-platform=x11'
    ],
    env: coreAppEnv(sandbox)
  })
  try {
    const page = await app.firstWindow()
    await waitForInteractive(app, page, 90_000)
    await page.evaluate(() => {
      location.hash = '/settings?tab=config:appearance&page=theme'
    })
    await page.locator('button').filter({ hasText: 'Archie' }).first().click()
    await expect(page.locator('html')).toHaveAttribute('data-archie-glass')
    await page.getByRole('button', { name: 'Chats', exact: true }).first().click()
    await expect(page.locator('html')).toHaveAttribute('data-shell', 'portal')
    await page.keyboard.press('Control+n')
    await expect(page.locator('[data-slot="composer-rich-input"]').first()).toBeVisible()
    await page.locator('[data-slot="composer-rich-input"]').first().fill('A fixture conversation about glass surfaces.')
    await page.keyboard.press('Enter')
    await page.keyboard.press('Control+Alt+Enter')
    await expect(page.locator('[data-chat-surface]')).toHaveCount(3, { timeout: 30_000 })
    if (phase === 'after') {
      const tileHeaders = page.locator('[data-session-tile-header]')
      await expectSessionTileHeaders(page)
      const zone = page.locator('[data-tree-group]').filter({ has: tileHeaders }).last()
      const composer = zone.locator('[data-slot="composer-rich-input"]:visible')
      await composer.fill(titlePrompt)
      await composer.press('Enter')
      await expect(zone.getByText(titleReply, { exact: true })).toBeVisible()
      await composer.fill(`/title ${longTitle}`)
      await composer.press('Enter')
      await expect(page.locator('[data-slot="session-tile-title"]').getByText(longTitle, { exact: true })).toBeVisible()
      await expectSessionTileHeaders(page)
    }
    const win = await app.browserWindow(page)
    if (phase === 'after') await expect(page.getByRole('group', { name: 'Session layout', exact: true })).toBeVisible()
    for (const [label, width, height] of [
      ['landscape', 1920, 1080],
      ['portrait', 1080, 1920]
    ] as const) {
      await win.evaluate((w, size) => w.setSize(size.width, size.height), { width, height })
      await expect.poll(() => page.evaluate(() => innerWidth)).toBe(width)
      await page
        .waitForFunction(
          () =>
            [...document.querySelectorAll('[data-chat-surface]')].every(
              e => e.getBoundingClientRect().right <= innerWidth + 1
            ),
          undefined,
          { timeout: 3000 }
        )
        .catch(() => undefined)
      const styles = await page.evaluate(() => ({
        body: getComputedStyle(document.body).backgroundColor,
        delegating: getComputedStyle(document.documentElement).getPropertyValue('--portal-status-delegating').trim(),
        rail: document.querySelector('.portal-rail')!.getBoundingClientRect().width,
        composers: [...document.querySelectorAll('[data-slot="composer-surface"]')].map(e => ({
          background: getComputedStyle(e).backgroundColor,
          image: getComputedStyle(e).backgroundImage,
          border: getComputedStyle(e).borderTopWidth,
          shadow: getComputedStyle(e).boxShadow
        })),
        micOffsets: [...document.querySelectorAll('[data-slot="composer-surface"]')].map(e => {
          const mic = e.querySelector('.codicon-mic')?.closest('button'),
            plus = e.querySelector('[data-slot="composer-leading-actions"] button')
          return mic && plus
            ? mic.getBoundingClientRect().y +
                mic.getBoundingClientRect().height / 2 -
                plus.getBoundingClientRect().y -
                plus.getBoundingClientRect().height / 2
            : null
        }),
        sidebar: document.querySelector('.portal-sidebar')?.getBoundingClientRect().width
      }))
      fs.writeFileSync(`${shots}/${phase}-${label}-styles.json`, JSON.stringify(styles, null, 2))
      if (phase === 'after') {
        expect(styles.body).toMatch(/0\.82\)/)
        expect(styles.delegating).toBe('#a8a8a8')
        expect(styles.rail).toBe(48)
        expect(styles.composers.every(s => s.image === 'none' && s.border === '1px' && s.shadow === 'none')).toBe(true)
        expect(styles.micOffsets.every(offset => offset === null || Math.abs(offset) < 2)).toBe(true)
        expect(styles.sidebar).toBeGreaterThanOrEqual(237)
        const title = page.locator('[data-slot="session-tile-title"]').filter({ hasText: longTitle })
        await expect
          .poll(() =>
            title.evaluate(element => {
              const style = getComputedStyle(element)
              return (
                style.textOverflow === 'clip' &&
                (element.scrollWidth <= element.clientWidth + 1 || style.maskImage.includes('linear-gradient'))
              )
            })
          )
          .toBe(true)
      }
      await page.waitForFunction(() =>
        [...document.querySelectorAll('[data-tree-group]')].every(e =>
          e.getAnimations().every(a => a.playState !== 'running')
        )
      )
      await page.screenshot({ path: `${shots}/${phase}-${label}.png` })
      if (phase === 'after') {
        for (const layout of ['grid', 'master', 'dwindle', 'columns']) {
          await page.getByRole('button', { name: `Layout: ${layout}`, exact: true }).click()
          await expect
            .poll(() =>
              page.evaluate(() => {
                const side = document.querySelector('.portal-sidebar')!.getBoundingClientRect()
                return [...document.querySelectorAll('[data-chat-surface]')].every(e => {
                  const r = e.getBoundingClientRect()
                  return r.width === 0 || (r.width >= 319 && r.left >= side.right - 1 && r.right <= innerWidth + 1)
                })
              })
            )
            .toBe(true)
          await page.waitForFunction(() =>
            [...document.querySelectorAll('[data-tree-group]')].every(e =>
              e.getAnimations().every(a => a.playState !== 'running')
            )
          )
          if (layout === 'columns') await expectSessionTileHeaders(page)
          await page.screenshot({ path: `${shots}/after-${label}-${layout}.png` })
        }
        await page.getByRole('button', { name: 'Flip layout', exact: true }).click()
        await page.waitForFunction(() =>
          [...document.querySelectorAll('[data-tree-group]')].every(e =>
            e.getAnimations().every(a => a.playState !== 'running')
          )
        )
        await page.screenshot({ path: `${shots}/after-${label}-flipped.png` })
        await page.getByRole('button', { name: 'Flip layout', exact: true }).click()
        await page.getByRole('button', { name: 'Fullscreen tile', exact: true }).click()
        await page.waitForFunction(() =>
          [...document.querySelectorAll('[data-tree-group]')].every(e =>
            e.getAnimations().every(a => a.playState !== 'running')
          )
        )
        await page.screenshot({ path: `${shots}/after-${label}-fullscreen.png` })
        await page.getByRole('button', { name: 'Fullscreen tile', exact: true }).click()
        await page.getByRole('button', { name: 'Layout: grid', exact: true }).click()
      }
    }
    if (phase === 'after') {
      const side = page.locator('.portal-sidebar')
      const width = await side.evaluate(e => e.getBoundingClientRect().width)
      const sash = page.getByRole('separator').filter({ visible: true }).first()
      const box = await sash.boundingBox()
      if (!box) throw new Error('Sidebar sash missing')
      await page.mouse.move(box.x + box.width / 2, box.y + 150)
      await page.mouse.down()
      await page.mouse.move(box.x + box.width / 2 + 40, box.y + 150, { steps: 5 })
      await page.mouse.up()
      await expect.poll(() => side.evaluate(e => e.getBoundingClientRect().width)).toBeGreaterThan(width + 20)
      await page.getByRole('button', { name: 'Workspaces and tiling settings', exact: true }).click()
      await page.getByRole('menuitem', { name: 'Save workspace', exact: true }).click()
      await page.keyboard.press('Control+Alt+o')
      await expect(page.getByRole('dialog')).toBeVisible()
      await page.screenshot({ path: `${shots}/after-workspaces.png` })
      await page.keyboard.press('Escape')
    }
    if (phase === 'after' || process.env.POLISH_REPRO === '1') {
      const surfaces = page.locator('[data-chat-surface]')
      const before = await surfaces.count()
      await page.getByRole('button', { name: 'New chat', exact: true }).click()
      await expect(surfaces).toHaveCount(before + 1, { timeout: 15_000 })
      await expect(page.locator('[data-slot="composer-rich-input"]:focus')).toHaveCount(1)
      await page.keyboard.press('Control+n')
      await expect(surfaces).toHaveCount(before + 2, { timeout: 15_000 })
      await expect(page.locator('[data-slot="composer-rich-input"]:focus')).toHaveCount(1)
      await page.keyboard.press('Control+k')
      await page.locator('[cmdk-input]').fill('New chat')
      await page.keyboard.press('Enter')
      await expect(surfaces).toHaveCount(before + 3, { timeout: 15_000 })
      await expect(page.locator('[data-slot="composer-rich-input"]:focus')).toHaveCount(1)
      await page.screenshot({ path: `${shots}/after-new-chat-entrypoints-portrait.png` })
    }
  } finally {
    await app.close()
    await provider.close()
    sandbox.cleanup()
  }
})
