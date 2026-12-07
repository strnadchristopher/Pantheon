import { existsSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

import { type Browser, chromium, expect, type Locator, type Page, test } from '@playwright/test'
import { createServer, type ViteDevServer } from 'vite'

const desktopRoot = fileURLToPath(new URL('../..', import.meta.url))
let server: ViteDevServer
let browser: Browser
let url: string

test.beforeAll(async () => {
  server = await createServer({
    cacheDir: `${desktopRoot}/node_modules/.cache/composer-transcript`,
    configFile: `${desktopRoot}/vite.config.ts`,
    root: desktopRoot,
    server: { host: '127.0.0.1', port: 0, strictPort: false },
    plugins: [
      {
        name: 'composer-transcript-fixture',
        configureServer(vite) {
          vite.middlewares.use('/composer-transcript-test', async (_request, response, next) => {
            try {
              response.setHeader('Content-Type', 'text/html')
              response.end(
                await vite.transformIndexHtml(
                  '/composer-transcript-test',
                  `<!doctype html>
<html lang="en" data-hermes-desktop-host="browser" style="height:100%">
<head><meta name="viewport" content="width=device-width, initial-scale=1"></head>
<body style="margin:0;height:100%;overflow:hidden"><div id="root" style="height:100%"></div>
<script type="module" src="/src/test/composer-transcript.fixture.tsx"></script></body></html>`
                )
              )
            } catch (error) {
              next(error)
            }
          })
        }
      }
    ]
  })
  await server.listen()
  url = `${server.resolvedUrls!.local[0]}composer-transcript-test`
  const systemChromium = '/usr/bin/chromium'
  const executablePath = process.env.HERMES_E2E_CHROMIUM || (existsSync(systemChromium) ? systemChromium : undefined)
  browser = await chromium.launch({ executablePath })
})

test.afterAll(async () => {
  await browser?.close()
  await server?.close()
})

const editorSelector = '[data-slot="composer-rich-input"]'
const dockSelector = '[data-slot="composer-dock"]'

async function layout(page: Page, pane: Locator) {
  await page.evaluate(
    () => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())))
  )

  return {
    dock: await pane.locator(dockSelector).boundingBox(),
    editor: await pane.locator(editorSelector).boundingBox()
  }
}

for (const [name, width, height] of [
  ['desktop', 1280, 800],
  ['narrow', 390, 660]
] as const) {
  test(`transcript interactions keep the composer in place at ${name} width`, async () => {
    const testInfo = test.info()
    const page = await browser.newPage({ viewport: { width, height }, reducedMotion: 'reduce' })

    try {
      await page.goto(url + (name === 'desktop' ? '?shell=redesign&split' : '?shell=redesign'))
      const pane = page.getByRole('region', { name: 'First pane' })
      const editor = pane.locator(editorSelector)
      const dock = pane.locator(dockSelector)
      const button = pane.getByRole('button', { name: 'Continue' })
      const field = pane.getByRole('textbox', { name: 'Transcript response' })
      const chart = pane.getByLabel('Synthetic chart')
      const transcript = pane.getByText('Synthetic transcript controls')
      await page.getByRole('button', { name: 'Outside chat' }).click()
      await expect(dock).toHaveAttribute('data-compact-composer', /inline|stacked/)

      const compact = await layout(page, pane)
      expect(compact.editor).not.toBeNull()
      await button.click()
      await expect(button).toBeFocused()
      await expect(pane.getByText('Actions: 1')).toBeVisible()
      expect(await layout(page, pane)).toEqual(compact)

      await editor.click()
      await editor.pressSequentially('Synthetic draft')
      await expect(editor).toBeFocused()
      await expect(dock).not.toHaveAttribute('data-compact-composer', /inline|stacked/)
      const writing = await layout(page, pane)
      expect(writing.editor).not.toBeNull()

      await button.click()
      await expect(button).toBeFocused()
      await expect(pane.getByText('Actions: 2')).toBeVisible()
      await transcript.hover()
      await expect(button).toBeFocused()
      expect(await layout(page, pane)).toEqual(writing)

      await page.keyboard.press('Enter')
      await expect(pane.getByText('Actions: 3')).toBeVisible()
      await page.keyboard.press('Tab')
      await expect(field).toBeFocused()
      await page.keyboard.type('Keyboard response')
      await expect(field).toHaveValue('Keyboard response')
      expect(await layout(page, pane)).toEqual(writing)

      await editor.click()
      await field.click()
      await expect(field).toBeFocused()
      await page.keyboard.press('End')
      await page.keyboard.type(' and click')
      await expect(field).toHaveValue('Keyboard response and click')
      expect(await layout(page, pane)).toEqual(writing)

      await editor.click()
      await chart.click()
      await expect(pane.getByText('Chart clicks: 1')).toBeVisible()
      await expect(page.locator('body')).toBeFocused()
      expect(await layout(page, pane)).toEqual(writing)
      await transcript.hover()
      await expect(page.locator('body')).toBeFocused()
      expect(await layout(page, pane)).toEqual(writing)
      await expect(editor).toHaveText('Synthetic draft')
      await page.screenshot({ path: testInfo.outputPath(`composer-transcript-${name}.png`) })

      // A drafted composer keeps its full layout after focus leaves the pane, and a click back
      // into it lands the caret at the end of the draft, wherever the click hit.
      await page.getByRole('button', { name: 'Outside chat' }).click()
      await expect(editor).not.toBeFocused()
      await expect(dock).not.toHaveAttribute('data-compact-composer', /inline|stacked/)
      expect(await layout(page, pane)).toEqual(writing)
      await page.screenshot({ path: testInfo.outputPath(`composer-draft-unfocused-${name}.png`) })
      const editorBox = (await editor.boundingBox())!
      await editor.click({ position: { x: 6, y: editorBox.height / 2 } })
      await expect(editor).toBeFocused()
      await page.keyboard.type(' tail')
      await expect(editor).toHaveText('Synthetic draft tail')

      if (name === 'desktop') {
        const second = page.getByRole('region', { name: 'Second pane' })
        await second.getByText('Second transcript').hover()
        await expect(second.locator(editorSelector)).toBeFocused()
        await expect(dock).not.toHaveAttribute('data-compact-composer', /inline|stacked/)
        await expect(second.locator(dockSelector)).toHaveAttribute('data-compact-composer', /inline|stacked/)
      }
    } finally {
      await page.close()
    }
  })
}
