/**
 * Deliverables panel, end to end: a real `hermes serve` with the bundled hermes-deliverables plugin enabled, the
 * real Desktop renderer, and only the model scripted.
 *
 * In one turn the scripted model publishes two domains: a metric ("Number of tests" 1240 → 980 → 712, done) and a
 * page being built (two screenshots). The spec pins:
 *   - no toggle before the first deliverable call (the first completion is held), a toggle after;
 *   - the panel groups the widgets under two domains, the metric reads 712 with "−528 · −43%", and the image widget
 *     shows the newest frame (byte-for-byte the second fixture);
 *   - all of it survives a renderer reload (the transcript is the record);
 *   - a second turn adds multi-stat telemetry live.
 *
 * Screenshots go to $DELIVERABLES_SHOTS_DIR when set, else the test's output dir.
 *
 * Prerequisite: `pnpm run build` (dist/).
 */

import * as fs from 'node:fs'
import * as path from 'node:path'
import { crc32, deflateSync } from 'node:zlib'

import type { ElectronApplication, Page } from '@playwright/test'

import type { ScriptedTurn } from '../../../tests-js/scripts/mock-server'

import { type MockBackendFixture, setupMockBackend, waitForAppReady } from './fixtures'
import { expect, test } from './test'

const MAIN_PROMPT = 'Cut unnecessary tests in our build, and build the new settings page on Gimme.'
const MAIN_REPLY = 'Removed 528 redundant tests, and the settings page is built.'
const FPS_PROMPT = 'Now optimize GTA VI runtime on Archie.'
const FPS_REPLY = 'Frame pacing is smooth now: 58 FPS average with 2 hitches.'

// ─── Fixture screenshots (assistant-drawn wireframes, never user media) ──────

type Rgb = readonly [number, number, number]

function png(width: number, height: number, draw: (rect: (x: number, y: number, w: number, h: number, c: Rgb) => void) => void): Buffer {
  const pixels = Buffer.alloc(width * height * 3)

  const rect = (x: number, y: number, w: number, h: number, [r, g, b]: Rgb) => {
    for (let row = Math.max(0, y); row < Math.min(height, y + h); row++) {
      for (let col = Math.max(0, x); col < Math.min(width, x + w); col++) {
        const at = (row * width + col) * 3
        pixels[at] = r
        pixels[at + 1] = g
        pixels[at + 2] = b
      }
    }
  }

  draw(rect)

  const raw = Buffer.alloc((width * 3 + 1) * height)

  for (let row = 0; row < height; row++) {
    pixels.copy(raw, row * (width * 3 + 1) + 1, row * width * 3, (row + 1) * width * 3)
  }

  const chunk = (type: string, data: Buffer) => {
    const length = Buffer.alloc(4)
    length.writeUInt32BE(data.length)
    const body = Buffer.concat([Buffer.from(type, 'ascii'), data])
    const crc = Buffer.alloc(4)
    crc.writeUInt32BE(crc32(body))

    return Buffer.concat([length, body, crc])
  }

  const header = Buffer.alloc(13)
  header.writeUInt32BE(width, 0)
  header.writeUInt32BE(height, 4)
  header.set([8, 2, 0, 0, 0], 8)

  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', header),
    chunk('IDAT', deflateSync(raw)),
    chunk('IEND', Buffer.alloc(0))
  ])
}

const PAPER: Rgb = [246, 244, 239]
const WHITE: Rgb = [255, 255, 255]
const INK: Rgb = [38, 38, 42]
const MUTED: Rgb = [196, 192, 184]
const SOFT: Rgb = [226, 222, 214]
const ACCENT: Rgb = [228, 87, 46]

function pageFrame(withCards: boolean): Buffer {
  return png(960, 600, rect => {
    rect(0, 0, 960, 600, PAPER)
    rect(0, 0, 960, 64, WHITE)
    rect(40, 22, 96, 20, INK)

    for (const x of [560, 664, 768]) {
      rect(x, 26, 72, 12, MUTED)
    }

    rect(864, 18, 56, 28, ACCENT)
    rect(40, 120, 420, 36, INK)
    rect(40, 168, 360, 36, INK)
    rect(40, 228, 400, 12, MUTED)
    rect(40, 250, 340, 12, MUTED)
    rect(40, 292, 148, 44, ACCENT)
    rect(520, 108, 400, 256, SOFT)

    if (withCards) {
      for (const x of [40, 340, 640]) {
        rect(x, 400, 280, 136, WHITE)
        rect(x + 20, 420, 120, 14, INK)
        rect(x + 20, 448, 220, 10, MUTED)
        rect(x + 20, 466, 180, 10, MUTED)
        rect(x + 20, 500, 64, 16, ACCENT)
      }

      rect(0, 560, 960, 40, INK)
    }
  })
}

// ─── Scripted model ──────────────────────────────────────────────────────────

const toolNames = (tools: any[]): string[] => tools.map(tool => tool?.function?.name).filter(Boolean)

/** One deliverable call, direct when the tool is in tools[], else through the deferred-tool bridge. */
function deliverableTurn(tools: any[], args: Record<string, unknown>, paths: string[]): ScriptedTurn {
  const names = toolNames(tools)

  if (names.includes('deliverable')) {
    paths.push('direct')

    return { text: '', toolCalls: [{ name: 'deliverable', args }] }
  }

  if (names.includes('tool_call')) {
    paths.push('tool_call')

    return { text: '', toolCalls: [{ name: 'tool_call', args: { calls: [{ name: 'deliverable', arguments: args }] } }] }
  }

  return { text: `No deliverable tool was offered. Tools: ${names.join(', ')}` }
}

function script(frames: [string, string], paths: string[]) {
  const main = [
    { id: 'tests', domain: 'Pantheon tests', label: 'Number of tests', value: 1240, better: 'lower', target: 600 },
    { id: 'page', domain: 'Gimme', label: 'Settings page', image: frames[0], caption: 'Header and hero' },
    { id: 'tests', domain: 'Pantheon tests', value: 980 },
    { id: 'page', domain: 'Gimme', image: frames[1], caption: 'Cards and footer' },
    { id: 'tests', domain: 'Pantheon tests', value: 712, status: 'done' }
  ]

  const fps = [
    {
      id: 'fps',
      domain: 'Archie · GTA VI',
      label: 'Frame pacing',
      stats: [
        { name: 'Avg FPS', value: 41.2, better: 'higher' },
        { name: '1% low', value: 22.5, better: 'higher' },
        { name: 'Hitches', value: 14, better: 'lower' }
      ]
    },
    {
      id: 'fps',
      domain: 'Archie · GTA VI',
      stats: [
        { name: 'Avg FPS', value: 52.7 },
        { name: '1% low', value: 31.0 },
        { name: 'Hitches', value: 6 }
      ]
    },
    {
      id: 'fps',
      domain: 'Archie · GTA VI',
      stats: [
        { name: 'Avg FPS', value: 58.4 },
        { name: '1% low', value: 44.6 },
        { name: 'Hitches', value: 2 }
      ]
    }
  ]

  return ({ messages, tools }: { messages: any[]; tools: any[] }): ScriptedTurn | null => {
    const lastUser = messages.map(message => message?.role).lastIndexOf('user')
    const prompt = typeof messages[lastUser]?.content === 'string' ? messages[lastUser].content : ''
    const steps = prompt.includes(FPS_PROMPT) ? fps : prompt.includes(MAIN_PROMPT) ? main : null

    if (!steps) {
      return null
    }

    const done = messages.slice(lastUser + 1).filter(message => message?.role === 'tool').length
    const step = steps[done]

    return step ? deliverableTurn(tools, step, paths) : { text: steps === fps ? FPS_REPLY : MAIN_REPLY }
  }
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

async function send(page: Page, text: string) {
  const composer = page.locator('[contenteditable="true"]').first()
  await composer.waitFor({ state: 'visible', timeout: 15_000 })
  await composer.click()
  await composer.type(text, { delay: 5 })
  await page.keyboard.press('Enter')
}

async function resize(app: ElectronApplication, width: number, height: number) {
  await app.evaluate(({ BrowserWindow }, size) => {
    const win = BrowserWindow.getAllWindows()[0]

    if (win) {
      win.unmaximize()
      win.setMinimumSize(Math.min(size.width, 800), Math.min(size.height, 600))
      win.setSize(size.width, size.height, false)
    }
  }, { width, height })
}

/**
 * A PM-managed checkout has no in-tree venv, and the sandbox's HOME hides the install record, so the app would land
 * on first-run setup. Unless HERMES_DESKTOP_PYTHON is set, point it at this checkout's committed interpreter
 * (`~/.hermes/installs/<key>/facts.json`, matched by `inputs/.project-root`).
 */
function useCheckoutPython() {
  if (process.env.HERMES_DESKTOP_PYTHON) {
    return
  }

  const repoRoot = path.resolve(import.meta.dirname, '../../..')
  const installs = path.join(process.env.HOME ?? '', '.hermes', 'installs')

  for (const key of fs.existsSync(installs) ? fs.readdirSync(installs) : []) {
    try {
      const root = fs.readFileSync(path.join(installs, key, 'inputs', '.project-root'), 'utf8').trim()

      if (path.resolve(root) !== repoRoot) {
        continue
      }

      const facts = JSON.parse(fs.readFileSync(path.join(installs, key, 'facts.json'), 'utf8'))
      const python = path.join(facts?.packages?.venv?.environment ?? '', 'bin', 'python')

      if (fs.existsSync(python)) {
        process.env.HERMES_DESKTOP_PYTHON = python

        return
      }
    } catch {
      // Not this checkout's record, or not readable: keep looking.
    }
  }
}

/** A fresh sandbox is a newcomer, so the first-time splash covers the chat; Escape closes it for good. */
async function readyChat(fixture: MockBackendFixture) {
  const splash = fixture.page.locator('[data-slot="discovery-splash"]')

  try {
    await splash.waitFor({ state: 'visible', timeout: 20_000 })
    await splash.focus()
    await fixture.page.keyboard.press('Escape')
    await splash.waitFor({ state: 'detached', timeout: 10_000 })
  } catch {
    // Not shown (already seen): nothing to close.
  }

  await waitForAppReady(fixture, 120_000)
}

const transcriptHas = (page: Page, text: string) =>
  page.waitForFunction(
    needle => (document.querySelector('[data-slot="aui_thread-viewport"]')?.textContent ?? '').includes(needle),
    text,
    { timeout: 90_000 }
  )

// ─── The journey ─────────────────────────────────────────────────────────────

test.describe('deliverables sidebar', () => {
  let fixture: MockBackendFixture | undefined
  const paths: string[] = []

  test.afterAll(async () => {
    await fixture?.cleanup()
  })

  test('live widgets per domain, newest frame, survives reload', async () => {
    const testInfo = test.info()
    test.setTimeout(360_000)

    const fixtures = path.join(testInfo.outputPath('fixtures'))
    fs.mkdirSync(fixtures, { recursive: true })
    const frames: [string, string] = [path.join(fixtures, 'page-1.png'), path.join(fixtures, 'page-2.png')]
    fs.writeFileSync(frames[0], pageFrame(false))
    fs.writeFileSync(frames[1], pageFrame(true))

    const shots = process.env.DELIVERABLES_SHOTS_DIR || testInfo.outputPath('shots')
    fs.mkdirSync(shots, { recursive: true })
    const shoot = (name: string) => fixture!.page.screenshot({ path: path.join(shots, `${name}.png`) })

    useCheckoutPython()
    fixture = await setupMockBackend({
      extraConfig: 'plugins:\n  enabled:\n    - hermes-deliverables\n',
      mockServer: { holdFirstCompletionContaining: MAIN_PROMPT, scriptForRequest: script(frames, paths) }
    })

    const { app, page } = fixture
    await page.emulateMedia({ colorScheme: 'dark' })
    await readyChat(fixture)
    await resize(app, 1280, 820)

    const toggle = page.locator('[data-slot="deliverables-toggle"]')
    const panel = page.locator('[data-slot="deliverables-panel"]')

    // ── Before the first call: the turn is held at the model, no toggle exists. ──
    await send(page, MAIN_PROMPT)
    await fixture.mock.waitForHeldCompletion()
    await transcriptHas(page, MAIN_PROMPT)
    await expect(toggle).toHaveCount(0)
    await expect(panel).toHaveCount(0)
    fixture.mock.releaseHeldStream()

    // ── The first deliverable lands: the toggle appears (mid-turn) and the turn finishes. ──
    await expect(toggle).toBeVisible({ timeout: 60_000 })
    await transcriptHas(page, MAIN_REPLY)
    await testInfo.attach('deliverable-call-path', { body: paths.join(','), contentType: 'text/plain' })
    await shoot('closed-with-button-dark')

    async function assertPanel(phase: string) {
      await toggle.click()
      await expect(panel).toBeVisible()
      await expect(toggle).toHaveCount(0)

      const domains = panel.locator('section[data-domain]')
      await expect(domains).toHaveCount(2)
      await expect(domains.nth(0)).toHaveAttribute('data-domain', 'Pantheon tests')
      await expect(domains.nth(1)).toHaveAttribute('data-domain', 'Gimme')

      const tests = panel.locator('[data-deliverable-id="tests"]')
      await expect(tests.locator('.deliverable-odometer').first()).toHaveAttribute('aria-label', '712')
      await expect(tests.locator('[data-slot="deliverable-change"]')).toHaveText('−528 · −43%')
      await expect(tests).toHaveAttribute('data-status', 'done')

      const pageWidget = panel.locator('[data-deliverable-id="page"]')
      await expect(pageWidget.getByText('Cards and footer')).toBeVisible()
      await expect(pageWidget.locator('button[data-frame="2"]')).toHaveAttribute('aria-current', 'true')

      const frame = pageWidget.locator('img[data-slot="deliverable-frame"]')
      await expect(frame).toBeVisible()
      await expect.poll(() => frame.evaluate((img: HTMLImageElement) => img.complete && img.naturalWidth)).toBe(960)
      const shown = await frame.getAttribute('src')
      expect(shown, `${phase}: newest frame`).toBe(`data:image/png;base64,${fs.readFileSync(frames[1]).toString('base64')}`)
    }

    await assertPanel('live')
    await shoot('open-dark')

    await page.emulateMedia({ colorScheme: 'light' })
    await expect(panel).toBeVisible()
    await shoot('open-light')

    await resize(app, 900, 760)
    await expect(panel).toBeVisible()

    // The panel floats only when the chat surface itself drops under 720px; either way the chat stays usable.
    const surfaceWidth = await page
      .locator('[data-slot="deliverables-layout"]')
      .first()
      .evaluate(node => node.getBoundingClientRect().width)

    expect(await panel.evaluate(node => node.hasAttribute('data-overlay'))).toBe(surfaceWidth < 720)
    await expect(page.locator('[data-slot="composer-root"]').first()).toBeVisible()
    await shoot('narrow-900-open-light')
    await resize(app, 1280, 820)
    await page.emulateMedia({ colorScheme: 'dark' })

    // ── Reload: the transcript is the record, so the panel rebuilds identically (and starts closed). ──
    await page.reload()
    await page.emulateMedia({ colorScheme: 'dark' })
    await readyChat(fixture)
    await transcriptHas(page, MAIN_REPLY)
    await expect(toggle).toBeVisible({ timeout: 30_000 })
    await expect(toggle).not.toHaveAttribute('data-unseen', '')
    await assertPanel('reloaded')

    // ── A second turn adds multi-stat telemetry live, in a third domain, with the panel open. ──
    await send(page, FPS_PROMPT)
    await transcriptHas(page, FPS_REPLY)
    const fps = panel.locator('[data-deliverable-id="fps"]')
    await expect(fps.locator('[data-stat="Avg FPS"] .deliverable-odometer')).toHaveAttribute('aria-label', '58.4')
    await expect(fps.locator('[data-stat="Hitches"] [data-slot="deliverable-change"]')).toHaveText('−12 · −86%')
    await expect(panel.locator('section[data-domain]')).toHaveCount(3)
    await fps.scrollIntoViewIfNeeded()
    await shoot('multi-stat-dark')

    expect(paths.length).toBe(8)
  })
})
