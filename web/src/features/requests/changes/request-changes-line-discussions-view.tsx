import type { ReviewFileDiff } from '@/api/types'
import type { RequestDiscussionLineRange } from '@/api/types.generated'
import type { ReviewDiffAnnotations } from '@/features/review/review-file-diff-drawer'
import { renderedDiffLines, reviewDiffSlotName } from '@/features/review/review-file-diff-lines'
import { resourceErrorMessage } from '@/lib/use-cached-resource'
import { Link } from '@tanstack/react-router'
import { ArrowRight } from 'lucide-react'
import { type ReactNode, useCallback, useMemo, useState } from 'react'
import { markDiscussionRead } from '@/routes/-request-discussion-actions'
import { useRequestState } from '../detail/request-state-context'
import { RequestDiscussionThread } from '../discussion/request-discussion-thread'
import { runRequestContentSubmission } from '../attachments/request-attachment-drafts'
import {
  canStartLineDiscussion,
  extendLineSelection,
  lineDiscussionAnchor,
  lineDiscussionDraftTarget,
  lineDiscussionSubject,
  lineDiscussionsForFile,
  lineRangeLabel,
  settleLineDiscussionDraft,
  type FileLineDiscussion,
  type LineDiscussionDraft,
  type LineDiscussionComparison,
  type PlacedLineDiscussion,
} from './request-changes-line-discussions'
import type { CreateDiscussionInput } from '../discussion/request-discussion-api'
import { RequestLineDiscussionComposer } from '../discussion/request-discussion-composer'
import type { RequestDiscussion, RequestDiscussionMutation } from '../discussion/request-discussion-types'

type RequestParams = { owner: string; repo: string; request_id: string }

export type CreateLineDiscussion = (input: CreateDiscussionInput) => Promise<RequestDiscussionMutation>

export function useLineDiscussionAnnotations({
  canCommentOnChange,
  comparison,
  createDiscussion,
  diff,
  discussions,
  onCreated,
  params,
}: {
  canCommentOnChange: boolean
  comparison: LineDiscussionComparison | null
  createDiscussion: CreateLineDiscussion
  diff: ReviewFileDiff | null
  discussions: RequestDiscussion[]
  onCreated: () => void
  params: RequestParams
}): ReviewDiffAnnotations | undefined {
  const comparisonKey = comparison ? JSON.stringify(comparison) : null
  const [draft, setDraft] = useState<LineDiscussionDraft | null>(null)
  const selection = draft && draft.key === comparisonKey ? draft : null
  const html = diff?.presentation.kind === 'html' ? diff.presentation.html : null
  const rendered = useMemo(() => html === null ? null : renderedDiffLines(html), [html])
  const { fileLevel, placed } = useMemo(
    () => comparison
      ? lineDiscussionsForFile(discussions, comparison, rendered)
      : { fileLevel: [], placed: [] },
    [comparison, discussions, rendered],
  )
  const selectable = Boolean(comparison && html !== null && canCommentOnChange && canStartLineDiscussion(comparison.mode))
  const onSelectLine = useCallback((line: { side: RequestDiscussionLineRange['side']; line: number }, extend: boolean) => {
    if (!comparisonKey) return
    setDraft((current) => ({
      error: null,
      key: comparisonKey,
      lines: extendLineSelection(current?.key === comparisonKey ? current.lines : null, line, extend),
    }))
  }, [comparisonKey])
  const submit = useCallback((lines: RequestDiscussionLineRange, body: string, submissionId: string) => {
    if (!comparison || !comparisonKey) return Promise.resolve(false)
    const submitted = { key: comparisonKey, lines }
    return runRequestContentSubmission(submissionId, async () => {
      try {
        await createDiscussion({
          ...params,
          anchor: lineDiscussionAnchor(comparison, lines),
          body_markdown: body,
          client_discussion_id: submissionId,
        })
      } catch (error) {
        const message = resourceErrorMessage(error, 'Discussion could not be posted.')
        setDraft((current) => settleLineDiscussionDraft(current, submitted, { error: message }))
        return false
      }
      setDraft((current) => settleLineDiscussionDraft(current, submitted, { posted: true }))
      onCreated()
      return true
    })
  }, [comparison, comparisonKey, createDiscussion, onCreated, params])

  return useMemo(() => {
    if (!comparison) return undefined
    const composer = selection && selectable ? {
      lines: selection.lines,
      node: (
        <RequestLineDiscussionComposer
          error={selection.error}
          label={lineRangeLabel(selection.lines)}
          onCancel={() => setDraft(null)}
          onSubmit={(body, submissionId) => submit(selection.lines, body, submissionId)}
          subject={lineDiscussionSubject(selection.lines)}
          target={lineDiscussionDraftTarget(comparison)}
        />
      ),
    } : null
    return {
      fileNotes: fileLevel.length ? <FileLineDiscussions discussions={fileLevel} onChanged={onCreated} params={params} /> : null,
      lines: lineSlots(placed, composer, params, onCreated),
      onSelectLine: selectable ? onSelectLine : undefined,
      selection: selection && selectable ? selection.lines : null,
    }
  }, [comparison, fileLevel, onCreated, onSelectLine, params, placed, selectable, selection, submit])
}

function lineSlots(
  placed: PlacedLineDiscussion[],
  composer: { lines: RequestDiscussionLineRange; node: ReactNode } | null,
  params: RequestParams,
  onChanged: () => void,
): ReviewDiffAnnotations['lines'] {
  const slots = new Map<string, { side: RequestDiscussionLineRange['side']; line: number; discussions: PlacedLineDiscussion[]; composer: ReactNode }>()
  const slotFor = (lines: RequestDiscussionLineRange) => {
    const line = { line: lines.end_line, side: lines.side }
    const key = reviewDiffSlotName(line)
    const slot = slots.get(key) ?? { ...line, composer: null, discussions: [] }
    slots.set(key, slot)
    return slot
  }
  for (const item of placed) slotFor(item.lines).discussions.push(item)
  if (composer) slotFor(composer.lines).composer = composer.node
  return [...slots.values()].map(({ composer: node, discussions, line, side }) => ({
    content: (
      <div className="space-y-2">
        {discussions.length ? (
          <ul aria-label={`Discussions on ${side} line ${line}`} className="divide-y divide-border">
            {discussions.map(({ discussion, lines }) => (
              <li key={discussion.id}>
                <LineDiscussionThread discussion={discussion} onChanged={onChanged} params={params}>
                  {lines.start_line === lines.end_line ? null : lineRangeLabel(lines)}
                </LineDiscussionThread>
              </li>
            ))}
          </ul>
        ) : null}
        {node}
      </div>
    ),
    line,
    side,
  }))
}

function FileLineDiscussions({
  discussions,
  onChanged,
  params,
}: {
  onChanged: () => void
  discussions: FileLineDiscussion[]
  params: RequestParams
}) {
  return (
    <ul aria-label="File discussions" className="divide-y divide-border border-b border-border px-3 py-2 text-xs">
      {discussions.map(({ discussion, lines }) => (
        <li key={discussion.id}>
          <LineDiscussionThread discussion={discussion} onChanged={onChanged} params={params}>
            {lines ? `${lineRangeLabel(lines)} not shown` : 'Outdated'}
          </LineDiscussionThread>
        </li>
      ))}
    </ul>
  )
}

function LineDiscussionThread({
  children,
  discussion,
  onChanged,
  params,
}: {
  children: ReactNode
  discussion: RequestDiscussion
  onChanged: () => void
  params: RequestParams
}) {
  const { state } = useRequestState()
  const [patched, setPatched] = useState<RequestDiscussion | null>(null)
  const latest = patched && patched.last_activity_position > discussion.last_activity_position ? patched : discussion
  const [expanded, setExpanded] = useState<boolean>()
  const [composerOpen, setComposerOpen] = useState(false)
  if (!state) return null

  return (
    <RequestDiscussionThread
      actor={state.viewer ?? { handle: 'Anonymous', id: 'anonymous' }}
      composerOpen={composerOpen}
      discussion={{ ...latest, expanded, initiallyResolved: latest.status === 'Resolved' }}
      onCloseComposer={() => setComposerOpen(false)}
      onExpandedChange={(_, next) => setExpanded(next)}
      onOpenComposer={() => setComposerOpen(true)}
      onMarkRead={state.viewer ? async (item) => {
        try {
          await markDiscussionRead({ data: {
            ...params,
            discussion_id: item.id,
            through_position: item.last_activity_position,
          } })
          onChanged()
        } catch {
          return
        }
      } : undefined}
      onPatch={(next) => {
        setPatched(next)
        onChanged()
      }}
      params={params}
      reference={(
        <Link
          className="inline-flex min-h-8 flex-wrap items-center gap-x-2 text-xs text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
          hash={`discussion-${discussion.id}`}
          params={{ owner: params.owner, repo: params.repo, requestId: params.request_id }}
          search={(current) => ({ discussion: discussion.id, view: current.view })}
          to="/$owner/$repo/requests/$requestId"
        >
          {children}
          Discussion <ArrowRight className="size-3.5" />
        </Link>
      )}
      request={state.detail.request}
    />
  )
}
