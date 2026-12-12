// Keep the release check and the repeated local check on the same tsc commands.
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { basename, dirname, join, resolve } from 'node:path'
import { isMain } from './utils.mjs'

const projects = new Map([
  ['.', { name: 'renderer', config: 'tsconfig.json' }],
  ['tsconfig.electron.json', { name: 'electron', config: 'tsconfig.electron.json' }],
  ['tsconfig.e2e.json', { name: 'e2e', config: 'tsconfig.e2e.json' }],
])

function compilerChecks(script) {
  // Admit the package's plain tsc commands. A future shell construct or a
  // different check belongs to the original package script, verbatim.
  if (typeof script !== 'string') return null
  const checks = []
  for (const command of script.split('&&').map(command => command.trim())) {
    if (!/^tsc(?: +[\w./-]+)+$/.test(command)) return null
    const args = command.split(/ +/).slice(1)
    if (!args.includes('--noEmit') || args.includes('--tsBuildInfoFile') || args.includes('--incremental')) return null
    const project = args[0] === '-p' ? projects.get(args[1])
      : args.includes('--checkJs') && args.at(-1) === 'electron-builder.config.cjs' ? { name: 'packager' } : null
    if (!project || checks.some(check => check.name === project.name)) return null
    checks.push({ ...project, args })
  }
  return checks
}

function optionalFile(path) {
  try {
    return readFileSync(path, 'utf8')
  } catch (error) {
    if (error.code !== 'ENOENT') throw error
    return null
  }
}

function stateDirectory(source) {
  const cache = join(source, '.cache')
  const state = join(cache, 'desktop-typecheck')
  for (const directory of [cache, state]) {
    try {
      mkdirSync(directory, { recursive: true, mode: 0o700 })
      if (realpathSync(directory) !== directory) return null
    } catch (error) {
      if (!['EACCES', 'EPERM', 'EROFS', 'EEXIST', 'ENOTDIR'].includes(error.code)) throw error
      return null
    }
  }
  return state
}

function compilerIdentity(source, tsPath, require) {
  const packageRoot = dirname(dirname(tsPath))
  const files = [
    'package.json', 'pnpm-lock.yaml', 'pnpm-workspace.yaml', '.npmrc', 'pm/lock.json',
    'node_modules/.modules.yaml', 'node_modules/.pnpm/lock.yaml',
    'apps/desktop/package.json', 'apps/shared/package.json',
  ].map(name => join(source, name)).concat([
    tsPath, join(packageRoot, 'package.json'), join(packageRoot, 'lib/tsc.js'),
    join(packageRoot, 'lib/_tsc.js'), require.resolve('typescript'),
  ])
  const hash = createHash('sha256')
  hash.update(JSON.stringify([1, source, process.version, process.platform, process.arch]))
  for (const path of files) hash.update(JSON.stringify([path, optionalFile(path)]))
  return hash.digest('hex')
}

function checkIdentity(ts, app, check, compiler) {
  const hash = createHash('sha256').update(JSON.stringify([compiler, check]))
  if (!check.config) return hash.digest('hex')

  const visited = new Set()
  let configError = false
  const host = {
    ...ts.sys,
    readFile(path) {
      const contents = ts.sys.readFile(path)
      hash.update(JSON.stringify([path, contents ?? null]))
      return contents
    },
    // tsc owns config diagnostics and its exit status. This pass reads identities only.
    onUnRecoverableConfigFileDiagnostic() {},
  }
  function visit(config) {
    if (visited.has(config)) return undefined
    visited.add(config)
    const parsed = ts.getParsedCommandLineOfConfigFile(config, {}, host)
    if (!parsed || parsed.errors?.length) configError = true
    for (const reference of parsed?.projectReferences ?? []) {
      visit(ts.resolveProjectReferencePath(reference))
    }
    return parsed
  }
  const parsed = visit(join(app, check.config))
  if (configError || parsed.options.incremental === false) return null
  return hash.digest('hex')
}

function restoreState(snapshot, buildInfo, identity) {
  const raw = optionalFile(snapshot)
  if (raw === null) return
  let saved
  try {
    saved = JSON.parse(raw)
  } catch (error) {
    if (!(error instanceof SyntaxError)) throw error
    return
  }
  if (saved?.identity === identity && typeof saved.buildInfo === 'string') {
    writeFileSync(buildInfo, saved.buildInfo, { mode: 0o600 })
  }
}

function compilerStatus(result) {
  if (result.error) throw result.error
  if (result.status === null) throw new Error(`Desktop typecheck interrupted by ${result.signal}`)
  return result.status
}

function runCheckAsync(app, tsc, args) {
  return new Promise((resolvePromise, rejectPromise) => {
    const child = spawn(process.execPath, [tsc, ...args], {
      cwd: app,
      stdio: ['ignore', 'pipe', 'pipe'],
    })
    const stdout = []
    const stderr = []
    child.stdout.on('data', chunk => stdout.push(chunk))
    child.stderr.on('data', chunk => stderr.push(chunk))
    child.on('error', rejectPromise)
    child.on('close', (status, signal) => {
      if (status === null) {
        rejectPromise(new Error(`Desktop typecheck interrupted by ${signal}`))
        return
      }
      resolvePromise({
        status,
        stdout: Buffer.concat(stdout),
        stderr: Buffer.concat(stderr),
      })
    })
  })
}

async function runIncrementalCheck({ app, ts, tsc, compiler, state, scratch, check }) {
  const identity = checkIdentity(ts, app, check, compiler)
  if (identity === null) return runCheckAsync(app, tsc, check.args)
  const snapshot = join(state, `${check.name}.json`)
  const buildInfo = join(scratch, `${check.name}.tsbuildinfo`)
  restoreState(snapshot, buildInfo, identity)
  const result = await runCheckAsync(app, tsc, [...check.args, '--incremental', '--tsBuildInfoFile', buildInfo,
    '--assumeChangesOnlyAffectDirectDependencies', 'false'])

  // Publish a complete snapshot for the next invocation. Each concurrent check
  // gets its own buildinfo at the same relative depth. A later writer can only
  // replace the compiler's starting state. tsc still builds the current graph.
  const saved = optionalFile(buildInfo)
  if (saved !== null) {
    const pending = join(scratch, basename(snapshot))
    writeFileSync(pending, JSON.stringify({ identity, buildInfo: saved }), { mode: 0o600 })
    renameSync(pending, snapshot)
  }
  return result
}

function flushResults(results) {
  let exitCode = 0
  for (const result of results) {
    if (result.stdout.length) process.stdout.write(result.stdout)
    if (result.stderr.length) process.stderr.write(result.stderr)
    if (exitCode === 0 && result.status !== 0) exitCode = result.status
  }
  return exitCode
}

async function main() {
  const args = process.argv.slice(2)
  if (args.length > 1 || (args.length === 1 && args[0] !== '--incremental')) {
    throw new Error('Usage: node apps/desktop/scripts/typecheck.mjs [--incremental]')
  }
  const source = realpathSync(resolve(import.meta.dirname, '../../..'))
  const app = join(source, 'apps/desktop')
  const manifest = join(app, 'package.json')
  const require = createRequire(manifest)
  const checks = compilerChecks(require(manifest).scripts.typecheck)
  if (checks === null) {
    return compilerStatus(spawnSync('pnpm', ['run', 'typecheck'], {
      cwd: app, stdio: 'inherit', shell: process.platform === 'win32',
    }))
  }
  const tsc = require.resolve('typescript/bin/tsc')
  const state = args.length ? stateDirectory(source) : null
  if (!state) {
    const results = await Promise.all(checks.map(({ args: checkArgs }) => runCheckAsync(app, tsc, checkArgs)))
    return flushResults(results)
  }
  const ts = require('typescript')
  const compiler = compilerIdentity(source, tsc, require)
  const scratch = mkdtempSync(join(state, 'run-'))
  try {
    const results = await Promise.all(
      checks.map(check => runIncrementalCheck({ app, ts, tsc, compiler, state, scratch, check })),
    )
    return flushResults(results)
  } finally {
    rmSync(scratch, { recursive: true, force: true })
  }
}

if (isMain(import.meta.url)) process.exitCode = await main()
