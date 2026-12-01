import type {
  GitHubConnectionResponse,
  GitHubReviewBotRequest,
} from '@/api/types.generated'
import { RelativeTimestamp } from '@/components/timestamp'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { LoaderCircle, Plus, X } from 'lucide-react'
import { useId, useState } from 'react'
import { CiLedgerRow, CiPill } from './repo-ci-ledger'
import {
  REVIEW_REQUEST_COMMENT_HINT,
  canListReviewBot,
  pasteReviewBotInput,
  reviewBotLogins,
  reviewBotsSummary,
  reviewBotsWithAdded,
  reviewRequestCommentDraft,
  skippedReviewsText,
  withListedReviewBot,
  withReviewBotRequired,
  withoutReviewBot,
} from './repo-review-bots-model'
import { useSettingsAction, type SettingsAction } from './use-settings-action'

type ReviewBotsActions = {
  saveBots: (bots: GitHubReviewBotRequest[]) => Promise<GitHubConnectionResponse>
  saveComment: (comment: string) => Promise<unknown>
  setPullRequests: (enabled: boolean) => Promise<unknown>
}

export function RepoReviewBots({ github, ...actions }: ReviewBotsActions & { github: GitHubConnectionResponse }) {
  const action = useSettingsAction<'toggle' | 'comment' | 'bots'>()
  const summary = reviewBotsSummary(github)
  return (
    <CiLedgerRow
      action={(
        <Dialog>
          <DialogTrigger asChild>
            <Button size="sm" type="button" variant="secondary">Configure</Button>
          </DialogTrigger>
          <DialogContent>
            <ReviewBotsEditor action={action} github={github} {...actions} />
          </DialogContent>
        </Dialog>
      )}
      label="Review bots"
      value={(
        <>
          <CiPill variant={summary.pullRequests ? 'success' : 'neutral'}>
            {summary.pullRequests ? 'PRs on' : 'PRs off'}
          </CiPill>
          <span>{summary.bots}</span>
          {summary.skipped > 0 && <CiPill variant="warning">{summary.skipped} skipped</CiPill>}
        </>
      )}
    />
  )
}

function ReviewBotsEditor({
  action,
  github,
  saveBots,
  saveComment,
  setPullRequests,
}: ReviewBotsActions & {
  action: SettingsAction<'toggle' | 'comment' | 'bots'>
  github: GitHubConnectionResponse
}) {
  const { act, errorAlert, pending } = action
  const [addDraft, setAddDraft] = useState('')
  const [problem, setProblem] = useState<string | null>(null)
  const switchId = useId()
  const addId = useId()
  const problemId = useId()
  const bots = github.review_bots
  const enabled = github.connection?.open_review_bot_pull_requests === true
  const canAdd = canListReviewBot(bots)
  const hasDraftLogins = reviewBotLogins(addDraft).length > 0
  const busy = pending !== null

  const updateBots = (next: GitHubReviewBotRequest[], after?: () => void) =>
    act('bots', 'Review bots were not saved', async () => {
      await saveBots(next)
      after?.()
    })

  function addBots() {
    const result = reviewBotsWithAdded(bots, addDraft)
    setProblem(result.problem)
    if (result.bots) void updateBots(result.bots, () => setAddDraft(''))
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle>Review bots</DialogTitle>
        <DialogDescription>
          Scope imports GitHub reviews from these bots and from GitHub users who can write to the
          repository. A required bot must finish reviewing the latest commit before a request merges.
        </DialogDescription>
      </DialogHeader>
      <div className="divide-y divide-border">
        <div className="flex items-start justify-between gap-3 pb-4">
          <div className="min-w-0">
            <label className="font-medium leading-5" htmlFor={switchId}>Open pull requests for review bots</label>
            <p className="leading-5 text-muted-foreground">
              Scope opens a GitHub pull request for each submitted full-view request so review bots on
              GitHub review it, and closes it when the request ends.
            </p>
          </div>
          <Switch
            checked={enabled}
            disabled={busy}
            id={switchId}
            onCheckedChange={(checked) =>
              void act('toggle', 'The setting was not saved', () => setPullRequests(checked))}
          />
        </div>
        <ReviewRequestComment
          busy={busy}
          key={github.connection?.review_request_comment ?? ''}
          pending={pending === 'comment'}
          save={(comment) => void act('comment', 'The comment was not saved', () => saveComment(comment))}
          saved={github.connection?.review_request_comment ?? null}
        />
        <div className="grid gap-2 py-4">
          <div className="font-medium leading-5" id={`${addId}-listed`}>Listed bots</div>
          {!enabled && (
            <p className="leading-5 text-muted-foreground">
              Required bots hold merges only while Open pull requests for review bots is on.
            </p>
          )}
          {bots.length ? (
            <ul aria-labelledby={`${addId}-listed`} className="divide-y divide-border rounded-lg border border-border bg-background">
              {bots.map((bot) => (
                <li className="flex flex-wrap items-center gap-x-3 gap-y-1 py-1.5 pr-1.5 pl-3" key={bot.login}>
                  <span className="min-w-0 flex-1 break-words font-mono text-[13px] leading-5 [overflow-wrap:anywhere]">{bot.login}</span>
                  <label className="flex min-h-8 cursor-pointer items-center gap-1.5 text-xs text-muted-foreground">
                    <input
                      aria-label={`Require ${bot.login}`}
                      checked={bot.required}
                      className="size-4 shrink-0 accent-primary"
                      disabled={busy}
                      onChange={(event) => void updateBots(withReviewBotRequired(bots, bot.login, event.target.checked))}
                      type="checkbox"
                    />
                    <span aria-hidden="true">Required</span>
                  </label>
                  <Button
                    aria-label={`Remove ${bot.login}`}
                    disabled={busy}
                    onClick={() => void updateBots(withoutReviewBot(bots, bot.login))}
                    size="icon-sm"
                    type="button"
                    variant="ghost"
                  >
                    <X className="size-3.5" />
                  </Button>
                </li>
              ))}
            </ul>
          ) : (
            <p className="rounded-lg border border-border bg-background px-3 py-2 leading-5 text-muted-foreground">
              No review bots listed.
            </p>
          )}
          <form
            className="flex gap-2"
            onSubmit={(event) => {
              event.preventDefault()
              if (hasDraftLogins && !busy) addBots()
            }}
          >
            <Input
              aria-describedby={problem ? problemId : undefined}
              aria-invalid={problem ? true : undefined}
              aria-label="Add review bots"
              className="h-8 min-w-0 font-mono text-[13px] md:text-[13px]"
              disabled={busy || !canAdd}
              onChange={(event) => {
                setAddDraft(event.target.value)
                setProblem(null)
              }}
              onPaste={(event) => {
                const pasted = event.clipboardData.getData('text')
                if (!/[\r\n]/.test(pasted)) return
                event.preventDefault()
                const input = event.currentTarget
                setAddDraft(pasteReviewBotInput(
                  addDraft,
                  input.selectionStart ?? addDraft.length,
                  input.selectionEnd ?? addDraft.length,
                  pasted,
                ))
                setProblem(null)
              }}
              placeholder="greptile-apps[bot]"
              spellCheck={false}
              value={addDraft}
            />
            <Button disabled={busy || !canAdd || !hasDraftLogins} size="sm" type="submit" variant="secondary">
              {pending === 'bots' ? <LoaderCircle className="size-3.5 animate-spin" /> : <Plus className="size-3.5" />}
              <span>Add</span>
            </Button>
          </form>
          {problem && (
            <p className="leading-5 text-destructive" id={problemId} role="alert">{problem}</p>
          )}
        </div>
        {github.unlisted_review_bots.length > 0 && (
          <div className="grid gap-2 pt-4">
            <div>
              <div className="font-medium leading-5" id={`${addId}-unlisted`}>Not listed</div>
              <p className="leading-5 text-muted-foreground">
                These bots reviewed pull requests, and Scope skipped their reviews. Listing a bot imports
                its reviews on open requests.
              </p>
            </div>
            <ul aria-labelledby={`${addId}-unlisted`} className="divide-y divide-border rounded-lg border border-border bg-background">
              {github.unlisted_review_bots.map((bot) => (
                <li className="flex items-center gap-3 py-1.5 pr-1.5 pl-3" key={bot.login}>
                  <div className="min-w-0 flex-1">
                    <p className="break-words font-mono text-[13px] leading-5 [overflow-wrap:anywhere]">{bot.login}</p>
                    <p className="text-xs leading-5 text-muted-foreground">
                      {skippedReviewsText(bot)}, most recently <RelativeTimestamp value={bot.last_skipped_at_unix} />
                    </p>
                  </div>
                  <Button
                    aria-label={`List ${bot.login}`}
                    disabled={busy || !canAdd}
                    onClick={() => void updateBots(withListedReviewBot(bots, bot.login))}
                    size="sm"
                    type="button"
                    variant="secondary"
                  >
                    List
                  </Button>
                </li>
              ))}
            </ul>
          </div>
        )}
      </div>
      {errorAlert}
    </>
  )
}

function ReviewRequestComment({
  busy,
  pending,
  save,
  saved,
}: {
  busy: boolean
  pending: boolean
  save: (comment: string) => void
  saved: string | null
}) {
  const [draft, setDraft] = useState(saved ?? '')
  const commentId = useId()
  const hintId = useId()
  const comment = reviewRequestCommentDraft(draft, saved)
  const canSave = comment.changed && !comment.tooLong && !busy
  return (
    <form
      className="grid gap-2 py-4"
      onSubmit={(event) => {
        event.preventDefault()
        if (canSave) save(draft)
      }}
    >
      <div>
        <label className="font-medium leading-5" htmlFor={commentId}>Review request comment</label>
        <p className="leading-5 text-muted-foreground" id={hintId}>
          Scope posts this on the pull request when it opens it and after each new push; leave it empty
          to post nothing.
        </p>
      </div>
      <div className="flex gap-2">
        <Input
          aria-describedby={hintId}
          aria-invalid={comment.tooLong}
          className="h-8 min-w-0 flex-1"
          disabled={busy}
          id={commentId}
          onChange={(event) => setDraft(event.target.value)}
          placeholder="No comment"
          value={draft}
        />
        <Button disabled={!canSave} size="sm" type="submit" variant="secondary">
          {pending && <LoaderCircle className="size-3.5 animate-spin" />}
          <span>Save</span>
        </Button>
      </div>
      {comment.tooLong && <p className="leading-5 text-danger-strong">{REVIEW_REQUEST_COMMENT_HINT}</p>}
    </form>
  )
}
