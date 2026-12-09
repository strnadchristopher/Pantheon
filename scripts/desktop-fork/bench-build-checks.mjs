// Paired microbenchmark of the real receipt and bundle guards against the pinned Git baseline.
import assert from 'node:assert/strict'
import childProcess from 'node:child_process'
import { closeSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { syncBuiltinESMExports } from 'node:module'
import { join, dirname } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { promisify } from 'node:util'
import { buildInputs, productCurrent, recordProduct, sourceEntries } from '../build/freshness.mjs'
import { checkDistBuilt } from '../../apps/desktop/scripts/assert-dist-built.mjs'

const base = '195ce514c23500da04e239b8308a16d678d699d5'
const repo = fileURLToPath(new URL('../..', import.meta.url))
const cache = join(repo, '.cache')
const rounds = Number(process.argv[2] ?? 11)
assert(Number.isInteger(rounds) && rounds >= 3)
mkdirSync(cache, { recursive: true })
const temp = mkdtempSync(join(cache, 'build-check-bench-'))
const exec = promisify(childProcess.execFile)
const fileStdio = process.argv.includes('--file-stdio')
const realSpawnSync = childProcess.spawnSync

// Restricted hosts can return EPERM for synchronous Node pipes even when
// the child exits successfully. Use the same child and capture its verdict
// through files so both variants can be timed on those hosts.
if (fileStdio) {
  childProcess.spawnSync = (command, args, options) => {
    const stdout = join(temp, 'child.stdout')
    const stderr = join(temp, 'child.stderr')
    const out = openSync(stdout, 'w')
    const err = openSync(stderr, 'w')
    try {
      const result = realSpawnSync(command, args, { ...options, stdio: ['ignore', out, err] })
      return { ...result, stdout: readFileSync(stdout, options.encoding), stderr: readFileSync(stderr, options.encoding) }
    } finally {
      closeSync(out)
      closeSync(err)
    }
  }
  syncBuiltinESMExports()
}

function put(file, content) {
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, content)
}

const freshness = 'scripts/build/freshness.mjs'
const guard = 'apps/desktop/scripts/assert-dist-built.mjs'

try {
  for (const name of [freshness, 'scripts/build/frontend-common.mjs', guard,
    'apps/desktop/scripts/check-chunks-parse.mjs', 'apps/desktop/scripts/utils.mjs']) {
    const { stdout } = await exec('git', ['show', `${base}:${name}`], { cwd: repo })
    put(join(temp, 'base', name), stdout)
  }
  const fromBase = name => import(pathToFileURL(join(temp, 'base', name)))
  const old = await fromBase(freshness)
  const oldGuard = (await fromBase(guard)).checkDistBuilt

  const source = join(temp, 'source')
  const out = join(temp, 'dist')
  const assets = join(out, 'assets')
  const rendererEdit = join(source, 'apps/desktop/src/folder-0/module-0.ts')
  const config = join(source, 'apps/desktop/vite.config.ts')
  const lock = join(source, 'pnpm-lock.yaml')
  const icons = join(temp, 'icons')
  const icon = join(icons, 'sample.svg')
  for (let index = 0; index < 4800; index++) {
    put(join(source, `apps/desktop/src/folder-${index % 80}/module-${index}.ts`),
      `export const label = "Synthetic module ${index}";\n`)
  }
  put(config, 'export default { base: "./" };\n')
  put(lock, 'lockfile fixture A\n')
  put(icon, '<svg/>')
  put(join(source, 'fixture-icon.svg'), '<svg/>')
  // A dangling link, a directory link and a file link must retain their old receipt semantics.
  symlinkSync('missing', join(dirname(rendererEdit), 'dangling'))
  symlinkSync('../folder-1', join(dirname(rendererEdit), 'linked-directory'), 'dir')
  symlinkSync('../../../fixture-icon.svg', join(source, 'apps/desktop/src/icon.svg'))
  put(join(out, 'index.html'), '<!doctype html><script type="module" src="./assets/chunk-0.js"></script>')
  for (let index = 0; index < 64; index++) {
    put(join(assets, `chunk-${index}.js`), `export const data = "${'synthetic fixture '.repeat(24576)}";\n`)
  }
  const editedChunk = join(assets, 'fixture-edit.js')
  const product = 'desktop'
  const prepared = { icons }
  assert.deepEqual(sourceEntries(source, product), old.sourceEntries(source, product))
  const inputs = buildInputs(source, product, prepared)
  assert.deepEqual(inputs, old.buildInputs(source, product, prepared))
  recordProduct({ source, product, out, inputs })
  assert(old.productCurrent({ source, product, out }), 'baseline accepts candidate receipt')
  old.recordProduct({ source, product, out, inputs })
  assert(productCurrent({ source, product, out }), 'candidate accepts baseline receipt')
  for (const [file, bytes] of [[rendererEdit, 'export const label = "Changed copy";'],
    [config, 'export default { base: "/changed/" };'], [lock, 'lockfile fixture B\n'],
    [icon, '<svg>edited</svg>'], [editedChunk, 'export const fixture = 1;']]) {
    const before = file === editedChunk ? null : readFileSync(file)
    put(file, bytes)
    for (const current of [old.productCurrent, productCurrent]) {
      assert.equal(current({ source, product, out }), false, file)
    }
    if (before === null) rmSync(file)
    else put(file, before)
  }

  const router = '// may be used only in the context of a <Router>\n'
  const query = '// No QueryClient set, use QueryClientProvider to set one\n'
  const peer = join(assets, 'fixture-peer.js')
  for (const [chunk, second, diagnostic] of [
    ['export const marker = "Visible build edit";', '', null],
    ['export const = ;', '', /not valid ES module syntax/],
    [router, router, /react-router context invariant/],
    [query, query, /@tanstack\/react-query context invariant/],
  ]) {
    put(editedChunk, chunk)
    put(peer, second)
    const expected = oldGuard(out)
    const actual = checkDistBuilt(out)
    assert.deepEqual(actual, expected)
    if (diagnostic) assert.match(actual.error, diagnostic)
    else assert.equal(actual.ok, true)
  }
  rmSync(peer)

  const samples = { receipt: [[], []], guard: [[], []] }
  for (let index = 0; index < rounds; index++) {
    put(rendererEdit, `export const label = "Visible source edit ${index}";\n`)
    put(editedChunk, `export const marker = "Visible build edit ${index}";\n`)
    for (const variant of index % 2 ? [1, 0] : [0, 1]) {
      let started = performance.now()
      const receipt = [old.buildInputs, buildInputs][variant](source, product, prepared)
      samples.receipt[variant].push(performance.now() - started)
      assert.notEqual(receipt.sourceHash, inputs.sourceHash)
      started = performance.now()
      assert([oldGuard, checkDistBuilt][variant](out).ok)
      samples.guard[variant].push(performance.now() - started)
    }
  }
  const median = values => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)]
  console.log(JSON.stringify({ base, node: process.version, platform: process.platform, arch: process.arch, rounds, fileStdio,
    inputFiles: 4800, chunks: 65, chunkBytes: Buffer.byteLength('synthetic fixture '.repeat(24576)) * 64,
    checks: 'receipt compatibility, source/config/lock/prepared/output invalidation, linked inputs, both context errors and invalid ESM',
    milliseconds: Object.fromEntries(Object.entries(samples).map(([stage, [baseline, candidate]]) => [
      stage, { baseline: median(baseline), candidate: median(candidate), speedup: median(baseline) / median(candidate) },
    ])) }, null, 2))
} finally {
  childProcess.spawnSync = realSpawnSync
  syncBuiltinESMExports()
  rmSync(temp, { recursive: true, force: true })
}
