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

test('the merger syncs with the fork main before merging and publishes main plus the legacy mirror', async () => {
  const root = mkdtempSync(path.join(tmpdir(), 'fork-sync-'))
  const front = path.join(root, 'front')
  const upstream = path.join(root, 'upstream')
  const fork = path.join(root, 'fork.git')
  const other = path.join(root, 'other')
  const state = path.join(root, 'state')
  const git = async (cwd, ...args) =>
    (await exec('git', ['-c', 'core.hooksPath=/dev/null', '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', ...args], { cwd })).stdout.trim()
  const commit = async (cwd, file, text) => {
    writeFileSync(path.join(cwd, file), text)
    await git(cwd, 'add', '.')
    await git(cwd, 'commit', '-q', '-m', file)
    return git(cwd, 'rev-parse', 'HEAD')
  }
  const run = () =>
    exec('bash', [script, '--worktree', front, '--upstream-url', upstream, '--state-dir', state], {
      env: { ...process.env, HOME: root, HERMES_DESKTOP_FORK_URL: fork }
    })
  const phase = () => JSON.parse(readFileSync(path.join(state, 'status.json'))).phase
  const ref = async name => (await git(root, 'ls-remote', fork, `refs/heads/${name}`)).split('\t')[0]

  try {
    mkdirSync(upstream)
    await git(upstream, 'init', '-q', '-b', 'main')
    await commit(upstream, 'base', 'base')
    await git(root, 'clone', '-q', '--bare', upstream, fork)
    await git(root, 'clone', '-q', upstream, front)
    await git(front, 'branch', '-m', 'archie-desktop')

    // Another machine pushes to the fork's main: the merger fast-forwards and does not push.
    await git(root, 'clone', '-q', fork, other)
    const remote = await commit(other, 'readme', 'docs')
    await git(other, 'push', '-q', 'origin', 'HEAD:main')
    await run()
    assert.equal(phase(), 'done')
    assert.equal(await git(front, 'rev-parse', 'HEAD'), remote)
    assert.equal(await ref('main'), remote)

    // A local verified commit is published to main and the archie-desktop mirror.
    const local = await commit(front, 'merge', 'merged')
    await run()
    assert.equal(phase(), 'done')
    assert.equal(await ref('main'), local)
    assert.equal(await ref('archie-desktop'), local)

    // Divergence fails without moving either side.
    await git(other, 'pull', '-q', '--ff-only', 'origin', 'main')
    const theirs = await commit(other, 'theirs', 'theirs')
    await git(other, 'push', '-q', 'origin', 'HEAD:main')
    const ours = await commit(front, 'ours', 'ours')
    await assert.rejects(run())
    assert.equal(phase(), 'error')
    assert.equal(await git(front, 'rev-parse', 'HEAD'), ours)
    assert.equal(await ref('main'), theirs)
    assert.equal(await git(front, 'status', '--porcelain'), '')
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
