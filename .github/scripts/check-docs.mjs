import { readFile } from 'node:fs/promises'
import path from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { repositoryFiles } from './repository-files.mjs'

export const maxAgentInstructionBytes = 512

const documentExtensions = new Set(['.adoc', '.markdown', '.md', '.mdx', '.rst'])
const agentInstructions = new Set(['AGENTS.md', 'CLAUDE.md'])
const repositoryHomepage = new Set(['README.html', 'README.md'])
const publishedNotices = new Set(['.github/SECURITY.md', 'media-worker/CODEC-NOTICE.md'])
const permittedPrefixes = ['legal/']

export function isDocument(file) {
  const normalized = file.replaceAll('\\', '/')
  if (agentInstructions.has(normalized)) return false
  if (repositoryHomepage.has(normalized)) return false
  if (publishedNotices.has(normalized)) return false
  if (permittedPrefixes.some((prefix) => normalized.startsWith(prefix))) return false
  const segments = normalized.split('/')
  if (segments[0] === 'docs') return true
  if (segments.includes('fixtures')) return false
  const basename = segments.at(-1)
  return documentExtensions.has(path.posix.extname(basename).toLowerCase())
    || /^readme(\.|$)/i.test(basename)
}

export function isOversizedAgentInstructions(contents) {
  return Buffer.byteLength(contents, 'utf8') > maxAgentInstructionBytes
}

async function main() {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..')
  const files = await repositoryFiles(root)
  const documents = files.filter(isDocument)
  if (documents.length > 0) {
    console.error('Documentation guardrail failed. Requests are the record of why; do not add documentation or skill files.')
    for (const file of documents) console.error(`  ${file}`)
    process.exitCode = 1
  }
  if (files.includes('AGENTS.md')) {
    const contents = await readFile(path.join(root, 'AGENTS.md'), 'utf8')
    const bytes = Buffer.byteLength(contents, 'utf8')
    if (isOversizedAgentInstructions(contents)) {
      console.error(`Agent instruction budget failed. AGENTS.md is ${bytes} bytes (max ${maxAgentInstructionBytes} bytes); convert rules into executable lints, types, or tests instead of prose.`)
      process.exitCode = 1
    }
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  await main()
}
