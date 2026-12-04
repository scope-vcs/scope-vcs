import type { RepoLiveState } from '@/api/types'
import { RepoLayoutProvider } from '@/features/repo-detail/repo-layout-context'
import { RequestAttachmentProvider } from '@/features/requests/attachments/request-attachment-context'
import type { CreateReplyInput } from '@/features/requests/discussion/request-discussion-api'
import { RequestDiscussionThread } from '@/features/requests/discussion/request-discussion-thread'
import type { RequestDiscussionReply, RequestDiscussionView } from '@/features/requests/discussion/request-discussion-types'
import { useState } from 'react'
import { createRoot } from 'react-dom/client'

const calls: CreateReplyInput[] = []
Object.assign(window, { calls })

const params = { owner: 'dev', repo: 'demo', request_id: 'request' }
const live = { repo: { id: 'repo', owner_handle: 'dev', name: 'demo', zones: ['public', 'private'], views: [{ id: 'public', name: 'Public', zones: ['public'], readers: 'anyone' as const }, { id: 'private', name: 'Private', zones: 'all' as const, readers: 'assigned' as const }], access: { actor: 'Owner', view: 'private' } } } as RepoLiveState
const viewer = { kind: 'user' as const, handle: 'viewer', id: 'viewer' }
const reply = (id: string, handle: string, body: string, position: number): RequestDiscussionReply => ({
  author: { kind: 'user', handle, id: handle },
  body_markdown: body,
  created_at_unix: 1,
  discussion_id: 'discussion',
  id,
  position,
  reply_to: null,
})
const bot = (comment: number) => ({
  kind: 'github' as const,
  account: { account_type: 'bot' as const, avatar_url: null, github_user_id: 9, login: 'greptile-apps[bot]' },
  source_url: `https://github.com/octo/demo/pull/1#discussion_r${comment}`,
})
const replies = [
  reply('reply-alice', 'alice', 'Cap retries at five.', 2),
  reply('reply-bob', 'bob', 'Cap retries at three.', 3),
  { ...reply('reply-bot-201', 'bot', 'The retry loop never backs off.', 4), author: bot(201) },
  { ...reply('reply-bot-202', 'bot', 'The cap is read before it is set.', 5), author: bot(202) },
]
const discussion = {
  anchor: null,
  author: viewer,
  body_markdown: 'Which retry cap?',
  client_discussion_id: 'discussion',
  created_at_unix: 1,
  expanded: true,
  id: 'discussion',
  last_activity_position: 3,
  latest_replies: replies,
  opened_position: 1,
  read_through_position: 3,
  reply_count: replies.length,
  request_id: 'request',
  resolved_at_unix: null,
  resolved_by: null,
  status: 'Open',
  unread_count: 0,
} as RequestDiscussionView

async function createReply(input: CreateReplyInput) {
  calls.push(input)
  if (calls.length === 1) throw new Error('Service unavailable')
  const quoted = replies.find(({ id }) => id === input.reply_to_reply_id)
  return {
    discussion: { ...discussion, reply_count: replies.length + 1 },
    reply: {
      ...reply(input.client_reply_id, viewer.handle, input.body_markdown, 6),
      reply_to: quoted ? { author: quoted.author, body_markdown: quoted.body_markdown, id: quoted.id, position: quoted.position } : null,
    },
  }
}
const actions = {
  createReply,
  loadReplies: async () => ({ next_before_position: null, replies: [] }),
  reopenAndReply: createReply,
}
const attachmentActions = {
  list: async () => ({ attachments: [] }),
  limits: async () => ({ accepted_photo_media_types: [], accepted_video_media_types: [], max_attachments_per_content: 10 }),
}
const noop = () => {}

function App() {
  const [composerOpen, setComposerOpen] = useState(false)
  return (
    <RepoLayoutProvider live={live} subscribe={() => noop} summaryIdentity="fixture">
      <RequestAttachmentProvider actions={attachmentActions as never} live={live} requestId="request" viewerId={viewer.id}>
        <RequestDiscussionThread
          actions={actions}
          actor={viewer}
          canReply
          canResolve
          canWaitAfterReply={false}
          composerOpen={composerOpen}
          discussion={discussion}
          onCloseComposer={() => setComposerOpen(false)}
          onExpandedChange={noop}
          onMarkRead={async () => {}}
          onOpenComposer={() => setComposerOpen(true)}
          onPatch={noop}
          onResolve={async () => {}}
          onRetryRoot={async () => false}
          params={params}
        />
      </RequestAttachmentProvider>
    </RepoLayoutProvider>
  )
}

createRoot(document.getElementById('root')!).render(<App />)
