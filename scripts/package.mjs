import { execFileSync } from 'node:child_process'
import {
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
} from 'node:fs'

const run = (file, ...args) => execFileSync(file, args, { stdio: 'inherit' })
const build = (...args) =>
  run(process.execPath, 'node_modules/@tauri-apps/cli/tauri.js', 'build', ...args)
const windows = process.platform === 'win32'

run(windows ? 'python' : 'python3', 'scripts/bundle-qemu.py')
if (process.platform === 'darwin') {
  const { minimumSystemVersion } = JSON.parse(readFileSync('src-tauri/qemu/manifest.json'))
  build(
    '--bundles',
    'app',
    '--config',
    JSON.stringify({ bundle: { macOS: { minimumSystemVersion } } }),
  )
  run('/bin/bash', 'scripts/package-macos.sh')
} else {
  build('--no-bundle')
  const release = 'target/release'
  const bundle = `${release}/bundle`
  mkdirSync(bundle, { recursive: true })
  const stage = mkdtempSync(`${bundle}/stage-`)
  try {
    const app = `${stage}/EtchForge`
    mkdirSync(app)
    const suffix = windows ? '.exe' : ''
    copyFileSync(
      `${release}/etchforge${suffix}`,
      `${app}/${windows ? 'EtchForge.exe' : 'etchforge'}`,
    )
    copyFileSync(`${release}/etchforge-qemu${suffix}`, `${app}/etchforge-qemu${suffix}`)
    cpSync('src-tauri/qemu', `${app}/qemu`, { recursive: true })
    if (windows) {
      if (existsSync(`${release}/WebView2Loader.dll`)) {
        copyFileSync(`${release}/WebView2Loader.dll`, `${app}/WebView2Loader.dll`)
      }
      // Git and MSYS2 may put GNU tar (without ZIP support) on PATH.
      run(
        `${process.env.SystemRoot}/System32/tar.exe`,
        '-acf',
        `${bundle}/EtchForge.zip`,
        '-C',
        stage,
        'EtchForge',
      )
    } else {
      run('tar', '-czf', `${bundle}/EtchForge.tar.gz`, '-C', stage, 'EtchForge')
    }
  } finally {
    rmSync(stage, { recursive: true, force: true })
  }
}
