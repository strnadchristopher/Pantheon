import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import fs from 'node:fs'
import { createServer } from 'node:http'
import path from 'node:path'
import { once } from 'node:events'
import type { AddressInfo } from 'node:net'
import { createRequire } from 'node:module'
import type { ElectronApplication, Locator, Page } from '../../apps/desktop/node_modules/@playwright/test'

import {
  coreAppEnv, createCoreSandbox, currentSessionId, DESKTOP_ROOT, recordWebSockets,
  routePrimaryWebSocket, send, startTcpProxy, waitForInteractive, writeProviderHome
} from '../../apps/desktop/e2e/core/harness'
import { gate, startScriptedProvider } from '../../apps/desktop/e2e/core/provider'
import { CLASSIC_SHELL, seedUiPreferences } from '../../apps/desktop/e2e/ui-preferences-seed'
import { resolveElectronBinary } from '../../apps/desktop/e2e/electron-binary'
import { capture, contract, focusedScene, focusedSceneCaptured, region } from './measure'

const { _electron, expect, test } = createRequire(path.join(DESKTOP_ROOT, 'package.json'))(
  '@playwright/test'
) as typeof import('../../apps/desktop/node_modules/@playwright/test')

function journey(scenes: string[], title: string, run: () => Promise<void>) {
  if (focusedScene && !scenes.includes(focusedScene)) return
  test(title, async () => {
    try {
      await run()
      assert(!focusedScene, `journey did not capture ${focusedScene}`)
    } catch (error) {
      if (error !== focusedSceneCaptured) throw error
    }
  })
}

const HERE = path.dirname(process.env.PARITY_CONTRACT!)
const content = JSON.parse(fs.readFileSync(process.env.PARITY_CONTENT!, 'utf8')) as {
  randomSeed: number; prompt: string; partial: string; tail: string; code: string; draft: string; error: string; errorDetail: string; palette: object
}

type Options = { theme?: string; mode?: string; classic?: boolean; plugin?: boolean; bootError?: boolean; subscriptions?: boolean; feed?: string }
interface Reference {
  app: ElectronApplication
  page: Page
  provider: Awaited<ReturnType<typeof startScriptedProvider>>
  ws: ReturnType<typeof recordWebSockets>
}

const slot = (page: Page, name: string) => page.locator(`[data-slot="${name}"]:visible`)
const chat = (page: Page) => page.locator('[data-chat-surface]:visible')
const dock = (page: Page) => slot(page, 'composer-dock').first()
const editor = (page: Page) => slot(page, 'composer-rich-input').first()
const rail = (page: Page) => page.locator('.portal-rail:visible')
const sidebar = (page: Page) => page.locator('.portal-sidebar:visible')
const overlay = (page: Page) => page.locator('[data-overlay-surface]:visible')
const close = (page: Page) => overlay(page).locator('[data-slot="overlay-chrome-end"]').getByRole('button', { name: /^Close/ })
const reply = (page: Page, text = content.tail) => page.getByText(text, { exact: true }).filter({ visible: true })
const stop = (page: Page) => dock(page).getByRole('button', { name: 'Stop', exact: true })
const splash = (page: Page) => slot(page, 'discovery-splash')
const basic = (page: Page) => ({ rail: region(rail(page)), chat: region(chat(page)), composer: region(dock(page)) })
const thread = (page: Page) => ({ ...basic(page), reply: region(reply(page), { text: true }) })
const pageRegions = (page: Page) => ({ page: region(overlay(page)), close: region(close(page), { ax: true }) })

async function resize(app: ElectronApplication, page: Page, key = 'wide') {
  const [width, height] = contract.viewports[key]
  const win = await app.browserWindow(page)
  await win.evaluate((window, size) => window.setContentSize(size.width, size.height), { width, height })
  await expect.poll(() => page.evaluate(() => [innerWidth, innerHeight])).toEqual([width, height])
}

function installPlugin(home: string, id: string, file: string) {
  const target = path.join(home, 'desktop-plugins', id)
  fs.mkdirSync(target, { recursive: true })
  fs.copyFileSync(file, path.join(target, 'plugin.js'))
}

async function withReference(options: Options, body: (reference: Reference) => Promise<void>) {
  const sandbox = createCoreSandbox('gpui-parity')
  let provider: Reference['provider'] | undefined
  let app: ElectronApplication | undefined
  try {
    provider = await startScriptedProvider(options.subscriptions
      ? ['mock-model', 'second-model'].map(id => ({ id, object: 'model', created: 0, owned_by: 'bonsai' }))
      : undefined)
    // This is an already configured provider in an empty sandbox. The
    // discovery welcome is independent of the first-run provider guide.
    const startupConfig = 'onboarding:\n  run: false\n'
    const subscriptionsConfig = options.subscriptions ? `fork_subscriptions:
  enabled: true
  accounts:
    antigravity-cli: {}
  switchboard:
    base_url: ${provider.url}/v1
    engines: [bonsai]
` : ''
    writeProviderHome(sandbox.hermesHome, provider.url, startupConfig + subscriptionsConfig)
    if (options.subscriptions) {
      const usage = { command: { data: { groups: [{
        label: 'Gemini Models', buckets: [
          { window: 'weekly', remaining_fraction: 0.37 },
          { window: '5h', remaining_fraction: 0.82 }
        ]
      }] } } }
      fs.writeFileSync(path.join(sandbox.bin, 'agy'),
        `#!/bin/sh\nprintf '%s\\n' '${JSON.stringify(usage)}'\n`, { mode: 0o700 })
    }
    seedUiPreferences(sandbox.hermesHome, {
      'hermes-desktop-theme-v2': options.theme ?? 'portal',
      'hermes-desktop-mode-v1': options.mode ?? 'dark',
      'hermes.desktop.portalArtwork.v1': 'none',
      ...(options.classic ? CLASSIC_SHELL : {})
    })
    if (options.theme === 'archie') {
      const dir = path.join(sandbox.home, '.local/share/wal-glass')
      fs.mkdirSync(dir, { recursive: true })
      fs.writeFileSync(path.join(dir, 'palette.json'), JSON.stringify(content.palette))
    }
    if (options.plugin) {
      installPlugin(sandbox.hermesHome, 'parity-block', path.join(HERE, 'plugin.js'))
      installPlugin(sandbox.hermesHome, 'contract-probe',
        path.join(DESKTOP_ROOT, 'src/contrib/__fixtures__/contract-probe/plugin.js'))
    }
    app = await _electron.launch({
      executablePath: resolveElectronBinary([DESKTOP_ROOT, path.join(DESKTOP_ROOT, '../..')]),
      args: [
        DESKTOP_ROOT, '--disable-gpu', '--ozone-platform=x11', '--force-device-scale-factor=1',
        '--force-prefers-reduced-motion', '--lang=en-US',
        // Seed V8 before the first renderer document. Reloading after firstWindow
        // starts another setup decision against the already booting gateway.
        `--js-flags=--random-seed=${content.randomSeed}`,
        '--proxy-server=http://127.0.0.1:1'
      ],
      cwd: DESKTOP_ROOT,
      env: coreAppEnv(sandbox, {
        XDG_CACHE_HOME: path.join(sandbox.home, '.cache'),
        XDG_CONFIG_HOME: path.join(sandbox.home, '.config'),
        XDG_DATA_HOME: path.join(sandbox.home, '.local/share'),
        HERMES_RUNTIME_DIR: path.join(sandbox.root, 'runtime'),
        HERMES_FORK_UPDATE_FEED: options.feed ?? `${provider.url}/synthetic-feed`,
        ...(options.bootError ? { HERMES_DESKTOP_BOOT_FAKE_ERROR: `${content.error}\n${content.errorDetail}` } : {})
      })
    })
    const page = await app.firstWindow()
    const ws = recordWebSockets(page)
    await page.emulateMedia({ reducedMotion: 'reduce' })
    await resize(app, page)
    await body({ app, page, provider, ws })
  } finally {
    try {
      await app?.close()
    } finally {
      try {
        await provider?.close()
      } finally {
        sandbox.cleanup()
      }
    }
  }
}

function startupSettled(page: Page) {
  return page.evaluate(() =>
    // Set by completeDesktopOnboarding after the runtime readiness check.
    // userData is fresh, so there is no verdict carried over from a prior run.
    localStorage.getItem('hermes-desktop-onboarded-v1') === '1' &&
    !document.querySelector('.onboarding-card'))
}

async function waitForStartup({ app, page }: Reference) {
  await waitForInteractive(app, page, 110_000)
  await expect.poll(() => startupSettled(page), { timeout: 75_000 }).toBe(true)
}

async function ready(ref: Reference, welcome = false) {
  await waitForStartup(ref)
  const { page } = ref
  if (welcome) {
    await expect(splash(page)).toBeVisible()
  }
  if (await splash(page).isVisible()) {
    await page.keyboard.press('Escape')
    await expect(splash(page)).toHaveCount(0)
  }
}

async function paintsOnTop(locator: Locator) {
  return locator.evaluate(node => {
    const rect = node.getBoundingClientRect()
    return node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2))
  })
}

const markdown = () => `${content.partial}\n\n${content.tail}\n\n\`\`\`sh\n${content.code}\n\`\`\``

async function submit(ref: Reference, text = markdown()) {
  ref.provider.script('U1-parity', [{ text: [text] }])
  await send(ref.page, content.prompt, 'Enter', ref.ws)
  await expect(reply(ref.page)).toBeVisible({ timeout: 60_000 })
  await expect(stop(ref.page)).toHaveCount(0)
  await expect.poll(() => ref.provider.completions.filter(x => x.marker === 'U1-parity' && x.finished).length).toBe(1)
}

function draftRegions(page: Page) {
  return { chat: region(chat(page)), composer: region(dock(page)), draft: region(editor(page), { ax: true, text: true }) }
}

async function draft(page: Page) {
  await editor(page).click()
  await editor(page).fill(content.draft)
  await expect.poll(() => editor(page).innerText()).toBe(content.draft)
}

async function parkPointer(page: Page) {
  await page.mouse.move(0, 0)
}

if (!focusedScene) {
  test('Portal rail shares a 56px column with its window mark', async () => {
    await withReference({}, async ref => {
      await ready(ref)
      const nav = slot(ref.page, 'global-nav')
      const railBox = await nav.boundingBox()
      assert(railBox)
      expect(railBox.width).toBe(56)

      const mark = nav.locator('[data-slot="pantheon-window-mark"]')
      const markBox = await mark.boundingBox()
      assert(markBox)
      const workspace = await slot(ref.page, 'layout-cover').boundingBox()
      assert(workspace)
      if (process.platform === 'darwin') {
        expect(railBox.y).toBe(60)
        expect(workspace.y).toBe(66)
        const window = await ref.app.browserWindow(ref.page)
        const lights = await window.evaluate(win => win.getWindowButtonPosition())
        assert(lights)
        expect(lights.y + 7).toBe(railBox.y / 2)
        expect(markBox.y).toBeGreaterThan(lights.y + 14)
      } else {
        expect(railBox.y).toBe(0)
        expect(workspace.y).toBe(6)
        expect(markBox.y).toBe(14)
      }
      await expect(ref.page.locator('.portal-sidebar-brand-caption')).toHaveText("// A Fork of Nous Research's Hermes")
      const markCenter = markBox.x + markBox.width / 2
      expect(Math.abs(markCenter - (railBox.x + railBox.width / 2))).toBeLessThanOrEqual(1)

      const buttons = await nav.locator('.portal-chrome-button:visible').all()
      expect(buttons.length).toBeGreaterThan(0)
      for (const button of buttons) {
        const box = await button.boundingBox()
        assert(box)
        expect(Math.abs(markCenter - (box.x + box.width / 2))).toBeLessThanOrEqual(1)
      }
    })
  })
}

journey(['welcome'], 'first-time welcome on a settled renderer', async () => {
  await withReference({}, async ref => {
    const { page } = ref
    await waitForStartup(ref)
    const welcome = page.locator('[data-slot="discovery-splash"][data-splash="first-time"][data-step="places"]')
    await expect(welcome).toBeVisible()
    const heading = welcome.getByRole('heading', { name: 'Welcome to Hermes', exact: true })
    await expect(heading).toBeVisible()
    const exposed = async () => await startupSettled(page) && await paintsOnTop(heading)
    await expect.poll(exposed).toBe(true)
    await capture(page, 'welcome', { welcome: region(welcome) }, { welcomeVisible: true }, exposed)
  })
})

journey(['empty'], 'empty chat after dismissing the first-time welcome', async () => {
  await withReference({}, async ref => {
    const { page } = ref
    await ready(ref, true)
    const compact = page.locator('[data-slot="composer-dock"][data-compact-composer]:visible')
    const messages = page.locator('[data-role="user"], [data-role="assistant"]')
    await expect(compact).toHaveCount(1)
    await expect(messages).toHaveCount(0)
    const exposed = async () => await startupSettled(page) && await splash(page).count() === 0 &&
      await messages.count() === 0 && await paintsOnTop(editor(page))
    await expect.poll(exposed).toBe(true)
    await capture(page, 'empty', basic(page), { noMessages: true, compactComposer: true }, exposed)
  })
})

journey(['stream', 'complete'], 'streaming and settled chat', async () => {
  await withReference({}, async ref => {
    const { page, provider, ws } = ref
    await ready(ref, true)
    const release = gate()
    provider.script('U1-parity', [{ text: [content.partial, markdown().slice(content.partial.length)], holdAfterFirstChunk: release }])
    try {
      await send(page, content.prompt, 'Enter', ws)
      await expect(reply(page, content.partial)).toBeVisible({ timeout: 60_000 })
      await expect(reply(page)).toHaveCount(0)
      await expect(stop(page)).toBeVisible()
      await parkPointer(page)
      await capture(page, 'stream', {
        chat: region(chat(page)), composer: region(dock(page)),
        reply: region(reply(page, content.partial), { text: true }), stop: region(stop(page), { ax: true })
      }, { partial: true, tailAbsent: true, stopAccessible: true })
    } finally {
      release.open()
    }
    await expect(reply(page)).toHaveCount(1)
    await expect(stop(page)).toHaveCount(0)
    await capture(page, 'complete', {
      chat: region(chat(page)), composer: region(dock(page)), reply: region(reply(page), { text: true }),
      code: region(page.locator('pre code').filter({ hasText: content.code }), { text: true })
    }, { singleReply: true, stopGone: true })
  })
})

journey(['draft-focused', 'draft-blurred', 'draft-refocused', 'palette'], 'draft geometry, pointer refocus, keyboard palette', async () => {
  await withReference({}, async ref => {
    const { page } = ref
    await ready(ref)
    await submit(ref)
    await draft(page)
    const editable = editor(page)
    await expect(editable).toBeFocused()
    await expect(dock(page)).not.toHaveAttribute('data-compact-composer', /.+/)
    await parkPointer(page)
    await capture(page, 'draft-focused', draftRegions(page), { editorFocused: true, expandedDraft: true })
    const startingGeometry = await dock(page).boundingBox()
    await reply(page).click()
    await expect(editable).not.toBeFocused()
    await expect.poll(() => dock(page).boundingBox()).toEqual(startingGeometry)
    await expect.poll(() => editable.innerText()).toBe(content.draft)
    await parkPointer(page)
    await capture(page, 'draft-blurred', draftRegions(page), {
      editorBlurred: true, geometryHeld: true, draftPreserved: true
    })
    await editable.click({ position: { x: 4, y: 8 } })
    await expect(editable).toBeFocused()
    await page.keyboard.type(' tail')
    await expect.poll(() => editable.innerText()).toBe(content.draft + ' tail')
    await parkPointer(page)
    await capture(page, 'draft-refocused', draftRegions(page), { editorFocused: true, typedAtEnd: true })
    await page.keyboard.press('Control+k')
    const input = page.locator('[cmdk-input]:visible')
    await expect(input).toBeFocused()
    const dialog = page.getByRole('dialog').filter({ has: input })
    await expect(dialog.locator('[cmdk-item]').first()).toBeVisible()
    const inventory = await dialog.locator('[cmdk-group]').evaluateAll(groups => groups.map(group => [
      group.querySelector('[cmdk-group-heading]')?.textContent ?? '',
      [...group.querySelectorAll('[cmdk-item]')].map(item => item.querySelector('.truncate')?.textContent?.trim() ?? '')
    ]))
    fs.writeFileSync(path.join(process.env.PARITY_PRIVATE!, 'palette-inventory.json'), JSON.stringify(inventory) + '\n')
    await capture(page, 'palette', {
      palette: region(dialog), paletteInput: region(input, { ax: true })
    }, { keyboardOpened: true, inputFocused: true })
    await page.keyboard.press('Escape')
    await expect(dialog).toHaveCount(0)
  })
})

async function assertCloseClear(page: Page) {
  await expect(close(page)).toBeVisible()
  const collisions = await close(page).evaluate(button => {
    const box = button.getBoundingClientRect()
    return [...button.closest('[data-overlay-surface]')!.querySelectorAll('button, input, [role="button"], [role="tab"], a[href]')]
      .filter(node => node !== button && !button.parentElement!.contains(node) && node.checkVisibility())
      .filter(node => {
        const rect = node.getBoundingClientRect()
        return rect.width > 0 && rect.height > 0 && rect.left < box.right && rect.right > box.left &&
          rect.top < box.bottom && rect.bottom > box.top
      }).length
  })
  assert.equal(collisions, 0, 'page close overlaps another control')
}

const pages = [
  ['Capabilities', 'capabilities'], ['Connections', 'connections'], ['Library', 'library'],
  ['Routines', 'routines'], ['Agents', 'agents']
] as const

for (const [label, id] of pages) {
  journey([`overlay-${id}`, ...(id === 'capabilities' ? ['overlay-return'] : [])], `rail overlay: ${label}`, async () => {
    await withReference({}, async ref => {
      const { page } = ref
      await ready(ref)
      await submit(ref)
      const session = await currentSessionId(page)
      assert(session && !pages.some(([, slug]) => slug === session))
      const before = await chat(page).elementHandle()
      assert(before)
      await slot(page, 'global-nav').getByRole('button', { name: label, exact: true }).first().click()
      await expect(overlay(page)).toBeVisible()
      await expect(overlay(page).getByRole('heading').first()).toBeVisible()
      await expect(overlay(page).locator('[aria-busy="true"][aria-label="Loading"]:visible')).toHaveCount(0)
      await assertCloseClear(page)
      assert(await before.evaluate(node => node.isConnected), 'page unmounted the underlying chat')
      await parkPointer(page)
      await capture(page, `overlay-${id}`, pageRegions(page), { sameChat: true, closeClear: true })
      if (id === 'capabilities') {
        await page.keyboard.press('Escape')
      } else {
        await close(page).click()
      }
      await expect(overlay(page)).toHaveCount(0)
      assert.equal(await currentSessionId(page), session)
      await expect(reply(page)).toHaveCount(1)
      if (id === 'capabilities') {
        await capture(page, 'overlay-return', {
          chat: region(chat(page)), composer: region(dock(page)), reply: region(reply(page), { text: true })
        }, { escapeDismissed: true, singleReply: true, sameChat: true })
      }
    })
  })
}

journey(['plugin-block'], 'disk plugin transcript directive', async () => {
  await withReference({ plugin: true }, async ref => {
    const { page } = ref
    await ready(ref)
    await submit(ref, `${content.partial}\n\n${content.tail}\n\n::parity`)
    const block = page.getByTestId('parity-transcript-block')
    const action = block.getByRole('button', { name: 'Increment fixture' })
    await expect(action).toBeVisible({ timeout: 60_000 })
    await expect(block.getByText('Activations: 0')).toBeVisible()
    await action.focus()
    await page.keyboard.press('Enter')
    await expect(block.getByText('Activations: 1')).toBeVisible()
    await expect(action).toBeFocused()
    await capture(page, 'plugin-block', {
      chat: region(chat(page)), composer: region(dock(page)), block: region(block), blockAction: region(action, { ax: true })
    }, { pluginMounted: true, buttonAccessible: true, activatedByEnter: true, focusStayed: true })
  })
})

journey(['plugin-page'], 'disk plugin contributed page', async () => {
  await withReference({ plugin: true }, async ref => {
    const { page } = ref
    await ready(ref)
    await submit(ref)
    await page.getByRole('button', { name: 'Probe page', exact: true }).first().click()
    await expect(page.getByTestId('probe-route')).toBeVisible()
    await assertCloseClear(page)
    await capture(page, 'plugin-page', {
      ...pageRegions(page), pluginContent: region(page.getByTestId('probe-route'))
    }, { pluginMounted: true, closeClear: true })
    await close(page).click()
    await expect(overlay(page)).toHaveCount(0)
  })
})

journey(['plugin-workspace'], 'disk plugin contributed palette command', async () => {
  await withReference({ plugin: true }, async ref => {
    const { page } = ref
    await ready(ref)
    await submit(ref)
    await page.keyboard.press('Control+k')
    await page.locator('[cmdk-input]:visible').fill('Probe: open workspace')
    await page.keyboard.press('Enter')
    const workspace = page.getByTestId('probe-openWorkspace')
    await expect(workspace).toBeVisible()
    await capture(page, 'plugin-workspace', { pluginContent: region(workspace) }, { paletteCommandMounted: true })
  })
})

for (const [name, options] of [
  ['portal-dark', {}], ['portal-light', { mode: 'light' }], ['archie', { theme: 'archie' }],
  ['classic', { theme: 'nous', classic: true }]
] as const) {
  journey([`theme-${name}`], `theme: ${name}`, async () => {
    await withReference(options, async ref => {
      const { page } = ref
      await ready(ref)
      await submit(ref)
      await parkPointer(page)
      const html = page.locator('html')
      if (name === 'classic') {
        await expect(html).not.toHaveAttribute('data-shell', 'portal')
        await capture(page, 'theme-classic', {
          chat: region(chat(page)), composer: region(dock(page)), reply: region(reply(page), { text: true })
        }, { classicShell: true })
        return
      }
      await expect(html).toHaveAttribute('data-shell', 'portal')
      if (name === 'archie') {
        await expect(html).toHaveAttribute('data-archie-glass', /.*/)
        await capture(page, 'theme-archie', thread(page), { portalShell: true, archieGlass: true })
      } else {
        const mode = name === 'portal-light' ? 'light' : 'dark'
        if (mode === 'dark') await expect(html).toHaveClass(/\bdark\b/)
        else await expect(html).not.toHaveClass(/\bdark\b/)
        await capture(page, `theme-portal-${mode}`, thread(page), { portalShell: true, [mode]: true })
      }
    })
  })
}

async function lineCount(locator: Locator) {
  return locator.evaluate(node => {
    const range = document.createRange()
    range.selectNodeContents(node)
    return new Set([...range.getClientRects()].map(rect => rect.top)).size
  })
}

journey(['resize-compact'], 'window resize rewraps the same reply', async () => {
  await withReference({}, async ref => {
    await ready(ref)
    await submit(ref)
    const { app, page } = ref
    const lines = await lineCount(reply(page))
    await resize(app, page, 'compact')
    await expect.poll(() => lineCount(reply(page))).toBeGreaterThan(lines)
    await parkPointer(page)
    await capture(page, 'resize-compact', thread(page), { actualWindowResized: true, replyRewrapped: true })
  })
})

function tiles(page: Page) {
  return {
    rail: region(rail(page)), sidebar: region(sidebar(page)),
    tile1: region(chat(page).nth(0)), tile2: region(chat(page).nth(1)), tile3: region(chat(page).nth(2))
  }
}

async function threeTiles(ref: Reference, viewport = 'tiling') {
  const { app, page } = ref
  await resize(app, page, viewport)
  await ready(ref)
  await submit(ref)
  await expect(chat(page)).toHaveCount(1)
  await page.keyboard.press('Control+Alt+Enter')
  await expect(chat(page)).toHaveCount(2)
  await page.keyboard.press('Control+Alt+Enter')
  await expect(chat(page)).toHaveCount(3, { timeout: 30_000 })
  for (const tile of await chat(page).all()) {
    const group = tile.locator('xpath=ancestor::*[@data-tree-group][1]')
    const header = group.locator(':scope > [data-panel-header] [data-session-tile-header]')
    await expect(header.locator('[data-slot="session-tile-title"]')).toHaveText(/\S/)
    await expect(header.getByRole('button', { name: 'Close', exact: true })).toHaveCount(1)
  }
}

async function settledTiles(page: Page) {
  await page.waitForFunction(() => [...document.querySelectorAll('[data-tree-group]')].every(node =>
    node.getAnimations().every(animation => animation.playState !== 'running')))
}

async function selectLayout(page: Page, name: string) {
  const button = page.getByRole('button', { name: `Layout: ${name}`, exact: true })
  await button.click()
  await expect(button).toHaveAttribute('aria-pressed', 'true')
  await expect(chat(page)).toHaveCount(3)
  await parkPointer(page)
  await settledTiles(page)
}

async function tileBoxes(page: Page) {
  return chat(page).evaluateAll(nodes => nodes.map(node => {
    const { left, top, right, bottom } = node.getBoundingClientRect()
    return [left, top, right, bottom]
  }))
}

for (const layout of ['grid', 'master', 'dwindle', 'columns']) {
  journey([`layout-${layout}`], `session layout: ${layout}`, async () => {
    await withReference({}, async ref => {
      await threeTiles(ref, layout === 'dwindle' ? 'tiling-tall' : 'tiling')
      await selectLayout(ref.page, layout)
      await capture(ref.page, `layout-${layout}`, tiles(ref.page), { selected: true, threeVisibleTiles: true })
    })
  })
}

journey(['layout-portrait'], 'window portrait columns stack all three tiles', async () => {
  await withReference({}, async ref => {
    const { app, page } = ref
    await threeTiles(ref)
    await selectLayout(page, 'columns')
    await resize(app, page, 'portrait')
    await expect.poll(async () => {
      const boxes = (await tileBoxes(page)).sort((a, b) => a[1] - b[1])
      return boxes.every((box, index) =>
        Math.abs(box[0] - boxes[0][0]) < 2 && (!index || box[1] >= boxes[index - 1][3] - 1))
    }).toBe(true)
    await capture(page, 'layout-portrait', tiles(page), { selected: true, threeVisibleTiles: true, stacked: true })
  })
})

journey(['layout-flipped', 'layout-fullscreen'], 'flip, fullscreen and restore the layout', async () => {
  await withReference({}, async ref => {
    const { page } = ref
    await threeTiles(ref)
    await selectLayout(page, 'master')
    const before = await tileBoxes(page)
    const flip = page.getByRole('button', { name: 'Flip layout', exact: true })
    await flip.click()
    await expect(flip).toHaveAttribute('aria-pressed', 'true')
    await settledTiles(page)
    assert.notDeepEqual(await tileBoxes(page), before)
    await parkPointer(page)
    await capture(page, 'layout-flipped', tiles(page), { threeVisibleTiles: true, flipChangedGeometry: true })
    await flip.click()
    await expect.poll(() => tileBoxes(page)).toEqual(before)
    const fullscreen = page.getByRole('button', { name: 'Fullscreen tile', exact: true })
    await fullscreen.click()
    await expect(fullscreen).toHaveAttribute('aria-pressed', 'true')
    await settledTiles(page)
    const dominant = await chat(page).evaluateAll(nodes => nodes
      .map(node => node.getBoundingClientRect()).map(rect => rect.width * rect.height))
    const winner = dominant.indexOf(Math.max(...dominant))
    assert(winner >= 0 && dominant[winner] > Math.max(...before.map(([l, t, r, b]) => (r - l) * (b - t))))
    await parkPointer(page)
    await capture(page, 'layout-fullscreen', {
      rail: region(rail(page)), tile1: region(chat(page).nth(winner))
    }, { fullscreenChangedGeometry: true })
    await fullscreen.click()
    await expect.poll(() => tileBoxes(page)).toEqual(before)
  })
})

journey(['layout-sidebar-resized'], 'drag the sidebar sash', async () => {
  await withReference({}, async ref => {
    const { page } = ref
    await threeTiles(ref)
    // Two columns leave width the sash can borrow without hitting the chat floors.
    await selectLayout(page, 'master')
    const sidebarWidth = () => sidebar(page).evaluate(node => node.getBoundingClientRect().width)
    const before = await sidebarWidth()
    const sidebarBox = await sidebar(page).boundingBox()
    assert(sidebarBox, 'sidebar is missing')
    const seam = sidebarBox.x + sidebarBox.width
    const target = await page.getByRole('separator', { name: /resize panes/i }).evaluateAll((nodes, seam) => {
      for (const node of nodes) {
        const box = node.getBoundingClientRect()
        if (box.height <= box.width || box.left > seam + 8 || box.right < seam - 8) continue
        const x = box.left + box.width / 2
        for (const y of [box.top + box.height / 2, box.top + box.height / 4]) {
          if (node.contains(document.elementFromPoint(x, y))) return { x, y }
        }
      }
      return null
    }, seam)
    assert(target, 'sidebar sash has no hittable point')
    const { x, y } = target
    await page.mouse.move(x, y)
    await page.mouse.down()
    await page.mouse.move(x + 40, y, { steps: 5 })
    await page.mouse.up()
    await expect.poll(sidebarWidth).toBeGreaterThan(before + 20)
    await expect(chat(page)).toHaveCount(3)
    await parkPointer(page)
    await capture(page, 'layout-sidebar-resized', tiles(page), { sidebarGrew: true, threeVisibleTiles: true })
  })
})

journey(['layout-workspaces'], 'save a workspace and open the picker by keyboard', async () => {
  await withReference({}, async ref => {
    const { page } = ref
    await threeTiles(ref)
    await selectLayout(page, 'grid')
    await page.getByRole('button', { name: 'Workspaces and tiling settings', exact: true }).click()
    await page.getByRole('menuitem', { name: 'Save workspace', exact: true }).click()
    await page.keyboard.press('Control+Alt+o')
    const dialog = page.getByRole('dialog')
    await expect(dialog).toBeVisible()
    const name = dialog.getByRole('textbox', { name: /^Workspace name:/ })
    await name.fill('Parity workspace')
    await name.press('Tab')
    await expect(dialog.getByRole('textbox', { name: 'Workspace name: Parity workspace' })).toHaveValue('Parity workspace')
    await capture(page, 'layout-workspaces', { workspaces: region(dialog) }, { keyboardOpened: true })
    await page.keyboard.press('Escape')
    await expect(dialog).toHaveCount(0)
  })
})

journey(['boot-error'], 'boot error with real recovery UI and fixture details', async () => {
  await withReference({ bootError: true }, async ({ page }) => {
    const retry = page.getByRole('button', { name: 'Retry', exact: true })
    const dialog = page.getByRole('dialog').filter({ has: retry })
    await expect(retry).toBeVisible({ timeout: 75_000 })
    const details = dialog.locator('details summary')
    await details.click()
    const raw = dialog.locator('details pre')
    await expect(raw).toContainText(content.errorDetail)
    await expect(raw).toBeVisible()
    await parkPointer(page)
    await capture(page, 'boot-error', {
      error: region(dialog, { ax: true }), retry: region(retry, { ax: true })
    }, { fixtureError: true, retryAccessible: true })
  })
})

journey(['reconnecting', 'reconnected'], 'real socket drop, held reconnect, then restored session and draft', async () => {
  await withReference({}, async ref => {
    const { app, page, ws } = ref
    await ready(ref)
    await submit(ref)
    const first = ws.sockets.find(socket => !socket.closed)
    assert(first, 'initial gateway socket missing')
    const session = await currentSessionId(page)
    assert(session)
    const port = Number(new URL(first.url).port)
    const proxy = await startTcpProxy(port)
    let hold = false
    const release = gate()
    let heldDials = 0
    try {
      // The real Electron provisions tickets on every reconnect. Only the fixture's
      // loopback dial is held so the pending frame cannot race with reattachment.
      await page.routeWebSocket(/\/api\/ws/, async route => {
        if (hold) {
          heldDials++
          await release.opened
        }
        route.connectToServer()
      })
      await routePrimaryWebSocket(app, port, proxy.port)
      await page.reload()
      await waitForInteractive(app, page, 110_000)
      await expect(reply(page)).toBeVisible()
      await expect.poll(proxy.connections).toBeGreaterThan(0)
      await draft(page)
      hold = true
      assert(proxy.dropAll() > 0, 'no connection was dropped')
      await expect.poll(() => heldDials).toBeGreaterThan(0)
      await expect(editor(page)).toHaveAttribute('data-placeholder', /Reconnecting to Hermes/)
      await expect.poll(() => editor(page).innerText()).toBe(content.draft)
      await parkPointer(page)
      const sendButton = dock(page).getByRole('button', { name: 'Send', exact: true })
      await expect(sendButton).toBeDisabled()
      await capture(page, 'reconnecting', {
        chat: region(chat(page)), composer: region(dock(page)), send: region(sendButton, { ax: true })
      }, { socketDropped: true, dialHeld: true, draftPreserved: true, sendDisabled: true })
      hold = false
      release.open()
      await expect.poll(proxy.connections).toBeGreaterThan(0)
      await expect(editor(page)).not.toHaveAttribute('data-placeholder', /Reconnecting to Hermes/)
      await expect(reply(page)).toHaveCount(1)
      assert.equal(await currentSessionId(page), session)
      await expect.poll(() => editor(page).innerText()).toBe(content.draft)
      await expect(sendButton).toBeEnabled()
      await capture(page, 'reconnected', {
        chat: region(chat(page)), composer: region(dock(page)), reply: region(reply(page), { text: true }),
        send: region(sendButton, { ax: true })
      }, { newSocket: true, sameChat: true, draftPreserved: true, sendEnabled: true })
    } finally {
      release.open()
      await proxy.close()
    }
  })
})

journey(['tray-restored'], 'Linux system tray close and real StatusNotifierItem activation', async () => {
  const itemsFile = path.join(process.env.PARITY_PRIVATE!, 'tray-items.json')
  const toolPath = path.dirname(HERE)
  const watcher = spawn('python3', [path.join(toolPath, 'tray_watcher.py'), itemsFile], { stdio: 'inherit' })
  const exited = once(watcher, 'exit')
  const watcherReady = () => {
    const result = execFileSync('dbus-send', [
      '--session', '--print-reply', '--reply-timeout=1000', '--dest=org.kde.StatusNotifierWatcher',
      '/StatusNotifierWatcher', 'org.freedesktop.DBus.Properties.Get',
      'string:org.kde.StatusNotifierWatcher', 'string:IsStatusNotifierHostRegistered'
    ], { encoding: 'utf8', timeout: 2000, stdio: ['ignore', 'pipe', 'ignore'] })
    return result.includes('true')
  }
  try {
    await expect.poll(() => {
      try { return watcherReady() } catch { return false }
    }).toBe(true)
    await withReference({}, async ref => {
      const { app, page } = ref
      await ready(ref)
      await submit(ref)
      await draft(page)
      await expect.poll(() => fs.existsSync(itemsFile)).toBe(true)
      const items = JSON.parse(fs.readFileSync(itemsFile, 'utf8')) as Array<{ destination: string; path: string }>
      assert.equal(items.length, 1, 'expected one registered tray item on the private bus')
      const win = await app.browserWindow(page)
      await win.evaluate(window => window.close())
      await expect.poll(() => win.evaluate(window => !window.isDestroyed() && !window.isVisible())).toBe(true)
      const item = items[0]
      execFileSync('dbus-send', [
        '--session', '--print-reply', '--reply-timeout=3000', `--dest=${item.destination}`, item.path,
        'org.kde.StatusNotifierItem.Activate', 'int32:0', 'int32:0'
      ], { timeout: 4000 })
      await expect.poll(() => win.evaluate(window => window.isVisible())).toBe(true)
      await expect.poll(() => editor(page).innerText()).toBe(content.draft)
      await parkPointer(page)
      await capture(page, 'tray-restored', draftRegions(page), {
        trayRegistered: true, closeHidWindow: true, trayActivationRestored: true, draftPreserved: true
      })
    })
  } finally {
    watcher.kill()
    await exited
  }
})

journey(['update-notification'], 'fork update status renders one Notifications action', async () => {
  const manifest = fs.readFileSync(path.join(HERE, 'release.json'))
  const feed = createServer((_request, response) => {
    response.writeHead(200, { 'Content-Type': 'application/json' }).end(manifest)
  })
  try {
    feed.listen(0, '127.0.0.1')
    await once(feed, 'listening')
    const feedUrl = `http://127.0.0.1:${(feed.address() as AddressInfo).port}/latest.json`
    await withReference({ feed: feedUrl }, async ref => {
      const { page } = ref
      await ready(ref)
      await expect.poll(() => page.evaluate(async () => {
        const desktop = (window as unknown as {
          hermesDesktop: { forkUpdate: { status(): Promise<{ phase: string }> } }
        }).hermesDesktop
        return (await desktop.forkUpdate.status()).phase
      }), { timeout: 45_000 }).toBe('available')
      const bell = page.getByRole('button', { name: 'Notifications', exact: true })
      await expect(bell.locator('[data-slot="rail-alert"]')).toBeVisible()
      await bell.click()
      const dialog = page.getByRole('dialog', { name: 'Notifications' })
      const action = dialog.getByRole('button', { name: 'Update', exact: true })
      await expect(action).toHaveCount(1)
      await expect(action).toBeVisible()
      await parkPointer(page)
      await capture(page, 'update-notification', {
        notifications: region(dialog), updateAction: region(action, { ax: true })
      }, { badgeVisible: true, oneUpdateAction: true })
    })
  } finally {
    feed.closeAllConnections()
    await new Promise<void>(resolve => feed.close(() => resolve()))
  }
})

journey(['fork-quota'], 'fork quota rows and model picker use the synthetic account', async () => {
  await withReference({ subscriptions: true }, async ref => {
    const { page, ws } = ref
    await ready(ref, true)
    const quota = slot(page, 'portal-status-bar-items')
    for (const label of ['Claude Max', 'OpenAI', 'Claude 1', 'Claude 2', 'Antigravity CLI', '82% / 37%']) {
      await expect(quota.getByText(label, { exact: true })).toBeVisible()
    }
    assert(ws.sent.some(frame => frame.method === 'fork.subscriptions'), 'quota request missing')
    await page.getByTestId('model-pill').click()
    const picker = page.getByRole('textbox', { name: 'Search models' })
    await expect(picker).toBeVisible()
    await expect(page.getByRole('menuitem', { name: /Mock Model/i })).toBeVisible()
    await parkPointer(page)
    await capture(page, 'fork-quota', { quota: region(quota), modelPicker: region(picker, { ax: true }) }, {
      scriptedQuota: true, pickerOpened: true
    })
  })
})
