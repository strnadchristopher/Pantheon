import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import type { CDPSession, Locator, Page } from '../../apps/desktop/node_modules/@playwright/test'

type Region = { locator: Locator; ax?: boolean; text?: boolean }
type Contract = {
  viewports: Record<string, [number, number]>
  scenes: Record<string, [string, string[], string[]]>
}
export const contract: Contract = JSON.parse(fs.readFileSync(process.env.PARITY_CONTRACT!, 'utf8'))
const output = process.env.PARITY_OUTPUT!
export const focusedScene = process.env.PARITY_SCENE
// Unwind the journey so it runs the same provider, app and proxy cleanup.
export const focusedSceneCaptured = new Error('Focused scene captured')

async function observe(region: Region, cdp: CDPSession) {
  const { locator } = region
  const data = await locator.evaluate((node, readText) => {
    const rect = (r: DOMRect) => [r.left, r.top, r.right, r.bottom].map(value => Math.round(value * 64))
    const result = {
      rect: rect(node.getBoundingClientRect()),
      focused: document.activeElement === node,
      text: null as null | { value: string; size: number; lineRects: number[][] }
    }
    if (!readText) return result

    const lines = new Map<number, number[]>()
    const walker = document.createTreeWalker(node, NodeFilter.SHOW_TEXT)
    for (let leaf = walker.nextNode(); leaf; leaf = walker.nextNode()) {
      if (!leaf.textContent?.trim()) continue
      const range = document.createRange()
      range.selectNodeContents(leaf)
      for (const box of range.getClientRects()) {
        const [left, top, right, bottom] = rect(box)
        if (left === right || top === bottom) continue
        const line = lines.get(top)
        lines.set(top, line ? [Math.min(left, line[0]), top, Math.max(right, line[2]), Math.max(bottom, line[3])]
          : [left, top, right, bottom])
      }
    }
    result.text = {
      value: (node as HTMLElement).innerText,
      size: Math.round(parseFloat(getComputedStyle(node).fontSize) * 64),
      lineRects: [...lines.values()].sort((a, b) => a[1] - b[1] || a[0] - b[0])
    }
    return result
  }, Boolean(region.text))

  let ax = null
  let text = null
  if (region.ax || region.text) {
    // The fixture-owned marker only bridges the Playwright locator and Chromium's node ID.
    await locator.evaluate(node => node.setAttribute('data-parity-observe', ''))
    try {
      const { root } = await cdp.send('DOM.getDocument')
      const { nodeId } = await cdp.send('DOM.querySelector', { nodeId: root.nodeId, selector: '[data-parity-observe]' })
      assert(nodeId, 'could not resolve measured node')
      if (region.ax) {
        const { nodes } = await cdp.send('Accessibility.getPartialAXTree', { nodeId, fetchRelatives: false })
        const accessible = nodes[0]
        assert(accessible && !accessible.ignored && accessible.role?.value, 'expected exposed accessibility node')
        ax = {
          role: accessible.role.value, name: accessible.name?.value ?? '', focused: data.focused,
          disabled: accessible.properties?.some(prop => prop.name === 'disabled' && prop.value.value === true) ?? false
        }
      }
      if (region.text) {
        const { fonts } = await cdp.send('CSS.getPlatformFontsForNode', { nodeId })
        text = { ...data.text!, fonts: [...new Set(fonts.filter(font => font.glyphCount > 0).map(font => font.familyName))].sort() }
        assert(text.fonts.length && text.lineRects.length, 'expected rendered glyphs and lines')
      }
    } finally {
      await locator.evaluate(node => node.removeAttribute('data-parity-observe'))
    }
  }
  return { rect: data.rect, ax, text }
}

export async function capture(
  page: Page, name: string, regions: Record<string, Region>, checks: Record<string, boolean>,
  exposed?: () => Promise<boolean>
) {
  const scene = contract.scenes[name]
  assert(scene, `unknown scene ${name}`)
  if (focusedScene && name !== focusedScene) return
  const [size, requiredRegions, requiredChecks] = scene
  assert.deepEqual(Object.keys(regions).sort(), [...requiredRegions].sort())
  assert.deepEqual(Object.keys(checks).sort(), [...requiredChecks].sort())
  assert(Object.values(checks).every(Boolean), `failed observation in ${name}: ${JSON.stringify(checks)}`)
  const viewport = await page.evaluate(() => ({
    size: [innerWidth, innerHeight], dpr: devicePixelRatio,
    reduced: matchMedia('(prefers-reduced-motion: reduce)').matches,
    locale: navigator.language, zone: Intl.DateTimeFormat().resolvedOptions().timeZone
  }))
  assert.deepEqual(viewport, { size: contract.viewports[size], dpr: 1, reduced: true, locale: 'en-US', zone: 'UTC' })
  await page.evaluate(async () => {
    await document.fonts.ready
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))
  })
  const cdp = await page.context().newCDPSession(page)
  try {
    await cdp.send('DOM.enable')
    await cdp.send('CSS.enable')
    const anchors = Object.fromEntries(await serialObserve(regions, cdp))
    const options = { animations: 'disabled', caret: 'hide', omitBackground: true, scale: 'css', timeout: 10_000 } as const
    if (exposed) assert(await exposed(), `${name}: surface covered before capture`)
    let image = await page.screenshot(options)
    let nextImage = await page.screenshot(options)
    const deadline = Date.now() + 8_000
    while (!image.equals(nextImage) && Date.now() < deadline) {
      image = nextImage
      nextImage = await page.screenshot(options)
    }
    if (!image.equals(nextImage)) {
      const diagnosticDir = path.join(output, '_rejected')
      fs.mkdirSync(diagnosticDir, { recursive: true })
      fs.writeFileSync(path.join(diagnosticDir, `${name}-before.png`), image, { flag: 'wx' })
      fs.writeFileSync(path.join(diagnosticDir, `${name}-after.png`), nextImage, { flag: 'wx' })
      assert.fail(`${name}: consecutive screenshots differ; both saved under _rejected`)
    }
    if (exposed) assert(await exposed(), `${name}: surface covered after capture`)
    assert.deepEqual(Object.fromEntries(await serialObserve(regions, cdp)), anchors, `${name}: anchor changed during capture`)
    fs.writeFileSync(path.join(output, `${name}.png`), image, { flag: 'wx' })
    fs.writeFileSync(path.join(output, `${name}.json`),
      JSON.stringify({ viewport: viewport.size, anchors, checks }, null, 2) + '\n', { flag: 'wx' })
  } finally {
    await cdp.detach()
  }
  if (focusedScene) throw focusedSceneCaptured
}

async function serialObserve(regions: Record<string, Region>, cdp: CDPSession) {
  const entries = []
  for (const [key, region] of Object.entries(regions)) entries.push([key, await observe(region, cdp)] as const)
  return entries
}

export const region = (locator: Locator, flags: Omit<Region, 'locator'> = {}): Region => ({ locator, ...flags })
