import type { GitHubConnectionDetailsResponse } from '@/api/types.generated'
import {
  AlertDialog, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { useState, type ReactNode } from 'react'
import { useRepoViews } from './repo-layout-context'
import { viewFiles } from './repo-member-permission-model'

export function GitHubSharing({
  canConfirm,
  connection,
  onConfirm,
  pending,
}: {
  canConfirm: boolean
  connection: GitHubConnectionDetailsResponse
  onConfirm: () => void
  pending: boolean
}) {
  const views = useRepoViews()
  const [review, setReview] = useState(false)
  const destination = connection.github_full_name
  const paused = !connection.public_confirmed && (!views.full || views.full !== views.anyone)
  if (!connection.public_on_github) {
    return (
      <p className="text-muted-foreground">
        People with access to {destination} can read changes and files sent from any view.
      </p>
    )
  }

  return (
    <div className="space-y-3">
      {connection.public_confirmed ? (
        <p className="text-warning-strong">
          Public sharing approved. Anyone can read everything Scope sends to {destination},
          including private requests and files from restricted views.
        </p>
      ) : (
        <p className="text-warning-strong">
          {destination} became public. Publishing <code>main</code> is off.
          {paused && ' Scope paused requests from every view until public sharing is approved.'}
          {' '}Files sent earlier may already be public.
          {!canConfirm && ' A maintainer who can change file visibility can approve public sharing.'}
        </p>
      )}
      <ul aria-label="Request sharing by view" className="space-y-1">
        {views.definitions.map((view) => (
          <li className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-3 py-1.5" key={view.id}>
            <div className="grid min-w-0 gap-x-4 sm:grid-cols-[var(--settings-label)_minmax(0,1fr)]">
              <span className="font-medium">{view.name}</span>
              <p className="text-[13px] text-muted-foreground">{viewFiles(view, views)}</p>
            </div>
            <span className={paused ? 'text-warning-strong' : 'text-muted-foreground'}>
              {paused ? 'Paused' : 'Eligible'}
            </span>
          </li>
        ))}
      </ul>
      {!connection.public_confirmed && canConfirm && (
        <>
          <Button disabled={pending} onClick={() => setReview(true)} size="sm" type="button">
            Review public sharing
          </Button>
          {review && (
            <GitHubChangeDialog
              confirm="Allow public sharing"
              destination={destination}
              onCancel={() => setReview(false)}
              onConfirm={() => {
                setReview(false)
                onConfirm()
              }}
            >
              Anyone can read changes and files Scope sends from all views, including private files and
              future requests. Copies may remain public after you disconnect. Publishing main stays off.
            </GitHubChangeDialog>
          )}
        </>
      )}
    </div>
  )
}

export function GitHubChangeDialog({
  children,
  confirm,
  destination,
  onCancel,
  onConfirm,
}: {
  children: ReactNode
  confirm: string
  destination: string
  onCancel: () => void
  onConfirm: () => void
}) {
  return (
    <AlertDialog open onOpenChange={(open) => { if (!open) onCancel() }}>
      <AlertDialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto [overflow-wrap:anywhere]">
        <AlertDialogHeader>
          <AlertDialogTitle>{confirm}?</AlertDialogTitle>
          <code className="text-sm">github.com/{destination}</code>
          <AlertDialogDescription>{children}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel size="sm">Cancel</AlertDialogCancel>
          <Button onClick={onConfirm} size="sm" type="button">{confirm}</Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
