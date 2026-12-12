import { Button } from '@/components/ui/button'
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
import { AccessSection, SettingsSection } from './repo-settings-sections'
import { permissionSummaryText } from './repo-member-permission-model'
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
  closeInvite,
  inviting,
  repo,
}: {
  actions: RepoCollaborationActions
  collaboration: RepositoryCollaborationResponse
  closeInvite: () => void
  inviting: boolean
  repo: RepoSummaryResponse
}) {
  const [renewEmail, setRenewEmail] = useState<string | null>(null)
  const ready = repo.lifecycle_state === 'Ready'
  const invitations = visibleInvitations(
    collaboration.invites,
    collaboration.members.map((member) => member.email),
  )

  return (
    <>
      <AccessSection ownerHandle={repo.owner_handle}>
        {collaboration.members.length > 0 && <MemberList actions={actions} members={collaboration.members} />}
      </AccessSection>
      {invitations.length > 0 && (
        <SettingsSection title="Invitations">
          <InvitationList actions={actions} invites={invitations} renew={ready ? setRenewEmail : undefined} />
        </SettingsSection>
      )}
      {ready && (inviting || renewEmail !== null) && (
        <InviteMemberDialog
          key={JSON.stringify(repo.views)}
          createInvite={actions.createInvite}
          initialEmail={renewEmail ?? ''}
          onClose={() => {
            setRenewEmail(null)
            if (inviting) closeInvite()
          }}
        />
      )}
    </>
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
  const [editing, setEditing] = useState<string | null>(null)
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
          <div className="flex flex-wrap items-center justify-between gap-2 text-sm">
            <div className="min-w-0">
              <span className="font-medium">@{member.handle}</span>{' '}
              <span className="text-muted-foreground">{member.email}</span>
              <p className="text-muted-foreground">{permissionSummaryText(member.permissions, views)}</p>
            </div>
            <Button
              aria-expanded={editing === member.user_id}
              disabled={actions.pending}
              onClick={() => setEditing(editing === member.user_id ? null : member.user_id)}
              size="sm"
              type="button"
              variant="secondary"
            >
              {editing === member.user_id ? 'Cancel' : 'Manage'}
            </Button>
          </div>
          {editing === member.user_id && (
            <EditMember
              key={JSON.stringify([member.permissions, views.definitions])}
              onRemove={actions.remove}
              onSave={(permissions) => actions.run(async () => {
                await updateMember(member.user_id, permissions)
                setEditing(null)
              })}
              pending={actions.pending}
              permissions={member.permissions}
            />
          )}
        </>
      )}
      rowClassName="space-y-3 py-3 first:mt-3 first:border-t first:border-border last:pb-0"
    />
  )
}

function EditMember({
  onRemove,
  onSave,
  pending,
  permissions,
}: {
  onRemove: () => void
  onSave: (permissions: RepositoryMemberPermissions) => void
  pending: boolean
  permissions: RepositoryMemberPermissions
}) {
  const views = useRepoViews()
  const [draft, setDraft] = useState(permissions)
  return (
    <>
      <PermissionEditor disabled={pending} onChange={setDraft} permissions={draft} views={views} />
      <div className="flex flex-wrap justify-between gap-2">
        <RemoveButton label="Remove" onClick={onRemove} pending={pending} />
        <Button disabled={pending || draft === permissions} onClick={() => onSave(draft)} size="sm" type="button">
          Save access
        </Button>
      </div>
    </>
  )
}
