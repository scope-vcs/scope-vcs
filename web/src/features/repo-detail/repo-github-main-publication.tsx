import type { GitHubConnectionResponse } from '@/api/types.generated'
import { Switch } from '@/components/ui/switch'
import { useId } from 'react'
import { CiLedgerNote, CiLedgerRow } from './repo-ci-ledger'
import { githubMainPublicationView } from './repo-github-main-publication-model'
import { useSettingsAction } from './use-settings-action'

export function RepoGitHubMainPublication({
  github,
  setEnabled,
}: {
  github: GitHubConnectionResponse
  setEnabled: (enabled: boolean) => Promise<unknown>
}) {
  const { act, errorAlert, pending } = useSettingsAction<'publish'>()
  const blockedReasonId = useId()
  const view = githubMainPublicationView(github)
  if (!view) return null
  const { summary } = view
  return (
    <CiLedgerRow
      action={(
        <Switch
          aria-describedby={view.blockedReason ? blockedReasonId : undefined}
          aria-label="Publish main to GitHub"
          checked={view.enabled}
          disabled={pending !== null || view.blockedReason !== null}
          onCheckedChange={(enabled) =>
            void act('publish', 'Publishing could not change', () => setEnabled(enabled))}
          type="button"
        />
      )}
      label="Publish main"
      value={(
        <span aria-live="polite" className="flex min-w-0 items-center gap-2">
          {summary.commit && <span className="font-mono text-[12.5px] text-foreground">{summary.commit}</span>}
          <span className={summary.failed ? 'text-danger-strong' : undefined}>{summary.text}</span>
        </span>
      )}
    >
      {view.blockedReason && <CiLedgerNote id={blockedReasonId}>{view.blockedReason}</CiLedgerNote>}
      {view.attempt && (
        <CiLedgerNote role={view.attempt.failed ? 'alert' : undefined} tone={view.attempt.failed ? 'danger' : 'muted'}>
          {view.attempt.text}
        </CiLedgerNote>
      )}
      {errorAlert && <div className="col-span-full sm:col-start-2">{errorAlert}</div>}
    </CiLedgerRow>
  )
}
