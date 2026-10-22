import os from 'node:os'

import { app, BrowserWindow, ipcMain } from 'electron'

import { installWalGlassThemeIpc } from './walglass-theme'

const runtime = installWalGlassThemeIpc({
  allWindows: () => BrowserWindow.getAllWindows(),
  homeDir: os.homedir(),
  ipcMain
})

app.once('will-quit', () => runtime.close())
