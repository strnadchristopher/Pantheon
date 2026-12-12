// Zero-dependency launcher for the visual harness (`pnpm run visual`).
//
// - Sets FORCE_COLOR/COLORTERM itself instead of POSIX `VAR=x cmd` shell
//   assignments (which break under the Windows npm command shell) — no
//   cross-env needed.
// - Screenshots with the Electron binary ELECTRON_BIN names. No workspace
//   ships Electron any more, and ui-tui does not declare it for one dev-only
//   harness.
import { spawnSync } from 'child_process'
import { createRequire } from 'module'
import { dirname, join } from 'path'
import { fileURLToPath } from 'url'

const here = dirname(fileURLToPath(import.meta.url))
const require = createRequire(import.meta.url)

const run = (bin, args, env = {}) => {
  const { status } = spawnSync(bin, args, { env: { ...process.env, ...env }, stdio: 'inherit' })

  if (status !== 0) {
    process.exit(status ?? 1)
  }
}

// 1. Render the scene sheet (tsx is a ui-tui devDependency).
run(process.execPath, [require.resolve('tsx/cli'), join(here, 'render.tsx')], {
  COLORTERM: 'truecolor',
  FORCE_COLOR: '3'
})

// 2. Screenshot it with the Electron binary ELECTRON_BIN names.
const electronBin = process.env.ELECTRON_BIN

if (!electronBin) {
  console.error(
    'The visual harness screenshots with Electron, which this tree no longer installs.\n' +
      'Point ELECTRON_BIN at an Electron binary (for example `npx electron` prints its path via `npx electron --version`).'
  )
  process.exit(1)
}

run(electronBin, [join(here, 'shot.mjs')])
