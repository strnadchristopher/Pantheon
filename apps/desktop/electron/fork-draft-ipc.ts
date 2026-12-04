import { app, BrowserWindow, ipcMain } from 'electron'
import path from 'node:path'

import type { ForkDraftOwner } from './fork-draft-record'
import { ForkDraftStore } from './fork-draft-store'

export function registerForkDrafts(log: (message: string) => void) {
  let store: ForkDraftStore | undefined
  const drafts = () => (store ??= new ForkDraftStore(path.join(app.getPath('userData'), 'composer-drafts')))

  ipcMain.on('hermes:fork-drafts:snapshot', event => {
    event.returnValue = null
    if (
      !event.senderFrame ||
      event.senderFrame !== event.sender.mainFrame ||
      !BrowserWindow.fromWebContents(event.sender)
    )
      return
    try {
      event.returnValue = drafts().snapshot()
    } catch (error) {
      log(`[fork-drafts] could not load drafts: ${(error as NodeJS.ErrnoException).code ?? 'invalid store'}`)
    }
  })

  ipcMain.on(
    'hermes:fork-drafts:write',
    (event, input: { key: string; text: string | null; owner?: ForkDraftOwner; legacyAt?: number }) => {
      event.returnValue = null
      if (
        !event.senderFrame ||
        event.senderFrame !== event.sender.mainFrame ||
        !BrowserWindow.fromWebContents(event.sender) ||
        !input ||
        typeof input.key !== 'string' ||
        (input.text !== null && typeof input.text !== 'string')
      )
        return
      try {
        const entry = drafts().write(input)
        event.returnValue = entry
        for (const window of BrowserWindow.getAllWindows()) {
          if (window.webContents !== event.sender) window.webContents.send('hermes:fork-drafts:changed', entry)
        }
      } catch (error) {
        log(`[fork-drafts] could not save draft: ${(error as NodeJS.ErrnoException).code ?? 'invalid store'}`)
      }
    }
  )
}
