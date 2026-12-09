import '../shared/styles.css'
import type { RepoLiveState } from '@/api/types'
import type { RequestAttachmentListResponse, RequestAttachmentResponse } from '@/api/types.generated'
import { RequestAttachmentProvider } from '@/features/requests/attachments/request-attachment-context'
import { RequestAttachmentMedia } from '@/features/requests/attachments/request-attachment-media'
import { useState } from 'react'
import { createRoot } from 'react-dom/client'

const live = {
  repo: {
    access: { actor: 'Owner' },
    id: 'repo-1',
    name: 'scope',
    owner_handle: 'adam',
    views: [{ id: 'public', name: 'Public', readers: 'anyone' as const, zones: ['public'] }],
    zones: ['public'],
  },
} as RepoLiveState

const attachments: RequestAttachmentResponse[] = [
  {
    created_at_unix: 1_700_000_000,
    declared_media_type: 'image/png',
    derivatives: [
      {
        duration_millis: null,
        height: 400,
        id: 'deriv-photo-1',
        kind: 'ImagePreview',
        media_type: 'image/webp',
        sha256: 'a'.repeat(64),
        size_bytes: 24_100,
        width: 800,
      },
    ],
    detected_media_type: 'image/png',
    failure: null,
    filename: 'request-diff.png',
    id: 'att-photo-1',
    image: { height: 400, width: 800 },
    kind: 'Photo',
    original_download_available: true,
    request_id: 'req-42',
    sha256: 'b'.repeat(64),
    size_bytes: 48_200,
    state: 'Ready',
    updated_at_unix: 1_700_000_001,
    uploader_user_id: 'user-1',
    video: null,
  },
]

const limits = {
  accepted_photo_media_types: ['image/png'],
  accepted_video_media_types: ['video/mp4'],
  incomplete_upload_ttl_seconds: 86_400,
  max_attachments_per_content: 10,
  max_concurrent_parts: 2,
  max_photo_bytes: 20_000_000,
  max_photo_pixels: 50_000_000,
  max_repository_storage_bytes: 1_000_000_000,
  max_request_source_bytes: 100_000_000,
  max_video_bytes: 200_000_000,
  max_video_duration_seconds: 300,
  preferred_part_bytes: 8_388_608,
  unbound_attachment_ttl_seconds: 604_800,
}

const listResponse: RequestAttachmentListResponse = {
  attachments,
  media_cache_key: 'viewer-partition-key-01',
}

const actions = {
  finish: async () => attachments[0]!,
  limits: async () => limits,
  list: async () => listResponse,
  prepare: async () => { throw new Error('unused') },
  retry: async () => attachments[0]!,
}

function App() {
  const [visible, setVisible] = useState(true)
  return (
    <main className="mx-auto max-w-3xl bg-background p-6 text-foreground">
      <div className="mb-4 flex items-center gap-2">
        <button
          className="rounded border border-border px-3 py-1 text-xs"
          onClick={() => setVisible((current) => !current)}
          type="button"
        >
          Toggle media
        </button>
      </div>
      <RequestAttachmentProvider actions={actions} live={live} requestId="req-42" viewerId="user-1">
        {visible ? (
          <RequestAttachmentMedia attachmentId="att-photo-1" label="Diff preview" priority />
        ) : null}
      </RequestAttachmentProvider>
      <p className="mt-4 text-sm text-muted-foreground" data-testid="below-media">
        Discussion paragraph below the attachment.
      </p>
    </main>
  )
}

createRoot(document.getElementById('root')!).render(<App />)
