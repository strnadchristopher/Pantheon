// Use the Electron build's already-installed, pinned Pixelarticons React
// components. These are the exact same glyphs used by pixel-icon-registry.ts.
import { createRequire } from 'node:module'
import { mkdir, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const [desktop, destination] = process.argv.slice(2)
if (!desktop || !destination) {
  throw new Error('usage: node portal_icons.mjs ELECTRON_DESKTOP_DIR OUTPUT_DIR')
}
const require = createRequire(join(resolve(desktop), 'package.json'))
const React = require('react')
const { renderToStaticMarkup } = require('react-dom/server')
const icons = {
  message: 'Message', robot: 'Robot', 'circle-square': 'CircleSquare', clock: 'Clock',
  download: 'Download',
  plug: 'Plug', file: 'File', folder: 'Folder', bell: 'Bell', 'settings-cog': 'SettingsCog', search: 'Search',
  plus: 'Plus', mic: 'Mic', zap: 'Zap', 'corner-down-left': 'CornerDownLeft',
  'chevron-left': 'ChevronLeft', 'chevron-right': 'ChevronRight', 'chevron-down': 'ChevronDown',
}
await mkdir(destination, { recursive: true })
for (const [name, component] of Object.entries(icons)) {
  const { [component]: Glyph } = await import(pathToFileURL(require.resolve(`pixelarticons/react/${component}.js`)))
  const svg = renderToStaticMarkup(React.createElement(Glyph))
  if (!svg.startsWith('<svg') || !svg.includes('viewBox=')) {
    throw new Error(`Invalid icon ${name}`)
  }
  await writeFile(join(destination, `${name}.svg`), svg, { flag: 'wx' })
}
