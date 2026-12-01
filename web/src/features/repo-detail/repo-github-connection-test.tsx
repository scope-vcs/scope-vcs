import type { GitHubConnectionTestResultResponse } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { CircleCheck, CircleX } from 'lucide-react'
import { CiStrip } from './repo-ci-ledger'

export function RepoGitHubConnectionTestResults({
  onDismiss,
  results,
}: {
  onDismiss: () => void
  results: GitHubConnectionTestResultResponse[]
}) {
  return (
    <CiStrip className="items-start">
      <ul aria-label="Connection test results" aria-live="polite" className="grid min-w-0 flex-1 gap-1">
        {results.map((result) => (
          <li className="flex gap-2 text-[13px] leading-5" key={result.step}>
            {result.passed
              ? <CircleCheck aria-label="Passed" className="mt-0.5 size-4 shrink-0 text-success-strong" />
              : <CircleX aria-label="Failed" className="mt-0.5 size-4 shrink-0 text-danger-strong" />}
            <span className={result.passed ? 'text-muted-foreground' : 'text-foreground'}>{result.message}</span>
          </li>
        ))}
      </ul>
      <Button className="h-7" onClick={onDismiss} size="sm" type="button" variant="ghost">Dismiss</Button>
    </CiStrip>
  )
}
