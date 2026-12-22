import type {
  RequestAttachmentDerivativeKind,
  RequestAttachmentResponse,
} from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { PopOut } from '@/components/ui/pop-out'
import { formatBytes } from '@/lib/format-bytes'
import { cn } from '@/lib/utils'
import { resourceErrorMessage } from '@/lib/use-cached-resource'
import { useClerk } from '@clerk/tanstack-react-start'
import { CircleAlert, Download, ImageIcon, LoaderCircle, Maximize2, Play, RotateCcw, X } from 'lucide-react'
import { type CSSProperties, type ReactNode, useCallback, useEffect, useRef, useState } from 'react'
import { repoResourceKey } from '../../repo-detail/repo-resource'
import { useRequestAttachments } from './request-attachment-context'
import {
  requestAttachmentResource,
  requestAttachmentResourceIdentity,
} from './request-attachment-resource'
import type { RequestParams } from '@/api/types'

const SESSION_REFRESH_COOLDOWN_MS = 60_000

export function RequestAttachmentMedia({
  attachmentId,
  expanded = false,
  label,
  priority = false,
}: {
  attachmentId: string
  expanded?: boolean
  label: string
  priority?: boolean
}) {
  const environment = useRequestAttachments()
  const attachment = environment.attachments.get(attachmentId)
  if (!attachment) {
    return (
      <AttachmentStatus icon={<LoaderCircle className="animate-spin" />}>
        {environment.attachmentsError ?? (environment.attachmentsLoading
          ? `Loading ${label || 'attachment'}…`
          : 'This attachment is unavailable.')}
      </AttachmentStatus>
    )
  }
  if (attachment.state !== 'Ready') {
    return <AttachmentNotReady attachment={attachment} />
  }
  const mediaKey = repoResourceKey(environment.accessScope, attachment.id)
  return <ReadyAttachment attachment={attachment} expanded={expanded} key={mediaKey} label={label} priority={priority} />
}

function ReadyAttachment({
  attachment,
  expanded,
  label,
  priority,
}: {
  attachment: RequestAttachmentResponse
  expanded: boolean
  label: string
  priority: boolean
}) {
  const [open, setOpen] = useState(false)
  const [enlarged, setEnlarged] = useState(false)
  const [failed, setFailed] = useState(false)
  const { attempt, handleError, retry } = useMediaSessionRetry(() => setFailed(false), () => setFailed(true))
  const video = attachment.kind === 'Video'
  const { derivative, url: preview } = useAttachmentDerivative(attachment, video ? 'VideoPoster' : 'ImagePreview')
  const toggle = useRef<HTMLButtonElement>(null)
  const alt = label || attachment.filename
  const duration = attachment.video?.duration_millis
  const summary = duration ? `${Math.max(1, Math.round(duration / 1000))}s video` : attachment.filename

  function close() {
    setOpen(false)
    toggle.current?.focus()
  }

  const media = (
    <PopOut label={attachment.filename} onOpenChange={setEnlarged} open={enlarged}>
      {video ? (
        <VideoAttachment attachment={attachment} label={alt} poster={preview} />
      ) : !derivative || !preview ? (
        <AttachmentStatus icon={<CircleAlert />}>Photo preview is unavailable.</AttachmentStatus>
      ) : failed ? (
        <AttachmentStatus icon={<CircleAlert />}>
          Couldn’t load image.
          <Button onClick={retry} size="sm" type="button" variant="secondary">Retry</Button>
        </AttachmentStatus>
      ) : (
        <img
          alt={alt}
          className={cn('mx-auto max-h-[75dvh] max-w-full cursor-zoom-in object-contain group-open/pop-out:h-auto group-open/pop-out:cursor-auto group-open/pop-out:max-h-none', largestWidthInPopOut)}
          decoding="async"
          height={derivative.height ?? undefined}
          key={attempt}
          onClick={() => setEnlarged(true)}
          onError={handleError}
          src={preview}
          style={ratioStyle(derivative.width, derivative.height)}
          width={derivative.width ?? undefined}
        />
      )}
    </PopOut>
  )
  const enlarge = (
    <Button aria-label={`Enlarge ${attachment.filename}`} onClick={() => setEnlarged(true)} size="icon-sm" title="Enlarge" type="button" variant="ghost">
      <Maximize2 />
    </Button>
  )

  if (expanded) {
    return (
      <figure className="w-fit max-w-full">
        {media}
        <figcaption className="mt-1 flex w-0 min-w-full items-center justify-between gap-2 text-sm text-muted-foreground">
          <span className="min-w-0 [overflow-wrap:anywhere]">{label === attachment.filename ? null : label}</span>
          {enlarge}
        </figcaption>
      </figure>
    )
  }

  return (
    <div className="request-attachment my-1 inline-block max-w-full pr-2 align-middle has-[figure]:block has-[figure]:pr-0">
      <button
        aria-expanded={open}
        aria-label={`${open ? 'Collapse' : 'Expand'} ${video ? 'video' : 'photo'} ${alt}`}
        className="flex max-w-full items-center gap-2 rounded-md bg-muted/60 p-1.5 pr-2.5 text-xs font-medium hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring"
        onClick={() => setOpen(!open)}
        ref={toggle}
        title={attachment.filename}
        type="button"
      >
        <span className="relative grid h-9 w-13 shrink-0 place-items-center overflow-hidden rounded-sm bg-background sm:h-10.5 sm:w-17">
          {preview && !failed ? (
            <img
              alt=""
              className="absolute inset-0 size-full object-cover"
              decoding="async"
              fetchPriority={priority ? 'high' : undefined}
              key={attempt}
              loading={priority ? 'eager' : 'lazy'}
              onError={handleError}
              src={preview}
            />
          ) : !video ? <ImageIcon className="size-4" /> : null}
          {video && <Play className="relative size-4 fill-black/50 text-white drop-shadow" />}
        </span>
        <span className="truncate">{summary}</span>
      </button>
      {open && (
        <figure className="mt-2 min-w-0 rounded-md bg-muted/40 p-3">
          <div className="mb-2 flex items-center justify-between gap-2">
            <span className="min-w-0 text-sm font-semibold [overflow-wrap:anywhere]">{attachment.filename}</span>
            <span className="flex shrink-0">
              {enlarge}
              <Button aria-label={`Close ${attachment.filename}`} onClick={close} size="icon-sm" type="button" variant="ghost">
                <X />
              </Button>
            </span>
          </div>
          {media}
          <AttachmentCaption attachment={attachment} />
        </figure>
      )}
    </div>
  )
}

function VideoAttachment({
  attachment,
  label,
  poster,
}: {
  attachment: RequestAttachmentResponse
  label: string
  poster: string | null
}) {
  const { derivative: playback, url: source } = useAttachmentDerivative(attachment, 'VideoPlayback')
  const [failed, setFailed] = useState(false)
  const videoRef = useRef<HTMLVideoElement>(null)
  const positionRef = useRef(0)
  const playingRef = useRef(false)
  const retryControl = useMediaSessionRetry(() => setFailed(false), () => setFailed(true))

  useEffect(() => {
    const video = videoRef.current
    if (!video || !source || retryControl.attempt === 0) return
    const position = positionRef.current
    const wasPlaying = playingRef.current
    const restore = () => {
      if (position > 0 && Number.isFinite(video.duration)) {
        video.currentTime = Math.min(position, video.duration)
      }
      if (wasPlaying) void video.play().catch(() => {})
    }
    video.addEventListener('loadedmetadata', restore, { once: true })
    video.load()
    return () => video.removeEventListener('loadedmetadata', restore)
  }, [retryControl.attempt, source])

  if (!playback || !source) return <AttachmentStatus icon={<CircleAlert />}>Video playback is unavailable.</AttachmentStatus>

  return (
    <div
      className={cn('relative mx-auto w-(--inline-width) max-w-full overflow-hidden rounded bg-black', largestWidthInPopOut)}
      style={frameStyle(playback.width ?? attachment.video?.width, playback.height ?? attachment.video?.height)}
    >
      {failed ? (
        <MediaErrorOverlay message="Couldn’t load video." onRetry={retryControl.retry} />
      ) : (
        <video
          aria-label={label}
          className="absolute inset-0 size-full bg-black object-contain"
          controls
          key={retryControl.attempt}
          onError={retryControl.handleError}
          onPause={() => { playingRef.current = false }}
          onPlay={() => { playingRef.current = true }}
          onTimeUpdate={(event) => { positionRef.current = event.currentTarget.currentTime }}
          playsInline
          poster={poster ?? undefined}
          preload="metadata"
          ref={videoRef}
          src={source}
        />
      )}
    </div>
  )
}

function useAttachmentDerivative(attachment: RequestAttachmentResponse, kind: RequestAttachmentDerivativeKind) {
  const { mediaCacheKey, params } = useRequestAttachments()
  const derivative = attachment.derivatives.find((candidate) => candidate.kind === kind)
  const url = derivative && mediaCacheKey
    ? `${attachmentMediaBase(params, attachment.id)}/derivatives/${encodeURIComponent(derivative.id)}?k=${encodeURIComponent(mediaCacheKey)}`
    : null
  return { derivative, url }
}

function useMediaSessionRetry(onRetry: () => void, onFail: () => void) {
  const clerk = useClerk()
  const [attempt, setAttempt] = useState(0)
  const lastRefreshAtRef = useRef(0)
  const attemptRef = useRef(0)
  const mountedRef = useRef(true)

  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
    }
  }, [])

  const retry = useCallback(() => {
    attemptRef.current += 1
    onRetry()
    setAttempt(attemptRef.current)
  }, [onRetry])

  const manualRetry = useCallback(() => {
    lastRefreshAtRef.current = 0
    retry()
  }, [retry])

  const handleError = useCallback(() => {
    const now = Date.now()
    if (clerk.session && now - lastRefreshAtRef.current >= SESSION_REFRESH_COOLDOWN_MS) {
      lastRefreshAtRef.current = now
      const currentAttempt = attemptRef.current
      void clerk.session.getToken({ skipCache: true }).catch(() => {}).finally(() => {
        if (!mountedRef.current || attemptRef.current !== currentAttempt) return
        retry()
      })
      return
    }
    onFail()
  }, [clerk.session, onFail, retry])

  return { attempt, handleError, retry: manualRetry }
}

function MediaErrorOverlay({
  message,
  onRetry,
}: {
  message: string
  onRetry: () => void
}) {
  return (
    <div className="absolute inset-0 flex flex-col items-center justify-center gap-2 bg-muted/40 p-4 text-center text-sm text-muted-foreground">
      <CircleAlert className="size-5" />
      <span>{message}</span>
      <Button onClick={onRetry} size="sm" type="button" variant="secondary">
        Retry
      </Button>
    </div>
  )
}

function AttachmentNotReady({ attachment }: { attachment: RequestAttachmentResponse }) {
  const environment = useRequestAttachments()
  const [retrying, setRetrying] = useState(false)
  const [retryError, setRetryError] = useState<string | null>(null)
  const failure = attachment.failure
  const canRetry = attachment.state === 'Failed' && failure?.retryable && (
    environment.isMaintainer || environment.viewerId === attachment.uploader_user_id
  )
  function retryProcessing() {
    setRetrying(true)
    setRetryError(null)
    void environment.actions.retry({
      ...environment.params,
      attachment_id: attachment.id,
      operation_id: crypto.randomUUID(),
    }).then((updated) => {
      const identity = requestAttachmentResourceIdentity(environment.accessScope, environment.requestId)
      const current = requestAttachmentResource.peek(identity)
      if (current) requestAttachmentResource.write(identity, {
        ...current,
        attachments: current.attachments.map((value) => value.id === updated.id ? updated : value),
      })
    }).catch((error: unknown) => {
      setRetryError(resourceErrorMessage(error, 'Processing could not be retried.'))
    }).finally(() => setRetrying(false))
  }

  return (
    <AttachmentStatus icon={failure ? <CircleAlert /> : <LoaderCircle className="animate-spin" />}>
      <span className="font-medium text-foreground">{attachment.filename}</span>
      <span>{failure?.message ?? (attachment.state === 'Rejected' ? 'This media was rejected.' : 'Preparing preview…')}</span>
      {canRetry ? (
        <Button
          disabled={retrying}
          onClick={retryProcessing}
          size="sm"
          type="button"
          variant="secondary"
        ><RotateCcw />{retrying ? 'Retrying…' : 'Retry processing'}</Button>
      ) : null}
      {retryError ? <span className="text-destructive" role="alert">{retryError}</span> : null}
      {attachment.original_download_available ? (
        <><OriginalDownload attachment={attachment} /><span className="text-xs">Original may retain location and camera metadata.</span></>
      ) : null}
    </AttachmentStatus>
  )
}

function AttachmentCaption({ attachment }: { attachment: RequestAttachmentResponse }) {
  const isGif = attachment.detected_media_type === 'image/gif'
  return (
    <figcaption className="mt-1.5 flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
      <span className="min-w-0 truncate">{formatBytes(attachment.size_bytes)}{isGif ? ' · Still preview' : ''}</span>
      {attachment.original_download_available ? <OriginalDownload attachment={attachment} /> : null}
      {attachment.original_download_available ? (
        <span className="basis-full text-xs">Original downloads may retain location and camera metadata.</span>
      ) : null}
    </figcaption>
  )
}

function OriginalDownload({ attachment }: { attachment: RequestAttachmentResponse }) {
  const environment = useRequestAttachments()
  const originalUrl = `${attachmentMediaBase(environment.params, attachment.id)}/original`
  return (
    <Button
      asChild
      size="sm"
      title="Original files can retain location and camera metadata."
      variant="ghost"
    >
      <a download={attachment.filename} href={originalUrl}>
        <Download />
        Download original
      </a>
    </Button>
  )
}

function AttachmentStatus({ children, icon }: { children: ReactNode; icon: ReactNode }) {
  return <div className="my-3 flex flex-wrap items-center gap-2 border-y border-border py-3 text-sm text-muted-foreground">{icon}<span className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2 gap-y-1">{children}</span></div>
}

const largestWidthInPopOut = 'group-open/pop-out:w-[min(100vw-2rem,(100dvh-4.75rem)*var(--media-ratio))]'

function ratioStyle(width: number | null | undefined, height: number | null | undefined) {
  return { '--media-ratio': width && height ? width / height : 16 / 9 } as CSSProperties
}

function frameStyle(width: number | null | undefined, height: number | null | undefined) {
  return {
    ...ratioStyle(width, height),
    '--inline-width': width && height ? `min(${width}px, 38rem * var(--media-ratio))` : '64rem',
    aspectRatio: 'var(--media-ratio)',
  } as CSSProperties
}

function attachmentMediaBase(params: RequestParams, attachmentId: string) {
  return [
    '/api/media',
    encodeURIComponent(params.owner),
    encodeURIComponent(params.repo),
    encodeURIComponent(params.request_id),
    encodeURIComponent(attachmentId),
  ].join('/')
}
