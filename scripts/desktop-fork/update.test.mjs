import { test } from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync, spawnSync } from 'node:child_process'
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import path from 'node:path'
const script = path.resolve(import.meta.dirname, 'update')
test('frontend-only no-op needs no plugin checkout and fetch failure preserves HEAD', () => {
  const root = mkdtempSync(path.join(tmpdir(), 'fork-update-'))
  const front = path.join(root, 'front'),
    upstream = path.join(root, 'upstream'),
    state = path.join(root, 'state')
  const git = (cwd, ...args) =>
    execFileSync('git', ['-c', 'core.hooksPath=/dev/null', ...args], {
      cwd,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe']
    }).trim()
  try {
    mkdirSync(upstream)
    git(upstream, 'init', '-b', 'main')
    writeFileSync(path.join(upstream, 'fixture'), 'base')
    git(upstream, 'add', '.')
    git(upstream, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', 'commit', '-m', 'base')
    git(root, 'clone', upstream, front)
    git(front, 'branch', '-m', 'archie-desktop')
    const before = git(front, 'rev-parse', 'HEAD')
    const run = url =>
      spawnSync(
        'bash',
        [script, '--worktree', front, '--upstream-url', url, '--state-dir', state, '--no-install', '--no-restart'],
        { encoding: 'utf8', env: { ...process.env, HOME: root } }
      )
    assert.equal(run(upstream).status, 0)
    assert.equal(JSON.parse(readFileSync(path.join(state, 'status.json'))).phase, 'done')
    assert.notEqual(run(path.join(root, 'missing')).status, 0)
    assert.equal(JSON.parse(readFileSync(path.join(state, 'status.json'))).phase, 'error')
    assert.equal(git(front, 'rev-parse', 'HEAD'), before)
    assert.equal(git(front, 'status', '--porcelain'), '')
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
