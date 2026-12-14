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
      <AccessSection ownerHandle={repo.owner_handle} ready={ready}>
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
          <div className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 gap-y-1 text-sm sm:grid-cols-[var(--settings-label)_minmax(0,1fr)_auto]">
            <div className="contents sm:block">
              <p className="font-medium">@{member.handle}</p>
              <p className="col-span-full row-start-2 text-xs leading-5 text-muted-foreground">{member.email}</p>
            </div>
            <p className="col-span-full row-start-3 text-muted-foreground sm:col-span-1 sm:col-start-2 sm:row-start-1">
              {permissionSummaryText(member.permissions, views)}
            </p>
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
      rowClassName="space-y-3 py-2.5"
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
    <div className="grid max-w-2xl gap-5 py-3 sm:ml-[calc(var(--settings-label)+1rem)]">
      <PermissionEditor disabled={pending} onChange={setDraft} permissions={draft} views={views} />
      <div className="flex flex-wrap justify-between gap-2">
        <RemoveButton label="Remove" onClick={onRemove} pending={pending} />
        <Button disabled={pending || draft === permissions} onClick={() => onSave(draft)} size="sm" type="button">
          Save access
        </Button>
      </div>
    </div>
  )
}
