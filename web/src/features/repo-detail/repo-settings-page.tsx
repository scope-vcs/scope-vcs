import type {
  CreateRepoInviteInput,
  RepoInviteInput,
  DeleteRepoMemberInput,
  RepoParams,
  UpdateRepoMemberInput,
  UpdateRepoMetadataInput,
} from '@/api/types'
import type {
  DeleteRepoResponse,
  RepositoryCollaborationResponse,
  RepositoryInviteLinkResponse,
  RepositoryInviteResponse,
  RepositoryMemberResponse,
  RepoSummaryResponse,
} from '@/api/types.generated'
import { PageErrorAlert } from '@/components/page-error-alert'
import { SectionRow, SectionRows } from '@/components/section-rows'
import { TypedConfirmationDialog } from '@/components/typed-confirmation-dialog'
import { storeHomeFlash } from '@/lib/home-flash'
import { resourceErrorMessage } from '@/lib/use-cached-resource'
import { ShieldCheck } from 'lucide-react'
import { useNavigate, useRouter } from '@tanstack/react-router'
import { useState, type ReactNode } from 'react'
import { RepositoryMembersSection } from './repo-members-section'
import { MemberAccessSummary } from './repo-member-permissions'
import { RepositoryMetadataForm } from './repository-metadata-form'
import { AccessSection, DangerZoneSection } from './repo-settings-sections'
import { useRepoLayout, useRepoSummaryRetention, useRepoViews } from './repo-layout-context'
import { RepositoryViewsSection } from './repo-views-section'

export function RepoSettingsPage({
  createInvite,
  createInviteLink,
  deleteInvite,
  sendInviteEmail,
  deleteMember,
  collaboration,
  dependencyCheck,
  collaborationLoading,
  deleteRepo,
  ci,
  params,
  updateMember,
  updateMetadata,
  visibilityLog,
}: {
  createInvite: (
    input: CreateRepoInviteInput,
  ) => Promise<RepositoryInviteResponse>
  createInviteLink: (input: RepoInviteInput) => Promise<RepositoryInviteLinkResponse>
  deleteInvite: (input: RepoInviteInput) => Promise<RepositoryInviteResponse>
  sendInviteEmail: (input: RepoInviteInput) => Promise<RepositoryInviteResponse>
  deleteMember: (input: DeleteRepoMemberInput) => Promise<RepositoryMemberResponse>
  collaboration: RepositoryCollaborationResponse | null
  dependencyCheck?: ReactNode
  collaborationLoading: boolean
  deleteRepo: (params: RepoParams) => Promise<DeleteRepoResponse>
  ci: ReactNode
  params: RepoParams
  updateMember: (input: UpdateRepoMemberInput) => Promise<RepositoryMemberResponse>
  updateMetadata: (input: UpdateRepoMetadataInput) => Promise<RepoSummaryResponse>
  visibilityLog?: ReactNode
}) {
  const navigate = useNavigate()
  const router = useRouter()
  const { repo } = useRepoLayout()
  const summary = useRepoSummaryRetention()
  const views = useRepoViews()
  const readsFullView = views.full !== null && views.mayRead(repo.access.view, views.full)
  const [deleteTarget, setDeleteTarget] = useState<RepoSummaryResponse | null>(null)
  const [deleteError, setDeleteError] = useState<string | null>(null)
  const [refreshError, setRefreshError] = useState<string | null>(null)

  async function mutateAndRefresh<T>(mutation: Promise<T>) {
    setRefreshError(null)
    const result = await mutation
    void Promise.resolve().then(() => {
      summary.refresh()
      return router.invalidate()
    }).catch(() => {
      setRefreshError('Your change was saved, but the updated settings could not be loaded. Refresh to try again.')
    })
    return result
  }

  async function deleteRepository(target: RepoSummaryResponse) {
    setDeleteError(null)
    try {
      await deleteRepo({
        owner: target.owner_handle,
        repo: target.name,
      })
      storeHomeFlash(`${target.id} deleted.`)
      await navigate({ to: '/' })
      summary.forget()
      void router.invalidate().catch(() => undefined)
    } catch (error) {
      setDeleteError(resourceErrorMessage(error, 'Repository deletion failed.'))
      throw error
    }
  }

  return (
    <>
      {refreshError && (
        <PageErrorAlert title="Settings refresh failed">
          {refreshError}
        </PageErrorAlert>
      )}
      {deleteError && !deleteTarget && (
        <PageErrorAlert title="Repository deletion failed">
          {deleteError}
        </PageErrorAlert>
      )}

      {repo.access.actor === 'Public' && (
        <PageErrorAlert title="Settings unavailable">
          Sign in as the owner or a repository member to view repository
          access.
        </PageErrorAlert>
      )}

      {repo.access.actor !== 'Public' && (
        <RepositoryMetadataForm
          key={repo.id}
          repo={repo}
          save={(metadata) => mutateAndRefresh(updateMetadata({ ...params, ...metadata }))}
        />
      )}

      {repo.access.actor !== 'Public' && <RepositoryViewsSection views={views} />}

      {dependencyCheck}

      {readsFullView && visibilityLog}

      {readsFullView && ci}

      {repo.access.actor === 'Owner' && (
        <DangerZoneSection onDelete={() => setDeleteTarget(repo)} />
      )}

      {repo.access.actor === 'Member' && (
        <SectionRows>
          <SectionRow
            description="These permissions are assigned by the repository owner."
            icon={<ShieldCheck className="size-4" />}
            title="Your access"
          >
            <MemberAccessSummary permissions={repo.access} viewName={views.name(repo.access.view)} />
          </SectionRow>
        </SectionRows>
      )}

      {!collaboration && collaborationLoading && repo.access.actor === 'Owner' && (
        <AccessSection canInvite={repo.lifecycle_state === 'Ready'} ownerHandle={repo.owner_handle} />
      )}

      {collaboration && (
        <RepositoryMembersSection
          collaboration={collaboration}
          createInvite={(input) => mutateAndRefresh(createInvite(input))}
          createInviteLink={(invite_id) => createInviteLink({ ...params, invite_id })}
          deleteInvite={(invite_id) => mutateAndRefresh(deleteInvite({ ...params, invite_id }))}
          sendInviteEmail={(invite_id) => mutateAndRefresh(sendInviteEmail({ ...params, invite_id }))}
          deleteMember={(member_user_id) => mutateAndRefresh(deleteMember({ ...params, member_user_id }))}
          params={params}
          repo={repo}
          updateMember={(input) => mutateAndRefresh(updateMember(input))}
        />
      )}

      {deleteTarget && (
        <TypedConfirmationDialog
          confirmLabel="Delete"
          confirmation={deleteTarget.name}
          error={deleteError}
          onCancel={() => setDeleteTarget(null)}
          onConfirm={() => deleteRepository(deleteTarget)}
          purpose="permanently delete this repository"
          subject={deleteTarget.id}
          title="Delete repository"
          warning="This permanently removes the repo and stored Git data from Scope."
        />
      )}
    </>
  )
}
