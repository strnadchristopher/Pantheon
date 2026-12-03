// Isolated, local-only updater integration. Never installs or launches Desktop.
import { execFileSync, spawn } from 'node:child_process'
import { mkdirSync, writeFileSync, symlinkSync, readFileSync, existsSync, openSync, closeSync } from 'node:fs'
import { resolve, join } from 'node:path'
import { pathToFileURL } from 'node:url'
import assert from 'node:assert/strict'

const root = resolve(import.meta.dirname, '../..')
const sandbox = join(root, '.cache/updater-rehearsal')
const frontend = join(sandbox, 'frontend')
const upstream = join(sandbox, 'upstream')
const pluginSource = join(sandbox, 'plugin-source')
const plugin = join(sandbox, 'plugin')
const state = join(sandbox, 'state')
const fixture = 'apps/desktop/src/lib/fork-merge-fixture.ts'
const git = (cwd, ...args) => execFileSync('git', ['-c', 'core.hooksPath=/dev/null', ...args], { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim()
const commit = (cwd, message) => { git(cwd, 'add', '-A'); git(cwd, 'commit', '-m', message) }
const mode = process.argv[2]
if (mode === 'prepare') {
  assert(!existsSync(sandbox), 'Use a new scratch root; this rehearsal already exists')
  mkdirSync(sandbox, { recursive: true })
  git(root, 'clone', '--shared', '--branch', 'archie-desktop', root, frontend)
  git(root, 'clone', '--shared', '--branch', 'archie-desktop', root, upstream)
  git(upstream, 'branch', '-m', 'main')
  writeFileSync(join(upstream, fixture), "// Merge fixture: retain every feature identifier.\nexport const features = ['baseline']\n")
  commit(upstream, 'test fixture: shared base')
  git(frontend, 'fetch', '--no-tags', upstream, 'main')
  git(frontend, 'reset', '--hard', 'FETCH_HEAD')
  const realPlugin = resolve(process.env.HOME, 'GitHub/tiled-sessions')
  git(root, 'clone', '--shared', '--branch', 'archie-fork', realPlugin, pluginSource)
  git(root, 'clone', '--shared', '--branch', 'archie-fork', pluginSource, plugin)
  for (const name of ['node_modules', 'apps/desktop/node_modules', 'apps/shared/node_modules', 'apps/bootstrap-installer/node_modules', 'ui-tui/node_modules', 'web/node_modules', 'tests-js/node_modules']) symlinkSync(join(root, name), join(frontend, name))
  mkdirSync(join(frontend, '.cache'), { recursive: true })
  symlinkSync(join(root, '.cache/npm'), join(frontend, '.cache/npm'))
  console.log(`Prepared ${sandbox}`)
} else if (mode === 'noop' || mode === 'conflict' || mode === 'conflict-fixed' || mode === 'conflict-final') {
  if (mode === 'conflict') {
    writeFileSync(join(upstream, fixture), "// Merge fixture: retain every feature identifier.\nexport const features = ['baseline', 'upstream-behavior']\n")
    commit(upstream, 'test fixture: incoming upstream behavior')
    writeFileSync(join(frontend, fixture), "// Merge fixture: retain every feature identifier.\nexport const features = ['baseline', 'archie-customization']\n")
    commit(frontend, 'test fixture: Archie behavior to preserve')
    writeFileSync(join(pluginSource, 'README.md'), readFileSync(join(pluginSource, 'README.md'), 'utf8') + '\n<!-- updater rehearsal: changed fork branch -->\n')
    commit(pluginSource, 'test fixture: changed plugin fork')
  }
  const before = git(frontend, 'rev-parse', 'HEAD')
  const output = join(sandbox, `${mode}.log`)
  const fd = openSync(output, 'w')
  const start = performance.now()
  const child = spawn('bash', [join(root, 'scripts/desktop-fork/update'), '--worktree', frontend, '--plugin', plugin,
    '--upstream-url', upstream, '--state-dir', state, '--no-install', '--no-restart', '--run-id', `rehearsal-${mode}`], {
    cwd: frontend, stdio: ['ignore', fd, fd], env: { ...process.env, TMPDIR: join(root, '.cache/tmp'), npm_config_cache: join(root, '.cache/npm'), npm_config_devdir: join(root, '.cache/node-gyp') }
  })
  const code = await new Promise(resolve => child.on('exit', resolve))
  closeSync(fd)
  const elapsedSeconds = (performance.now() - start) / 1000
  const status = JSON.parse(readFileSync(join(state, 'status.json'), 'utf8'))
  const result = { mode, code, elapsedSeconds, before, after: git(frontend, 'rev-parse', 'HEAD'), status, output }
  writeFileSync(join(sandbox, `${mode}-result.json`), JSON.stringify(result, null, 2) + '\n')
  console.log(JSON.stringify(result, null, 2))
  if (code !== 0) process.exitCode = Number(code) || 1
  else if (mode !== 'noop') {
    const module = await import(pathToFileURL(join(frontend, fixture)))
    assert(module.features.includes('upstream-behavior'))
    assert(module.features.includes('archie-customization'))
    assert.equal(status.phase, 'verified')
    assert.equal(git(plugin, 'rev-parse', 'HEAD'), git(pluginSource, 'rev-parse', 'HEAD'))
  } else assert.equal(status.phase, 'done')
} else throw new Error('Usage: node scripts/desktop-fork/rehearse.mjs prepare|noop|conflict')
