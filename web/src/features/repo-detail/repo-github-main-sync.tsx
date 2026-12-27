import type { GitHubConnectionResponse, GitHubMainSyncResponse } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { Switch } from '@/components/ui/switch'
import { formatUnixMonthDay } from '@/lib/date-format'
import { Link } from '@tanstack/react-router'
import { LoaderCircle } from 'lucide-react'
import { useId, useState } from 'react'
import { CiLedgerNote, CiLedgerRow } from './repo-ci-ledger'
import { mainPublicationBlock } from './repo-github-main-model'
import { GitHubChangeDialog } from './repo-github-sharing'
import { useSettingsAction } from './use-settings-action'

export function RepoGitHubMainSync({
  github,
  setEnabled,
}: {
  github: GitHubConnectionResponse
  setEnabled: (enabled: boolean) => Promise<unknown>
}) {
  const { act, errorAlert, pending } = useSettingsAction<'switch' | 'retry'>()
  const [review, setReview] = useState(false)
  const blockedReasonId = useId()
  const connection = github.connection
  if (!connection) return null
  const sync = connection.main_sync
  const publishes = connection.main_publication.enabled
  const blockedReason = sync ? null : mainPublicationBlock(github)
  const change = (enabled: boolean) =>
    void act('switch', 'Syncing could not change', () => setEnabled(enabled))
  const paused = sync?.state === 'failed'
  return (
    <CiLedgerRow
      action={(
        <Switch
          aria-describedby={blockedReason ? blockedReasonId : undefined}
          aria-label="Bring changes from GitHub main into Scope"
          checked={sync !== null}
          disabled={pending !== null || blockedReason !== null}
          onCheckedChange={(enabled) => {
            if (enabled && !publishes && connection.public_on_github) setReview(true)
            else change(enabled)
          }}
          type="button"
        />
      )}
      label="Bring in GitHub main"
      value={<span aria-live="polite" className={paused ? 'text-danger-strong' : undefined}>{syncSummary(sync)}</span>}
    >
      {review && (
        <GitHubChangeDialog
          confirm="Sync main publicly"
          destination={connection.github_full_name}
          onCancel={() => setReview(false)}
          onConfirm={() => {
            setReview(false)
            change(true)
          }}
        >
          Syncing also publishes main. Anyone can read every file published from main, including private
          files. Turning this off later does not remove existing copies.
        </GitHubChangeDialog>
      )}
      {blockedReason && <CiLedgerNote id={blockedReasonId}>{blockedReason}</CiLedgerNote>}
      {sync?.error && (
        <CiLedgerNote role={paused ? 'alert' : undefined} tone={paused ? 'danger' : 'muted'}>{sync.error}</CiLedgerNote>
      )}
      {paused && (
        <div className="col-span-full sm:col-start-2">
          {sync.conflict_request_id ? (
            <Button asChild size="sm" variant="secondary">
              <Link
                from="/$owner/$repo/settings"
                params={(current) => ({ ...current, requestId: sync.conflict_request_id ?? '' })}
                to="/$owner/$repo/requests/$requestId"
              >
                Resolve conflict
              </Link>
            </Button>
          ) : (
            <Button
              disabled={pending !== null}
              onClick={() => void act('retry', 'Syncing could not restart', () => setEnabled(true))}
              size="sm"
              type="button"
              variant="secondary"
            >
              {pending === 'retry' && <LoaderCircle className="size-3.5 animate-spin" />}
              Sync again
            </Button>
          )}
        </div>
      )}
      {errorAlert && <div className="col-span-full sm:col-start-2">{errorAlert}</div>}
    </CiLedgerRow>
  )
}

function syncSummary(sync: GitHubMainSyncResponse | null) {
  if (!sync) return 'Off'
  if (sync.state === 'failed') return 'Paused'
  if (sync.state !== 'succeeded') return 'Syncing'
  return sync.finished_at_unix ? `Synced ${formatUnixMonthDay(sync.finished_at_unix, false)}` : 'On'
}
