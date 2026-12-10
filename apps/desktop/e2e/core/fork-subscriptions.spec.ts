import fs from 'node:fs'
import path from 'node:path'

import { expect, test } from '@playwright/test'

import { seedUiPreferences } from '../ui-preferences-seed'

import {
  coreAppEnv,
  createCoreSandbox,
  currentSessionId,
  launchCoreApp,
  recordWebSockets,
  routePrimaryWebSocket,
  sandboxProcesses,
  send,
  startTcpProxy,
  waitForInteractive,
  writeProviderHome
} from './harness'
import { startScriptedProvider } from './provider'

test('fork quota and the first composer picker after reconnect use the live session authority', async () => {
  test.skip(process.platform !== 'linux', 'the local quota fixture uses a POSIX launcher')
  const sandbox = createCoreSandbox('fork-subscriptions')

  const provider = await startScriptedProvider(
    ['mock-model', 'second-model'].map(id => ({ id, object: 'model', created: 0, owned_by: 'bonsai' }))
  )

  const env = coreAppEnv(sandbox)
  writeProviderHome(
    sandbox.hermesHome,
    provider.url,
    `fork_subscriptions:
  enabled: true
  accounts:
    antigravity-cli: {}
  switchboard:
    base_url: ${provider.url}/v1
    engines: [bonsai]
`
  )
  seedUiPreferences(sandbox.hermesHome, { 'hermes.desktop.interfaceMode.v1': 'simple' })

  // Stub the provider executable only. The real backend parses, ages and serializes its quota.
  const usage = {
    command: {
      data: {
        groups: [
          {
            label: 'Gemini Models',
            buckets: [
              { window: 'weekly', remaining_fraction: 0.37 },
              { window: '5h', remaining_fraction: 0.82 }
            ]
          }
        ]
      }
    }
  }

  fs.writeFileSync(path.join(sandbox.bin, 'agy'), `#!/bin/sh\nprintf '%s\\n' '${JSON.stringify(usage)}'\n`, {
    mode: 0o700
  })
  provider.script('U1-forkquota', [{ text: ['First fork reply'] }])
  provider.script('U2-forkquota', [{ text: ['Second fork reply'] }])

  let proxy: Awaited<ReturnType<typeof startTcpProxy>> | undefined

  try {
    const { app, page } = await launchCoreApp(env)
    const ws = recordWebSockets(page)

    try {
      await waitForInteractive(app, page)
      // A fresh install opens the welcome surface over the actual composer.
      // Dismiss it through its ordinary keyboard action, not DOM mutation.
      await expect(page.locator('[data-slot="discovery-splash"]')).toBeVisible()
      await page.keyboard.press('Escape')
      await expect(page.locator('[data-slot="discovery-splash"]')).toBeHidden()
      // Simple mode normally starts with the bar collapsed. The quota
      // rows must be available without the user opening the System menu.
      const status = page.locator('[data-slot="portal-status-bar-items"]')

      for (const label of ['Claude Max', 'OpenAI', 'Claude 1', 'Claude 2', 'Antigravity CLI']) {
        await expect(status.getByText(label, { exact: true })).toBeVisible()
      }

      await expect(status.getByText('82% / 37%', { exact: true })).toBeVisible()
      expect(ws.sent.some(frame => frame.method === 'fork.subscriptions')).toBe(true)

      const backendPort = Number(new URL(ws.sockets[0].url).port)
      proxy = await startTcpProxy(backendPort)
      await routePrimaryWebSocket(app, backendPort, proxy.port)
      await page.reload()
      await waitForInteractive(app, page)

      const pill = page.getByTestId('model-pill')
      const search = page.getByRole('textbox', { name: 'Search models' })
      const compactComposer = page.locator('[data-slot="composer-dock"][data-compact-composer]')
      await expect(compactComposer).toBeVisible()
      await expect(pill).toBeVisible()
      await page.screenshot({ path: test.info().outputPath('compact-model-picker.png') })
      await pill.click()
      await expect(search).toBeVisible()
      await page.getByRole('menuitem', { name: /Mock Model/i }).click()
      await send(page, 'U1-forkquota hello', 'Enter', ws)
      await expect(page.getByText('First fork reply', { exact: true })).toBeVisible()
      const session = await currentSessionId(page)
      expect(session).not.toBe('')

      const previousSockets = ws.sockets.length
      expect(proxy.dropAll()).toBeGreaterThan(0)
      await expect
        .poll(() =>
          ws.events.some(
            frame =>
              frame.socket >= previousSockets &&
              frame.type === 'gateway.ready' &&
              frame.payload?.session_authority === true
          )
        )
        .toBe(true)
      await waitForInteractive(app, page)

      await pill.click()
      await expect(search).toBeVisible()
      await expect(page.getByText('Local Inference (Archie)', { exact: true })).toBeVisible()
      await expect(page.getByRole('menuitem', { name: 'Edit models…' })).toHaveCount(0)
      await expect(page.getByRole('switch')).toHaveCount(0)
      const second = page.getByRole('menuitem', { name: /Second Model/i })
      await second.getByRole('button', { name: 'Add to favorites' }).click()
      await expect(page.getByText('Favorites', { exact: true })).toBeVisible()
      await page.screenshot({ path: test.info().outputPath('reconnected-favorites.png') })
      await second.click()
      await expect(pill).toContainText('Second Model')
      expect(await currentSessionId(page)).toBe(session)
      await expect
        .poll(() =>
          ws.sent.some(
            frame =>
              frame.method === 'session.mutate' &&
              frame.params?.operation === 'model' &&
              frame.params?.payload?.model === 'second-model' &&
              frame.params?.payload?.provider === 'fork-switchboard'
          )
        )
        .toBe(true)
      await send(page, 'U2-forkquota after the switch', 'Enter', ws)
      await expect(page.getByText('Second fork reply', { exact: true })).toBeVisible()
      await page.screenshot({ path: test.info().outputPath('same-session-next-turn.png') })
      expect(provider.completions.find(entry => entry.marker === 'U2-forkquota')?.body.model).toBe('second-model')
      expect(provider.completions).toHaveLength(2)
      expect(provider.completions.every(entry => !entry.authorizationPresent)).toBe(true)
    } finally {
      const logs = path.join(sandbox.hermesHome, 'logs')

      if (fs.existsSync(logs)) {fs.cpSync(logs, test.info().outputPath('backend-logs'), { recursive: true })}
      fs.writeFileSync(
        test.info().outputPath('wire.json'),
        JSON.stringify({ sent: ws.sent, events: ws.events, completions: provider.completions }, null, 2)
      )
      await app.close()
    }
  } finally {
    await proxy?.close()

    for (const proc of sandboxProcesses(sandbox)) {
      try {
        process.kill(proc.pid, 'SIGKILL')
      } catch {
        // Already stopped.
      }
    }

    await provider.close()
    sandbox.cleanup()
  }
})
