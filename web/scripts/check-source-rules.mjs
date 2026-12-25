import { readFile, readdir } from 'node:fs/promises'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { conventionViolations } from './conventions.mjs'
import { pageStateViolations } from './page-state-boundary.mjs'
import { resourceBoundaryViolations } from './resource-boundary.mjs'

const root = fileURLToPath(new URL('../', import.meta.url))
const violations = []
for (const file of await readdir(path.join(root, 'src'), { recursive: true })) {
  const relative = `src/${file.replaceAll('\\', '/')}`
  const checkResources = /\.[jt]sx?$/.test(relative) && !/(\.(d|generated|gen|test)|-test-fixtures)\.[jt]sx?$/.test(relative)
  const checkConventions = relative.endsWith('.tsx') && (relative.startsWith('src/routes/') || relative.startsWith('src/features/'))
  if (!checkResources && !checkConventions) continue
  const source = await readFile(path.join(root, 'src', file), 'utf8')
  if (checkResources) violations.push(...resourceBoundaryViolations(relative, source), ...pageStateViolations(relative, source))
  if (checkConventions) violations.push(...conventionViolations(relative, source))
}
if (violations.length) {
  console.error(violations.join('\n'))
  process.exitCode = 1
}
