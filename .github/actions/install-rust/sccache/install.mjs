import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { appendFileSync, mkdtempSync, readFileSync } from 'node:fs'
import { join } from 'node:path'

const pin = JSON.parse(readFileSync('dev/tool-versions.json', 'utf8')).sccache
if (process.arch !== 'x64' || !['linux', 'win32'].includes(process.platform)) {
  throw new Error('No pinned sccache build for this runner')
}
const windows = process.platform === 'win32'
const target = windows ? 'x86_64-pc-windows-msvc' : 'x86_64-unknown-linux-musl'
const digest = windows ? pin.windowsMsvcSha256 : pin.linuxMuslSha256
const release = `sccache-v${pin.version}-${target}`
const url = `https://github.com/mozilla/sccache/releases/download/v${pin.version}/${release}.tar.gz`
const cwd = mkdtempSync(join(process.env.RUNNER_TEMP, 'sccache-bin-'))
const executable = join(cwd, release, windows ? 'sccache.exe' : 'sccache')

execFileSync('curl', [
  '--fail', '--location', '--silent', '--show-error', '--connect-timeout', '5',
  '--max-time', '20', '--retry', '1', '--retry-delay', '1', url, '--output', 'archive.tar.gz',
], { cwd, timeout: 45_000 })
const archive = readFileSync(join(cwd, 'archive.tar.gz'))
if (createHash('sha256').update(archive).digest('hex') !== digest) {
  throw new Error('sccache archive checksum mismatch')
}
execFileSync('tar', ['-xzf', 'archive.tar.gz'], { cwd, timeout: 10_000 })
execFileSync(executable, ['--version'], { stdio: 'inherit', timeout: 5_000 })
appendFileSync(process.env.GITHUB_STATE, `sccache=${executable}\n`)
appendFileSync(process.env.GITHUB_ENV, [
  `RUSTC_WRAPPER=${executable}`,
  'CARGO_INCREMENTAL=0',
  `SCCACHE_DIR=${process.env.CACHE_DIR}`,
  'SCCACHE_CACHE_SIZE=512M',
  'SCCACHE_IGNORE_SERVER_IO_ERROR=1',
  '',
].join('\n'))
