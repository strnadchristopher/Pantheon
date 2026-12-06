import fs from 'node:fs'
import path from 'node:path'

import { _electron, expect, type Page, test } from '@playwright/test'

import { coreAppEnv, createCoreSandbox, waitForInteractive, writeProviderHome } from './core/harness'
import { gate, startScriptedProvider } from './core/provider'
import { resolveElectronBinary } from './electron-binary'

const shots = '/home/christopher/.hermes/cache/polish-shots'
const phase = process.env.POLISH_PHASE || 'after'

async function settleLayout(page: Page) {
  await page.evaluate(async () => {
    let last = '',
      stable = 0

    for (let frame = 0; frame < 180 && stable < 8; frame++) {
      await new Promise(requestAnimationFrame)

      const nodes = [
        ...document.querySelectorAll(
          '[data-tree-group], [data-slot="aui_thread-viewport"], [data-slot="composer-surface"]'
        )
      ]

      const key = nodes
        .map(n => {
          const r = n.getBoundingClientRect()

          return [r.x, r.y, r.width, r.height].join(',')
        })
        .join(';')

      stable =
        key === last && nodes.every(n => n.getAnimations().every(a => a.playState !== 'running')) ? stable + 1 : 0
      last = key
    }

    if (stable < 8) {
      throw new Error('Layout did not settle')
    }
  })
}

test.setTimeout(240_000)
test('Archie populated transcript and composer polish', async () => {
  const sandbox = createCoreSandbox('archie-polish')
  const provider = await startScriptedProvider()
  const hold = gate()
  const skills = Array.from({ length: 5 }, (_, i) => `fixture-layout-and-contrast-verification-${i + 1}`)

  for (const name of skills) {
    const folder = path.join(sandbox.hermesHome, 'skills', name)
    fs.mkdirSync(folder, { recursive: true })
    fs.writeFileSync(
      path.join(folder, 'SKILL.md'),
      `---\nname: ${name}\ndescription: Benign visual test fixture.\n---\nUse the wallpaper palette and keep the column aligned.\n`
    )
  }

  provider.scriptPrompt('glass', 'A fixture conversation about glass surfaces.', [
    {
      reasoning: ['Check the layout and secondary text against the fixed test glass field.'],
      toolCalls: [
        { name: 'terminal', args: { command: 'sleep 120', background: true } },
        { name: 'terminal', args: { command: 'echo fixture-summary-' + 'readable-long-summary-'.repeat(45) } },
        ...skills.map(name => ({ name: 'skill_view', args: { name } }))
      ]
    },
    {
      text: [
        Array.from(
          { length: 12 },
          (_, i) =>
            `Paragraph ${i + 1}: The shared column keeps tool summaries, status messages and the composer aligned. Secondary text remains readable on the glass field.\n\n`
        ).join('') + 'Sources: [Fixture reference](https://example.com/).\n\nFixture final paragraph.'
      ],
      holdBeforeFinish: hold
    }
  ])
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

  {
    const dest = path.join(sandbox.hermesHome, 'desktop-plugins/tiled-sessions')
    fs.mkdirSync(dest, { recursive: true })
    fs.copyFileSync('/home/christopher/GitHub/tiled-sessions/desktop/plugin.js', path.join(dest, 'plugin.js'))
  }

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
    await page.addStyleTag({ content: ':root[data-archie-glass] { background-color: #4b5664 !important; }' })
    const win = await app.browserWindow(page)
    await win.evaluate(w => w.setSize(1920, 1080))
    await page.keyboard.press('Control+n')
    await expect(page.locator('[data-chat-surface]')).toHaveCount(2)
    let sent = 0

    for (const input of await page.locator('[data-slot="composer-rich-input"]').all()) {
      await input.click()
      await input.fill('A fixture conversation about glass surfaces.')
      await input.press('Enter')
      await expect(page.getByText('Fixture final paragraph.', { exact: true })).toHaveCount(++sent, { timeout: 60_000 })
    }

    await expect(page.locator('[data-slot="composer-status-stack"]').first()).toBeVisible({ timeout: 60_000 })
    await expect(page.getByText('Fixture final paragraph.', { exact: true })).toHaveCount(2, { timeout: 60_000 })

    const contrast = await page.evaluate(() => {
      const ctx = document.createElement('canvas').getContext('2d')!

      const rgb = (c: string, opacity = 1) => {
        ctx.clearRect(0, 0, 1, 1)
        ctx.fillStyle = c
        ctx.fillRect(0, 0, 1, 1)
        const data = [...ctx.getImageData(0, 0, 1, 1).data]

        return data
          .slice(0, 3)
          .map(
            (v, i) =>
              (v * data[3] * opacity) / 255 + ([24, 21, 21][i] * 0.82 + 255 * 0.18) * (1 - (data[3] * opacity) / 255)
          )
      }

      const lum = (v: number[]) =>
        v
          .map(c => c / 255)
          .map(c => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
          .reduce((v, c, i) => v + c * [0.2126, 0.7152, 0.0722][i], 0)

      const field = lum([24, 21, 21].map(c => c * 0.82 + 255 * 0.18))

      const roles = ['secondary', 'tertiary', 'quaternary'].map(role => {
        const n = document.createElement('span')
        n.style.color = `var(--ui-text-${role})`
        document.body.append(n)
        const color = getComputedStyle(n).color
        n.remove()
        const l = lum(rgb(color))

        return { role, color, ratio: (Math.max(l, field) + 0.05) / (Math.min(l, field) + 0.05) }
      })

      const nodes = [
        ...document.querySelectorAll(
          '[data-tool-summary] [title], [data-slot="tool-run-summary"], [data-slot="aui_thinking-body"], [data-slot="aui_thinking-disclosure"] [data-slot="disclosure-row-toggle"], .status-section-trigger, [href="https://example.com/"]'
        )
      ]

      return roles.concat(
        nodes.map(node => {
          let opacity = 1,
            parent: Element | null = node

          while (parent) {
            opacity *= Number(getComputedStyle(parent).opacity)
            parent = parent.parentElement
          }

          const color = getComputedStyle(node).color,
            l = lum(rgb(color, opacity))

          return {
            role: node.getAttribute('data-slot') || node.className,
            color,
            opacity,
            ratio: (Math.max(l, field) + 0.05) / (Math.min(l, field) + 0.05)
          }
        })
      )
    })

    fs.writeFileSync(`${shots}/round2-${phase}-contrast.json`, JSON.stringify(contrast, null, 2))

    if (phase === 'after') {
      expect(contrast[0].ratio).toBeGreaterThanOrEqual(4.5)
      expect(contrast[1].ratio).toBeGreaterThanOrEqual(4.5)
      expect(contrast[2].ratio).toBeGreaterThanOrEqual(3)

      for (const ink of contrast.slice(3)) {
        expect(ink.ratio).toBeGreaterThanOrEqual(4.5)
      }
    }

    for (const [label, width, height] of [
      ['wide', 2552, 1392],
      ['landscape', 1920, 1080],
      ['portrait', 1080, 1920]
    ] as const) {
      await win.evaluate((w, size) => w.setSize(size.width, size.height), { width, height })
      await expect.poll(() => page.evaluate(() => innerWidth)).toBe(width)
      await page.waitForFunction(() =>
        [...document.querySelectorAll('[data-tree-group]')].every(e =>
          e.getAnimations().every(a => a.playState !== 'running')
        )
      )

      for (const viewport of await page.locator('[data-slot="aui_thread-viewport"]').all()) {
        await viewport.evaluate(e => {
          e.scrollTop = e.scrollHeight
          e.dispatchEvent(new Event('scroll'))
        })
      }

      await settleLayout(page)
      await page.screenshot({ path: `${shots}/round2-${phase}-${label}-bottom.png` })

      const metrics = await page.evaluate(() => {
        const rect = (e: Element | null) => {
          if (!e) {
            return null
          }

          const r = e.getBoundingClientRect()

          return { x: r.x, y: r.y, width: r.width, height: r.height, right: r.right, bottom: r.bottom }
        }

        const style = (e: Element | null) =>
          e && {
            color: getComputedStyle(e).color,
            opacity: getComputedStyle(e).opacity,
            background: getComputedStyle(e).backgroundColor,
            mask: getComputedStyle(e).maskImage,
            textOverflow: getComputedStyle(e).textOverflow
          }

        return [...document.querySelectorAll('[data-chat-surface]')].map(e => ({
          surface: rect(e),
          ancestors: (() => {
            const rows = []
            let n = e.querySelector('[data-slot="aui_thread-viewport"]')

            while (n && n !== e) {
              rows.push({
                slot: n.getAttribute('data-slot'),
                rect: rect(n),
                height: getComputedStyle(n).height,
                variable: getComputedStyle(n).getPropertyValue('--thread-viewport-height')
              })
              n = n.parentElement
            }

            return rows
          })(),
          viewport: rect(e.querySelector('[data-slot="aui_thread-viewport"]')),
          content: rect(e.querySelector('[data-slot="aui_thread-content"]')),
          contentInset: parseFloat(getComputedStyle(e.querySelector('[data-slot="aui_thread-content"]')!).paddingLeft),
          composer: rect(e.querySelector('[data-slot="composer-surface"]')),
          input: rect(e.querySelector('[data-slot="composer-rich-input"]')),
          stack: rect(e.querySelector('[data-slot="composer-status-stack"]')),
          stackInside: !!e.querySelector('[data-slot="composer-surface"] [data-slot="composer-status-stack"]'),
          scaffold: [...e.querySelectorAll('[data-conversation-scaffold]')].map(n => ({
            style: style(n),
            label: style(n.querySelector('span')),
            rect: rect(n)
          })),
          compact: !!e.querySelector('[data-compact-composer]'),
          inputRow: rect(e.querySelector('.composer-input-row')),
          bubble: style(e.querySelector('.composer-human-message')),
          tools: [...e.querySelectorAll('[data-tool-summary],[data-tool-row]')].map(n => ({
            text: n.textContent,
            html: n.outerHTML,
            labels: [...n.querySelectorAll('[data-slot="tool-run-summary"],[data-slot="tool-title"]')].map(label => ({
              title: label.getAttribute('title'),
              text: label.textContent,
              width: label.clientWidth,
              scrollWidth: label.scrollWidth,
              overflow: getComputedStyle(label).textOverflow,
              mask: getComputedStyle(label).maskImage
            }))
          })),
          buttons: [
            ...e.querySelectorAll(
              '[data-slot="composer-leading-actions"] button,[data-slot="composer-trailing-actions"] button'
            )
          ].map(n => ({ name: n.getAttribute('aria-label') || n.textContent, rect: rect(n) }))
        }))
      })

      fs.writeFileSync(`${shots}/round2-${phase}-${label}-styles.json`, JSON.stringify(metrics, null, 2))

      if (phase === 'after') {
        for (const tile of metrics) {
          if (tile.stack) {
            expect(tile.stackInside).toBe(true)
          }

          expect(tile.viewport!.bottom).toBeLessThanOrEqual(tile.composer!.y)
          expect(tile.composer!.y - tile.viewport!.bottom).toBeLessThan(24)
          expect(Math.abs(tile.content!.x + tile.contentInset - tile.inputRow!.x)).toBeLessThan(2)
          expect(Math.abs(tile.content!.right - tile.contentInset - tile.inputRow!.right)).toBeLessThan(2)

          for (const scaffold of tile.scaffold) {
            expect(scaffold.style!.opacity).toBe('1')
          }

          const centers = tile.buttons.filter(b => b.rect!.width > 0).map(b => b.rect!.y + b.rect!.height / 2)
          expect(Math.max(...centers) - Math.min(...centers)).toBeLessThan(2)
          expect(tile.buttons.every(b => !b.rect!.width || tile.composer!.bottom - b.rect!.bottom >= (tile.compact ? 4 : 12))).toBe(true)
          const labels = tile.tools.flatMap(tool => tool.labels)
          expect(labels.length).toBeGreaterThan(0)

          for (const label of labels) {
            expect(label.width).toBeLessThanOrEqual(tile.inputRow!.width)
            expect(label.scrollWidth).toBeGreaterThan(label.width)
            expect(label.overflow).toBe('ellipsis')
            expect(label.mask).toBe('none')
            expect(label.title).toBe(label.text)
          }
        }
      }

      for (const viewport of await page.locator('[data-slot="aui_thread-viewport"]').all()) {
        await viewport.evaluate(e => {
          e.scrollTop = 0
          e.dispatchEvent(new Event('scroll'))
        })
      }

      await settleLayout(page)
      await page.screenshot({ path: `${shots}/round2-${phase}-${label}-start.png` })

      for (const viewport of await page.locator('[data-slot="aui_thread-viewport"]').all()) {
        await viewport.evaluate(e => {
          e.scrollTop = Math.min(80, e.scrollHeight - e.clientHeight)
          e.dispatchEvent(new Event('scroll'))
        })
      }

      await settleLayout(page)
      await page.screenshot({ path: `${shots}/round2-${phase}-${label}-scroll.png` })
    }

    if (phase === 'after') {
      const surface = page.locator('[data-slot="composer-surface"]').first()
      const toggle = surface.locator('[data-slot="status-drawer-toggle"]')
      await toggle.click()
      await expect(toggle).toHaveAttribute('aria-expanded', 'false')
      await toggle.click()
      await expect(toggle).toHaveAttribute('aria-expanded', 'true')
      await surface.getByRole('button', { name: /1 Background/ }).click()
      await expect(surface.locator('.status-section-body')).toBeVisible()
      await settleLayout(page)
      await page.screenshot({ path: `${shots}/round2-after-portrait-status-expanded.png` })
    }
  } finally {
    hold.open()
    await app.close()
    await provider.close()
    sandbox.cleanup()
  }
})
