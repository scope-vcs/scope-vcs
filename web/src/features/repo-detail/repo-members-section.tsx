import type { RepoParams } from '@/api/types'
import type {
  RepositoryCollaborationResponse,
  RepositoryInviteLinkResponse,
  RepositoryInviteResponse,
  RepositoryMemberPermissions,
  RepositoryMemberResponse,
  RepoSummaryResponse,
} from '@/api/types.generated'
import { useState } from 'react'
import { RemovableRowList, RemoveButton } from './removable-row-list'
import { InviteMemberDialog } from './repo-invite-dialog'
import { InvitationList } from './repo-invite-list'
import { visibleInvitations } from './repo-invite-model'
import { AccessSection } from './repo-settings-sections'
import { PermissionEditor } from './repo-member-permissions'
import { useRepoViews } from './repo-layout-context'

export type RepoCollaborationActions = {
  createInvite: (input: { email: string; permissions: RepositoryMemberPermissions }) => Promise<RepositoryInviteResponse>
  createInviteLink: (inviteId: string) => Promise<RepositoryInviteLinkResponse>
  deleteInvite: (inviteId: string) => Promise<RepositoryInviteResponse>
  deleteMember: (memberUserId: string) => Promise<RepositoryMemberResponse>
  sendInviteEmail: (inviteId: string) => Promise<RepositoryInviteResponse>
  updateMember: (memberUserId: string, permissions: RepositoryMemberPermissions) => Promise<RepositoryMemberResponse>
}

export function RepositoryMembersSection({
  actions,
  collaboration,
  params,
  repo,
}: {
  actions: RepoCollaborationActions
  collaboration: RepositoryCollaborationResponse
  params: RepoParams
  repo: RepoSummaryResponse
}) {
  const [inviting, setInviting] = useState(false)
  const invitations = visibleInvitations(
    collaboration.invites,
    collaboration.members.map((member) => member.email),
  )

  return (
    <AccessSection
      canInvite={repo.lifecycle_state === 'Ready'}
      onInvite={() => setInviting(true)}
      ownerHandle={repo.owner_handle}
    >
      {collaboration.members.length > 0 && (
        <div className="border-t border-border pt-4">
          <MemberList actions={actions} members={collaboration.members} />
        </div>
      )}

      {invitations.length > 0 && (
        <div className="border-t border-border pt-4">
          <InvitationList actions={actions} invites={invitations} />
        </div>
      )}

      <InviteMemberDialog
        createInvite={actions.createInvite}
        onOpenChange={setInviting}
        open={inviting}
        repoLabel={`${params.owner}/${params.repo}`}
      />
    </AccessSection>
  )
}

function MemberList({
  actions: { deleteMember, updateMember },
  members,
}: {
  actions: RepoCollaborationActions
  members: RepositoryMemberResponse[]
}) {
  const views = useRepoViews()
  return (
    <RemovableRowList
      confirm={{
        confirmLabel: 'Remove member',
        description: 'This immediately removes repository access for this member.',
        subject: (member) => `@${member.handle} · ${member.email}`,
        title: 'Remove repository member?',
      }}
      fallbackError="Member update failed."
      itemId={(member) => member.user_id}
      items={members}
      onRemove={(member) => deleteMember(member.user_id)}
      renderRow={(member, actions) => (
        <>
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="min-w-0">
              <div className="truncate text-sm font-medium leading-5">
                @{member.handle}
              </div>
              <div className="truncate text-sm leading-5 text-muted-foreground">
                {member.email}
              </div>
            </div>
            <RemoveButton label="Remove" onClick={actions.remove} pending={actions.pending} />
          </div>
          <PermissionEditor
            disabled={actions.pending}
            onChange={(permissions) => actions.run(() => updateMember(member.user_id, permissions))}
            permissions={member.permissions}
            views={views}
          />
        </>
      )}
      rowClassName="space-y-3 py-3 first:pt-0"
    />
  )
}
