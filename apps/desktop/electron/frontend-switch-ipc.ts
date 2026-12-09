import { dialog, ipcMain } from 'electron'
import { spawnSync } from 'node:child_process'
import os from 'node:os'
import path from 'node:path'

import {
  applyLauncher,
  type FrontendLayout,
  launchDetached,
  nativeExe,
  nativeInstalled,
  runNativeInstaller
} from './frontend-switch'
import { forkUpdatesEnabled } from './fork-update-ipc'

function layout(): FrontendLayout {
  const windows = process.platform === 'win32'
  const home = os.homedir()

  const data = windows
    ? process.env.LOCALAPPDATA || path.join(home, 'AppData', 'Local')
    : process.env.XDG_DATA_HOME || path.join(home, '.local/share')

  return { data, windows }
}

export function registerFrontendSwitch(options: { restartBlocked(): boolean; quit(): void }): void {
  if (!forkUpdatesEnabled) return

  ipcMain.handle('hermes:frontend:status', () => ({ nativeInstalled: nativeInstalled(layout()) }))

  ipcMain.handle('hermes:frontend:use-native', async () => {
    const where = layout()

    if (options.restartBlocked()) {
      throw new Error('Wait for active work to finish before switching apps.')
    }

    if (!nativeInstalled(where)) {
      const { response } = await dialog.showMessageBox({
        buttons: ['Install and switch', 'Cancel'],
        cancelId: 1,
        defaultId: 0,
        detail: 'It is downloaded from the latest Pantheon release and installed next to this app.',
        message: 'The native (GPUI) app is not installed.',
        type: 'question'
      })

      if (response !== 0) return false
      await runNativeInstaller(where.windows)
    }

    applyLauncher(where, 'native', () => {
      // shortcut.ps1 ships in the native release; it reads the preference file we just wrote.
      const script = path.join(path.dirname(nativeExe(where)), 'shortcut.ps1')

      const result = spawnSync(
        'powershell.exe',
        ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', script],
        {
          env: { ...process.env, PANTHEON_GPUI_ROOT: path.dirname(path.dirname(nativeExe(where))) },
          windowsHide: true
        }
      )

      if (result.status !== 0) throw new Error('Could not update the Pantheon shortcut.')
    })
    launchDetached(nativeExe(where))
    options.quit()

    return true
  })
}
