import { spawnSync } from 'node:child_process'
import { appendFileSync } from 'node:fs'

if (process.env.STATE_sccache) {
  const result = spawnSync(process.env.STATE_sccache, ['--show-stats'], { encoding: 'utf8', timeout: 5_000 })
  if (result.status === 0) {
    console.log(result.stdout)
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `### sccache\n\n\`\`\`\n${result.stdout}\n\`\`\`\n`)
  } else {
    console.warn('::warning::Could not read sccache statistics')
  }
}
