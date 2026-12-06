import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'

import { _electron, expect, test } from '@playwright/test'

import { composer, coreAppEnv, createCoreSandbox, waitForInteractive, writeProviderHome } from './core/harness'
import { startScriptedProvider } from './core/provider'
import { CLASSIC_SHELL, seedUiPreferences } from './ui-preferences-seed'

// Network test against the published GitHub release. Opt-in: FORK_REAL_FEED=1.
const shots = process.env.FORK_SHOTS || '/home/christopher/.hermes/cache/fork-releases-run/shots'
const feed = 'https://github.com/strnadchristopher/hermes-agent/releases/latest/download/latest.json'

test.skip(process.env.FORK_REAL_FEED !== '1' || process.platform !== 'linux', 'opt-in real-feed test')
test.setTimeout(600_000)

test('a packaged older build updates from the real fork release and restarts into it', async () => {
  fs.mkdirSync(shots, { recursive: true })
  const sandbox = createCoreSandbox('fork-real-update')
  const provider = await startScriptedProvider()
  writeProviderHome(sandbox.hermesHome, provider.url)
  seedUiPreferences(sandbox.hermesHome, CLASSIC_SHELL)
  const env = { ...coreAppEnv(sandbox), HERMES_DESKTOP_SKIP_QUIT_CONFIRM: '1' }

  const latest = await (await fetch(feed)).json()
  const asset = latest.assets['linux-x64']
  const root = path.join(sandbox.home, '.local/share/hermes-desktop-fork')
  const old = path.join(root, 'releases', 'build-old')
  fs.mkdirSync(old, { recursive: true })
  // FORK_OLD_BUILD: a locally packed linux-unpacked tree carrying the code under test.
  if (process.env.FORK_OLD_BUILD) {
    execFileSync('cp', ['-a', `${process.env.FORK_OLD_BUILD}/.`, old])
  } else {
    const tarball = path.join(sandbox.root, asset.name)
    fs.writeFileSync(tarball, Buffer.from(await (await fetch(asset.url)).arrayBuffer()))
    execFileSync('tar', ['-xzf', tarball, '-C', old])
    fs.rmSync(tarball)
  }
  const identity = path.join(old, 'resources', 'fork-build.json')
  fs.writeFileSync(
    identity,
    JSON.stringify({ buildId: '20260101.0000-000000000000', commit: '0'.repeat(40), builtAt: '2026-01-01T00:00:00Z' })
  )
  fs.symlinkSync(old, path.join(root, 'current'))

  const app = await _electron.launch({
    executablePath: path.join(root, 'current', 'Hermes'),
    args: ['--disable-gpu', '--no-sandbox'],
    env
  })
  const appLog: string[] = []
  const grab = (c: Buffer) => appLog.push(...c.toString('utf8').split('\n').filter(l => /fork|update/i.test(l)))
  app.process().stdout?.on('data', grab)
  app.process().stderr?.on('data', grab)
  const page = await app.firstWindow()
  await waitForInteractive(app, page)
  // Something unsent in a new chat must come back after the update restart.
  await page.keyboard.press('Control+n')
  await composer(page).click()
  await page.keyboard.type('Unsent text across the update restart')

  const update = page.getByRole('button', { name: 'Update available' })
  await expect(update).toBeVisible({ timeout: 60_000 })
  await page.screenshot({ path: `${shots}/real-update-available.png` })
  await update.click()
  const restart = page.getByRole('button', { name: 'Restart to finish updating' })
  await expect(restart).toBeVisible({ timeout: 300_000 }).catch(error => {
    const log = fs.readFileSync(path.join(sandbox.hermesHome, 'logs', 'desktop.log'), 'utf8')
    console.log('APPLOG ' + log.split('\n').filter(l => /fork|updat/i.test(l)).slice(-30).join('\nAPPLOG '))
    throw error
  })
  await page.screenshot({ path: `${shots}/real-update-ready.png` })
  const installed = fs.realpathSync(path.join(root, 'current'))
  expect(installed).toBe(path.join(root, 'releases', latest.buildId))
  expect(JSON.parse(fs.readFileSync(path.join(installed, 'resources', 'fork-build.json'), 'utf8')).buildId).toBe(
    latest.buildId
  )

  const exited = new Promise(resolve => app.process().once('exit', resolve))
  const started = Date.now()
  await restart.click()
  await exited
  // The relaunched app is detached from Playwright: find it by its install path.
  const exe = path.join(installed, 'Hermes')
  let pid = ''
  for (let i = 0; i < 60 && !pid; i++) {
    await new Promise(r => setTimeout(r, 500))
    try {
      pid = execFileSync('pgrep', ['-f', '-o', `^${exe}`]).toString().trim()
    } catch {
      // The next poll can observe the launched process.
    }
  }
  console.log(`RESTART relaunched pid=${pid} after ${Date.now() - started}ms`)
  expect(pid).not.toBe('')
  try {
    // Attach to the relaunched app and confirm the draft survived.
    const port = 9400 + (process.pid % 400)
    execFileSync('kill', ['-TERM', pid])
    await new Promise(r => setTimeout(r, 3000))
    const again = await _electron.launch({
      executablePath: path.join(root, 'current', 'Hermes'),
      args: ['--disable-gpu', '--no-sandbox', `--remote-debugging-port=${port}`],
      env
    })
    const p2 = await again.firstWindow()
    await waitForInteractive(again, p2)
    await expect(
      p2.locator('[data-slot="row-button"]').filter({ hasText: 'Unsent text across the update restart' })
    ).toHaveCount(1, { timeout: 15_000 })
    await expect(p2.getByRole('button', { name: 'Update available' })).toHaveCount(0)
    await p2.screenshot({ path: `${shots}/real-update-after-restart.png` })
    await again.close()
  } finally {
    try {
      execFileSync('pkill', ['-f', `^${root}`])
    } catch {
      // The fixture process may already have exited.
    }
    await provider.close?.()
  }
})
