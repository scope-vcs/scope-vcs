import type { RequestSummaryResponse } from '@/api/types.generated'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { Button } from '@/components/ui/button'
import { ChevronDown, GitMerge } from 'lucide-react'
import { RequestDisclosure } from './request-disclosure'

const SHOWN_FILES = 5

export function RequestMainConflicts({ request }: { request: RequestSummaryResponse }) {
  const { conflicts } = request.mergeability
  if (!conflicts) return null
  const files = `${conflicts.total} conflicting ${conflicts.total === 1 ? 'file' : 'files'}`
  const shown = conflicts.paths.slice(0, SHOWN_FILES)
  const more = conflicts.total - shown.length
  const canResolve = request.permissions.can_push_branch
  return (
    <RequestDisclosure
      label={files}
      renderTrigger={(props) => canResolve ? (
        <Button {...props} size="sm" type="button"><GitMerge aria-hidden /> Resolve conflicts</Button>
      ) : (
        <button {...props} className="request-check-toggle" type="button">{files} <ChevronDown aria-hidden /></button>
      )}
      renderPanel={() => (
        <div className="grid gap-2 [overflow-wrap:anywhere]">
          <ul className="font-mono text-xs leading-5">
            {shown.map((path) => <li key={path}>{path.replace(/^\//, '')}</li>)}
            {more > 0 && <li>and {more} more</li>}
          </ul>
          {canResolve && (
            <CopyableCodeBlock value={`scope request checkout --request ${request.id}\nscope request restack`} />
          )}
        </div>
      )}
    />
  )
}
