import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'

const run = (file, ...args) => execFileSync(file, args, { stdio: 'inherit' })
const { minimumSystemVersion } = JSON.parse(readFileSync('src-tauri/qemu/manifest.json'))
const args = [
  'build',
  '--bundles',
  { darwin: 'app', win32: 'nsis', linux: 'deb' }[process.platform],
]
if (process.platform === 'darwin') {
  args.push('--config', JSON.stringify({ bundle: { macOS: { minimumSystemVersion } } }))
}
run(process.execPath, 'node_modules/@tauri-apps/cli/tauri.js', ...args)
if (process.platform === 'darwin') run('/bin/bash', 'scripts/package-macos.sh')
