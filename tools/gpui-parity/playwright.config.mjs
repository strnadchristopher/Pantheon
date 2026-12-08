import path from 'node:path'

if (!process.env.PARITY_PRIVATE || !process.env.PARITY_OUTPUT || !process.env.DISPLAY ||
    !process.env.DBUS_SESSION_BUS_ADDRESS) {
  throw new Error('Use run.py to create a private parity display and profile')
}

export default {
  testDir: '.',
  testMatch: 'reference.spec.ts',
  timeout: 240_000,
  expect: { timeout: 20_000 },
  retries: 0,
  maxFailures: 1,
  workers: 1,
  forbidOnly: true,
  reporter: 'list',
  outputDir: path.join(process.env.PARITY_PRIVATE, 'playwright')
}
