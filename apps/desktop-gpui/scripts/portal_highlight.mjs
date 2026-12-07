// Prepare a local worker with the reference fork's own code policy and themes.
import { readFile, writeFile } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const [desktop, destination] = process.argv.slice(2)
if (!desktop || !destination) {
  throw new Error('usage: node portal_highlight.mjs ELECTRON_DESKTOP_DIR OUTPUT_DIR')
}

const reference = resolve(desktop)
const require = createRequire(join(reference, 'package.json'))
const { outputFiles } = await require('esbuild').build({
  stdin: {
    contents: await readFile(new URL('./transcript_highlight.mjs', import.meta.url), 'utf8'),
    resolveDir: reference,
  },
  alias: { '@': join(reference, 'src') },
  bundle: true,
  platform: 'node',
  format: 'esm',
  write: false,
  plugins: [{
    name: 'installed-shiki',
    setup(build) {
      build.onResolve({ filter: /^shiki(\/|$)/ }, ({ path }) => ({
        path: pathToFileURL(require.resolve(path)).href,
        external: true,
      }))
    },
  }],
})
await writeFile(join(destination, 'transcript-highlight.mjs'), outputFiles[0].contents, { flag: 'wx' })
