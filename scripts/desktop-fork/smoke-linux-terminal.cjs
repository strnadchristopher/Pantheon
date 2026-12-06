const assert = require('node:assert/strict')
const { lstatSync, statSync } = require('node:fs')
const { createRequire } = require('node:module')
const { join } = require('node:path')

assert.ok(process.versions.electron, 'use the Electron binary from the archive')
assert.equal(process.platform, 'linux')
assert.equal(process.arch, 'x64')

const root = process.argv[2]
const archivedDist = join(root, 'resources/app.asar/dist')
const unpackedDist = join(root, 'resources/app.asar.unpacked/dist')
const entry = join(archivedDist, 'electron-main.mjs')
assert.ok(statSync(entry).isFile())
const requireFromApp = createRequire(entry)
const packageDir = join(archivedDist, 'node_modules/node-pty')
assert.equal(requireFromApp.resolve('node-pty/package.json'), join(packageDir, 'package.json'))
const { spawn } = requireFromApp('node-pty')
const binding = Object.keys(requireFromApp.cache).find(file => file.endsWith('/pty.node'))
assert.ok(binding?.startsWith(packageDir + '/'), `unexpected node-pty binding: ${binding}`)
const relativeBinding = binding.slice(archivedDist.length + 1)
assert.ok(lstatSync(join(unpackedDist, relativeBinding)).isFile(), 'the loaded binding must be available to the ABI scan')

const terminal = spawn('/bin/sh', ['-c',
  'test -t 0 && test -t 1 && stty -echo && printf "pty-ready\\n" && ' +
  'IFS= read -r line && printf "pty-readback:%s\\n" "$line"'
], { cwd: root, env: { PATH: '/usr/bin:/bin', LC_ALL: 'C' }, cols: 80, rows: 24 })
let output = ''
let sent = false
terminal.onData(data => {
  output += data
  if (!sent && output.split(/\r?\n/).includes('pty-ready')) {
    sent = true
    terminal.write('hermes-fork-terminal\n')
  }
})
terminal.onExit(({ exitCode, signal }) => {
  assert.equal(exitCode, 0, `PTY shell failed (signal ${signal}): ${JSON.stringify(output)}`)
  assert.ok(output.split(/\r?\n/).includes('pty-readback:hermes-fork-terminal'), JSON.stringify(output))
  console.log(`Packaged Electron ${process.versions.electron} terminal passed spawn and readback with ${relativeBinding}`)
})
