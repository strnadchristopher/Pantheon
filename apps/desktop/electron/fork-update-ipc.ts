import { app, BrowserWindow, ipcMain, shell } from 'electron'
import { mkdirSync, realpathSync, renameSync, rmSync } from 'node:fs'
import os from 'node:os'
import path from 'node:path'

import { type ForkPlatform } from './fork-release-manifest'
import { forkLaunchArgs, ForkUpdater } from './fork-update'

export const forkUpdatesEnabled = process.arch === 'x64' && ['linux', 'win32'].includes(process.platform)

function stableDirectory(directory: string): string {
  try {
    return realpathSync.native(directory)
  } catch {
    return directory
  }
}

// Keep this process reading its own renderer while the current path is
// already pointing at the next app, including launches through NTFS junctions.
export function forkAppPath(appPath: string): string {
  if (!forkUpdatesEnabled || path.basename(appPath) !== 'app.asar') return appPath
  return path.join(stableDirectory(path.dirname(appPath)), 'app.asar')
}

function shortcutArgument(arg: string): string {
  return `"${arg.replace(/(\\*)"/g, '$1$1\\"').replace(/\\+$/, '$&$&')}"`
}

export function registerForkUpdate(options: {
  restartBlocked(): boolean
  restart(target: { execPath: string; args: string[] }): void
  log(message: string): void
}): ForkUpdater | undefined {
  if (!forkUpdatesEnabled) return
  const platform = process.platform as ForkPlatform
  const home = os.homedir()
  const localAppData = process.env.LOCALAPPDATA || path.join(home, 'AppData', 'Local')
  const root =
    platform === 'win32' ? path.join(localAppData, 'Hermes-Fork') : path.join(home, '.local/share/hermes-desktop-fork')
  const argv = process.defaultApp ? [process.argv[0]!, ...process.argv.slice(2)] : process.argv
  const updater = new ForkUpdater({
    platform,
    home,
    root,
    resources: stableDirectory(process.resourcesPath),
    argv,
    feed: process.env.HERMES_FORK_UPDATE_FEED,
    restart: options.restart,
    restartBlocked: options.restartBlocked,
    log: error => options.log(`[fork-update] ${String(error)}`),
    publish: status => {
      for (const window of BrowserWindow.getAllWindows()) {
        window.webContents.send('hermes:fork-update:status', status)
      }
    },
    writeShortcut:
      platform === 'win32'
        ? () => {
            const directory = path.join(app.getPath('appData'), 'Microsoft', 'Windows', 'Start Menu', 'Programs')
            mkdirSync(directory, { recursive: true })
            const target = path.join(root, 'current', 'Hermes.exe')
            const args = forkLaunchArgs(argv.slice(1)).map(shortcutArgument).join(' ')
            const candidate = path.join(directory, `.Hermes-${process.pid}.lnk`)
            try {
              if (!shell.writeShortcutLink(candidate, 'create', { target, args, cwd: path.dirname(target) })) {
                throw new Error('Could not write the Hermes Start Menu shortcut.')
              }
              renameSync(candidate, path.join(directory, 'Hermes.lnk'))
            } finally {
              rmSync(candidate, { force: true })
            }
          }
        : undefined
  })
  ipcMain.handle('hermes:fork-update:status', () => updater.status())
  ipcMain.handle('hermes:fork-update:act', () => updater.act())
  ipcMain.handle('hermes:fork-update:check', () => updater.check())
  void app.whenReady().then(() => updater.startPolling())
  app.once('will-quit', () => updater.close())
  return updater
}
