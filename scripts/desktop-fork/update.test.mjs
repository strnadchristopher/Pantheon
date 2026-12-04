import { test } from 'node:test'
import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { promisify } from 'node:util'

const exec = promisify(execFile)
const script = path.resolve(import.meta.dirname, 'update')

test('release-only no-op needs no plugin checkout and fetch failure preserves HEAD', async () => {
  const root = mkdtempSync(path.join(tmpdir(), 'fork-update-'))
  const front = path.join(root, 'front')
  const upstream = path.join(root, 'upstream')
  const state = path.join(root, 'state')
  const git = async (cwd, ...args) =>
    (await exec('git', ['-c', 'core.hooksPath=/dev/null', ...args], { cwd })).stdout.trim()
  const run = url =>
    exec('bash', [script, '--worktree', front, '--upstream-url', url, '--state-dir', state, '--release-only'], {
      env: { ...process.env, HOME: root }
    })

  try {
    mkdirSync(upstream)
    await git(upstream, 'init', '-b', 'main')
    writeFileSync(path.join(upstream, 'fixture'), 'base')
    await git(upstream, 'add', '.')
    await git(upstream, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-m', 'base')
    await git(root, 'clone', upstream, front)
    await git(front, 'branch', '-m', 'archie-desktop')
    const before = await git(front, 'rev-parse', 'HEAD')
    await run(upstream)
    assert.equal(JSON.parse(readFileSync(path.join(state, 'status.json'))).phase, 'done')
    await assert.rejects(run(path.join(root, 'missing')))
    assert.equal(JSON.parse(readFileSync(path.join(state, 'status.json'))).phase, 'error')
    assert.equal(await git(front, 'rev-parse', 'HEAD'), before)
    assert.equal(await git(front, 'status', '--porcelain'), '')
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
