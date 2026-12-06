import { fileURLToPath } from 'node:url'

import { type Browser, chromium, expect, type Page, test } from '@playwright/test'
import { createServer, type ViteDevServer } from 'vite'

const desktopRoot = fileURLToPath(new URL('../..', import.meta.url))
let server: ViteDevServer
let browser: Browser
let url: string

test.beforeAll(async () => {
  server = await createServer({
    cacheDir: `${desktopRoot}/node_modules/.cache/webapp-scaled-chat`,
    configFile: `${desktopRoot}/vite.config.ts`,
    root: desktopRoot,
    server: { host: '127.0.0.1', port: 0, strictPort: false },
    plugins: [
      {
        name: 'webapp-scaled-chat-fixture',
        configureServer(vite) {
          vite.middlewares.use('/webapp-scaled-chat-test', async (_request, response, next) => {
            try {
              response.setHeader('Content-Type', 'text/html')
              response.end(
                await vite.transformIndexHtml(
                  '/webapp-scaled-chat-test',
                  `<!doctype html>
<html lang="en" data-hermes-desktop-host="browser" style="height:100%">
<head><meta name="viewport" content="width=device-width, initial-scale=1"></head>
<body style="margin:0;height:100%;overflow:hidden"><div id="root" style="height:100%"></div>
<script type="module" src="/src/test/webapp-scaled-chat.fixture.tsx"></script></body></html>`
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
  url = `${server.resolvedUrls!.local[0]}webapp-scaled-chat-test`
  browser = await chromium.launch({ executablePath: process.env.HERMES_E2E_CHROMIUM || undefined })
})

test.afterAll(async () => {
  await browser?.close()
  await server?.close()
})

async function setScale(page: Page, percent: number) {
  await page.evaluate(async value => {
    ;(window as unknown as { setTestZoom: (percent: number) => void }).setTestZoom(value)
    await new Promise<void>(resolve => {
      requestAnimationFrame(() => requestAnimationFrame(() => resolve()))
    })
  }, percent)
}

test('the prompt scrolls with its reply and the jump button clears the dock across UI scales', async () => {
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, reducedMotion: 'reduce' })

  try {
    await page.goto(url)
    const jump = page.getByRole('button', { name: 'Scroll to bottom' })
    await expect(jump).toBeVisible()

    for (const percent of [100, 125, 150, 80, 200]) {
      const scale = percent / 100
      await setScale(page, percent)

      await page.evaluate(async () => {
        const viewport = document.querySelector<HTMLElement>('[data-slot="aui_thread-viewport"]')!
        viewport.scrollTop = 900
        viewport.dispatchEvent(new Event('scroll'))
        await new Promise<void>(resolve => {
          requestAnimationFrame(() => requestAnimationFrame(() => resolve()))
        })
      })

      const viewport = page.locator('[data-slot="aui_thread-viewport"]')
      const prompt = viewport.getByText('Synthetic user prompt for scaled chat verification.', { exact: true })
      await expect(prompt).toHaveCount(1)
      await expect(prompt).not.toBeInViewport()

      const metrics = await page.evaluate(() => {
        const dock = document.querySelector<HTMLElement>('[data-slot="composer-dock"]')!
        const jumpButton = document.querySelector<HTMLElement>('.thread-jump-button')!

        return { jumpGap: Math.abs(dock.getBoundingClientRect().top - jumpButton.getBoundingClientRect().bottom) }
      })

      await viewport.evaluate(el => {
        el.scrollTop = 0
      })
      await expect(prompt).toBeInViewport()
      expect(metrics.jumpGap).toBeLessThanOrEqual(12 * scale)
    }
  } finally {
    await page.close()
  }
})
