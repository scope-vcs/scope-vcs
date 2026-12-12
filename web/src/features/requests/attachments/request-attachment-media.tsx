import type {
  RequestAttachmentDerivativeKind,
  RequestAttachmentResponse,
} from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { formatBytes } from '@/lib/format-bytes'
import { resourceErrorMessage } from '@/lib/use-cached-resource'
import { cn } from '@/lib/utils'
import { useClerk } from '@clerk/tanstack-react-start'
import * as Dialog from '@radix-ui/react-dialog'
import { CircleAlert, Download, Expand, LoaderCircle, RotateCcw, X } from 'lucide-react'
import { type CSSProperties, type ReactNode, useCallback, useEffect, useRef, useState } from 'react'
import { repoResourceKey } from '../../repo-detail/repo-resource'
import { useRequestAttachments } from './request-attachment-context'
import {
  requestAttachmentResource,
  requestAttachmentResourceIdentity,
} from './request-attachment-resource'
import type { RequestParams } from '@/api/types'

const PHOTO_FALLBACK_DIMENSIONS = { height: 3, width: 4 }
const VIDEO_FALLBACK_DIMENSIONS = { height: 9, width: 16 }
const SESSION_REFRESH_COOLDOWN_MS = 60_000

export function RequestAttachmentMedia({
  attachmentId,
  label,
  priority = false,
}: {
  attachmentId: string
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
  return attachment.kind === 'Photo'
    ? <PhotoAttachment attachment={attachment} key={mediaKey} label={label} priority={priority} />
    : <VideoAttachment attachment={attachment} key={mediaKey} label={label} />
}

function PhotoAttachment({
  attachment,
  label,
  priority,
}: {
  attachment: RequestAttachmentResponse
  label: string
  priority: boolean
}) {
  const environment = useRequestAttachments()
  const [open, setOpen] = useState(false)
  const [loadState, setLoadState] = useState<'loading' | 'loaded' | 'failed'>('loading')
  const [instant, setInstant] = useState(false)
  const { attempt, attemptRef, handleError, mountedRef, retry } = useMediaSessionRetry(() => {
    setInstant(false)
    setLoadState('loading')
  }, () => {
    setLoadState('failed')
  })

  const derivative = derivativeOf(attachment, 'ImagePreview')
  const alt = label || attachment.filename
  const mediaCacheKey = environment.mediaCacheKey
  const source = derivative && mediaCacheKey
    ? requestAttachmentDerivativeUrl(environment.params, attachment.id, derivative.id, mediaCacheKey)
    : null

  const frame = frameStyle(
    derivative?.width ?? attachment.image?.width,
    derivative?.height ?? attachment.image?.height,
    PHOTO_FALLBACK_DIMENSIONS,
  )

  const imgRef = useCallback((node: HTMLImageElement | null) => {
    if (!node) return
    if (node.complete && node.naturalWidth > 0) {
      setInstant(true)
      setLoadState('loaded')
    }
  }, [])

  const handleLoad = useCallback((event: React.SyntheticEvent<HTMLImageElement>) => {
    const img = event.currentTarget
    const currentAttempt = attemptRef.current
    const reveal = () => {
      if (!mountedRef.current || attemptRef.current !== currentAttempt) return
      setLoadState('loaded')
    }
    if (typeof img.decode === 'function') {
      void img.decode().catch(() => {}).then(reveal)
    } else {
      reveal()
    }
  }, [attemptRef, mountedRef])

  if (!derivative) return <MissingDerivative attachment={attachment} label="Photo preview" />

  return (
    <>
      <figure className="my-3 min-w-0">
        <div
          className="group relative max-w-full overflow-hidden rounded-md border border-border bg-muted/30"
          style={frame}
        >
          {loadState === 'failed' ? (
            <MediaErrorOverlay message="Couldn’t load image." onRetry={retry} />
          ) : (
            <button
              aria-label={`Enlarge ${alt}`}
              className="block size-full focus-visible:outline-2 focus-visible:outline-ring"
              disabled={!source || loadState !== 'loaded'}
              onClick={() => setOpen(true)}
              type="button"
            >
              {source ? (
                <img
                  alt={alt}
                  className={cn(
                    'absolute inset-0 size-full object-contain transition-opacity duration-200 motion-reduce:transition-none data-[instant=true]:transition-none',
                    loadState === 'loaded' ? 'opacity-100' : 'opacity-0',
                  )}
                  data-instant={instant ? 'true' : undefined}
                  decoding="async"
                  fetchPriority={priority ? 'high' : undefined}
                  height={derivative.height ?? undefined}
                  key={attempt}
                  loading={priority ? 'eager' : 'lazy'}
                  onError={handleError}
                  onLoad={handleLoad}
                  ref={imgRef}
                  src={source}
                  width={derivative.width ?? undefined}
                />
              ) : null}
              {loadState === 'loaded' ? (
                <span className="absolute bottom-2 right-2 rounded bg-background/90 p-1.5 opacity-0 shadow transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100">
                  <Expand className="size-4" />
                </span>
              ) : null}
            </button>
          )}
        </div>
        <AttachmentCaption attachment={attachment} />
      </figure>
      {source ? (
        <Dialog.Root onOpenChange={setOpen} open={open}>
          <Dialog.Portal>
            <Dialog.Overlay className="fixed inset-0 z-50 bg-black/75" />
            <Dialog.Content
              aria-describedby={undefined}
              className="fixed inset-4 z-50 grid grid-rows-[auto_minmax(0,1fr)] overflow-hidden rounded-md border border-border bg-background shadow-[var(--shadow-pop)] outline-none sm:inset-8"
            >
              <div className="flex items-center gap-3 border-b border-border px-4 py-3">
                <Dialog.Title className="min-w-0 flex-1 truncate text-sm font-semibold">
                  {attachment.filename}
                </Dialog.Title>
                <OriginalDownload attachment={attachment} />
                <Dialog.Close asChild>
                  <Button aria-label="Close photo viewer" size="icon-sm" type="button" variant="ghost">
                    <X />
                  </Button>
                </Dialog.Close>
              </div>
              <div className="grid min-h-0 place-items-center overflow-auto bg-muted/30 p-3">
                <img
                  alt={alt}
                  className="max-h-full max-w-full object-contain"
                  decoding="async"
                  src={source}
                />
              </div>
            </Dialog.Content>
          </Dialog.Portal>
        </Dialog.Root>
      ) : null}
    </>
  )
}

function VideoAttachment({
  attachment,
  label,
}: {
  attachment: RequestAttachmentResponse
  label: string
}) {
  const environment = useRequestAttachments()
  const playback = derivativeOf(attachment, 'VideoPlayback')
  const poster = derivativeOf(attachment, 'VideoPoster')
  const [failed, setFailed] = useState(false)
  const videoRef = useRef<HTMLVideoElement>(null)
  const positionRef = useRef(0)
  const playingRef = useRef(false)
  const retryControl = useMediaSessionRetry(() => setFailed(false), () => setFailed(true))

  const mediaCacheKey = environment.mediaCacheKey
  const source = playback && mediaCacheKey
    ? requestAttachmentDerivativeUrl(environment.params, attachment.id, playback.id, mediaCacheKey)
    : null
  const posterUrl = poster && mediaCacheKey
    ? requestAttachmentDerivativeUrl(environment.params, attachment.id, poster.id, mediaCacheKey)
    : undefined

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

  if (!playback) return <MissingDerivative attachment={attachment} label="Video playback" />

  const frame = frameStyle(
    playback.width ?? attachment.video?.width,
    playback.height ?? attachment.video?.height,
    VIDEO_FALLBACK_DIMENSIONS,
  )

  return (
    <figure className="my-3 min-w-0">
      <div
        className="relative max-w-full overflow-hidden rounded-md border border-border bg-black"
        style={frame}
      >
        {failed ? (
          <MediaErrorOverlay message="Couldn’t load video." onRetry={retryControl.retry} />
        ) : source ? (
          <video
            aria-label={label || attachment.filename}
            className="absolute inset-0 size-full bg-black object-contain"
            controls
            key={retryControl.attempt}
            onError={retryControl.handleError}
            onPause={() => { playingRef.current = false }}
            onPlay={() => { playingRef.current = true }}
            onTimeUpdate={(event) => { positionRef.current = event.currentTarget.currentTime }}
            playsInline
            poster={posterUrl}
            preload="metadata"
            ref={videoRef}
            src={source}
          />
        ) : null}
      </div>
      <AttachmentCaption attachment={attachment} />
    </figure>
  )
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

  return { attempt, attemptRef, handleError, mountedRef, retry: manualRetry }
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
      <span className="min-w-0 truncate">{attachment.filename} · {formatBytes(attachment.size_bytes)}{isGif ? ' · Still preview' : ''}</span>
      {attachment.original_download_available ? <OriginalDownload attachment={attachment} /> : null}
      {attachment.original_download_available ? (
        <span className="basis-full text-xs">Original downloads may retain location and camera metadata.</span>
      ) : null}
    </figcaption>
  )
}

function OriginalDownload({ attachment }: { attachment: RequestAttachmentResponse }) {
  const environment = useRequestAttachments()
  const originalUrl = requestAttachmentOriginalUrl(environment.params, attachment.id)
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

function MissingDerivative({
  attachment,
  label,
}: {
  attachment: RequestAttachmentResponse
  label: string
}) {
  return (
    <AttachmentStatus icon={<CircleAlert />}>
      <span>{label} is unavailable for {attachment.filename}.</span>
      {attachment.original_download_available ? <OriginalDownload attachment={attachment} /> : null}
    </AttachmentStatus>
  )
}

function derivativeOf(
  attachment: RequestAttachmentResponse,
  kind: RequestAttachmentDerivativeKind,
) {
  return attachment.derivatives.find((derivative) => derivative.kind === kind)
}

function frameStyle(
  width: number | null | undefined,
  height: number | null | undefined,
  fallback: { height: number; width: number },
): CSSProperties {
  if (width && width > 0 && height && height > 0) {
    return {
      aspectRatio: `${width} / ${height}`,
      width: `min(100%, ${width}px, calc(38rem * ${width} / ${height}))`,
    }
  }
  return {
    aspectRatio: `${fallback.width} / ${fallback.height}`,
    width: `min(100%, calc(38rem * ${fallback.width} / ${fallback.height}))`,
  }
}

function requestAttachmentDerivativeUrl(
  params: RequestParams,
  attachmentId: string,
  derivativeId: string,
  mediaCacheKey: string,
) {
  return `${attachmentMediaBase(params, attachmentId)}/derivatives/${encodeURIComponent(derivativeId)}?k=${encodeURIComponent(mediaCacheKey)}`
}

function requestAttachmentOriginalUrl(
  params: RequestParams,
  attachmentId: string,
) {
  return `${attachmentMediaBase(params, attachmentId)}/original`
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
