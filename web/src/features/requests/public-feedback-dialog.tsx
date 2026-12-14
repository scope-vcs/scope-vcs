import type { ViewId } from '@/api/types.generated'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { markdownComponents } from '@/components/markdown-components'
import { SafeMarkdown } from '@/components/safe-markdown'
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
import { MessageSquarePlus } from 'lucide-react'
import { useState } from 'react'
import { feedbackCommand, feedbackDraft } from './feedback-command'

type FeedbackTarget = { repo: string; publicView: ViewId }

function focusPreview(heading: HTMLHeadingElement | null) {
  heading?.focus()
}

export function PublicFeedbackDialog({ repo, publicView }: FeedbackTarget) {
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button aria-label="Request public feedback" title="Request public feedback" className="h-8 min-w-0 gap-1.5 px-2 text-xs text-muted-foreground pointer-coarse:min-w-11" size="sm" type="button" variant="ghost">
          <MessageSquarePlus aria-hidden="true" />
          <span className="hidden @[15rem]:inline">Public feedback</span>
        </Button>
      </DialogTrigger>
      <DialogContent className="grid-cols-1">
        <FeedbackDraft publicView={publicView} repo={repo} />
      </DialogContent>
    </Dialog>
  )
}

function FeedbackDraft({ repo, publicView }: FeedbackTarget) {
  const [question, setQuestion] = useState('')
  const [body, setBody] = useState('')
  const [preview, setPreview] = useState(false)
  const { title, questionTooLong, bodyTooLong, canPreview } = feedbackDraft(question, body)

  return (
    <>
      <DialogHeader className="[overflow-wrap:anywhere]">
        <DialogDescription className="flex flex-wrap gap-x-2 text-xs">
          <span className="font-medium text-foreground">{repo}</span>
          <span>Public view · Anyone can read</span>
        </DialogDescription>
        <DialogTitle className="outline-none" ref={preview ? focusPreview : undefined} tabIndex={-1}>
          {preview ? title : 'What would you like someone to try?'}
        </DialogTitle>
      </DialogHeader>
      {preview ? (
        <>
          <SafeMarkdown
            className="min-w-0 leading-6 [overflow-wrap:anywhere] [&>:first-child]:mt-0 [&>:last-child]:mb-0"
            components={markdownComponents('compact')}
          >
            {body}
          </SafeMarkdown>
          <div className="grid min-w-0 grid-cols-1 gap-2 border-t border-border pt-4">
            <p className="text-sm text-muted-foreground">
              Nothing has been posted. Run this command in a POSIX shell to post your public request.
            </p>
            <CopyableCodeBlock
              className="[&_pre]:max-h-40 [&_pre]:overflow-y-auto"
              copyLabel="Copy feedback command"
              value={feedbackCommand(repo, publicView, title, body)}
            />
          </div>
          <Button className="justify-self-start" onClick={() => setPreview(false)} size="sm" type="button" variant="secondary">
            Edit request
          </Button>
        </>
      ) : (
        <form
          autoComplete="off"
          className="grid grid-cols-1 gap-4"
          onSubmit={(event) => {
            event.preventDefault()
            if (canPreview) setPreview(true)
          }}
        >
          <label className="grid gap-1.5 font-medium">
            Question
            <Input
              aria-invalid={questionTooLong}
              autoFocus
              className="font-normal"
              onChange={(event) => setQuestion(event.target.value)}
              placeholder="Can you try the setup?"
              required
              value={question}
            />
            {questionTooLong && (
              <span className="text-xs text-destructive" role="alert">Keep the question to 256 bytes or fewer.</span>
            )}
          </label>
          <label className="grid gap-1.5 font-medium">
            What to send back
            <textarea
              aria-invalid={bodyTooLong}
              className="min-h-24 w-full min-w-0 resize-y rounded-lg border border-input bg-secondary px-3 py-2 text-base font-normal shadow-[var(--shadow-card)] placeholder:text-muted-foreground focus-visible:border-ring focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring md:text-sm"
              onChange={(event) => setBody(event.target.value)}
              placeholder="Tell me where you got stuck and what you expected to happen."
              required
              rows={4}
              value={body}
            />
            {bodyTooLong && (
              <span className="text-xs text-destructive" role="alert">Shorten the text to fit in a CLI command.</span>
            )}
          </label>
          <p className="text-sm text-muted-foreground">
            This ask uses the existing public view. No files change visibility.
          </p>
          <Button className="sm:justify-self-end" disabled={!canPreview} size="sm" type="submit">
            Preview as contributor
          </Button>
        </form>
      )}
    </>
  )
}
