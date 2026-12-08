import { app, BrowserWindow } from 'electron'
import { writeFile } from 'node:fs/promises'
import { dirname, resolve } from 'node:path'

const [, , html, output] = process.argv
if (!html || !output) throw new Error('Expected swatches.html and an output PNG path')

app.commandLine.appendSwitch('disable-gpu')
app.commandLine.appendSwitch('force-device-scale-factor', '1')
app.commandLine.appendSwitch('ozone-platform', 'x11')
app.setPath('userData', resolve(dirname(output), 'profile'))
// Let Electron finish loading its ESM entrypoint before waiting for readiness.
app.whenReady().then(async () => {
  const window = new BrowserWindow({
    width: 1088,
    height: 320,
    useContentSize: true,
    // Capture on the isolated test display; a hidden X11 window can wait
    // indefinitely for its first compositor frame.
    show: true,
    webPreferences: { backgroundThrottling: false }
  })
  await window.loadFile(resolve(html))
  window.webContents.debugger.attach('1.3')
  const { data } = await window.webContents.debugger.sendCommand('Page.captureScreenshot', {
    format: 'png',
    fromSurface: true,
    captureBeyondViewport: false
  })
  await writeFile(output, Buffer.from(data, 'base64'))
  app.exit(0)
}).catch(error => {
  console.error(error)
  app.exit(1)
})
