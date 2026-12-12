import { createApiClient } from '@/api/client'
import type {
  CreateRepoInviteInput,
  RepoInviteInput,
  DeleteRepoMemberInput,
  RepoParams,
  RepoInviteTokenInput,
  UpdateRepoMemberInput,
  UpdateRepoMetadataInput,
} from './types'
import { apiPath } from './paths'
import { ApiRouteTemplates } from './types.generated'
import {
  AcceptRepositoryInviteResponseValidator,
  DeleteRepoResponseValidator,
  RepoSummaryResponseValidator,
  RepositoryCollaborationResponseValidator,
  RepositoryInviteLandingResponseValidator,
  RepositoryInviteLinkResponseValidator,
  RepositoryInviteResponseValidator,
  RepositoryMemberResponseValidator,
} from './validators.generated'

export async function updateRepoMetadataForRequest({ owner, repo, ...body }: UpdateRepoMetadataInput) {
  return createApiClient().patch(
    apiPath(ApiRouteTemplates.repoMetadata, { owner, repo }),
    RepoSummaryResponseValidator,
    { auth: 'required', body },
  )
}

export async function deleteRepoForRequest(data: RepoParams) {
  return createApiClient().delete(apiPath(ApiRouteTemplates.repo, data), DeleteRepoResponseValidator, { auth: 'required' })
}

export async function loadRepoCollaborationForRequest(data: RepoParams, signal?: AbortSignal) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repoMembers, data),
    RepositoryCollaborationResponseValidator,
    { auth: 'required', signal },
  )
}

export async function createRepoInviteForRequest({ owner, repo, ...body }: CreateRepoInviteInput) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.repoInvites, { owner, repo }),
    RepositoryInviteResponseValidator,
    { auth: 'required', body },
  )
}

export async function updateRepoMemberForRequest({ permissions, ...data }: UpdateRepoMemberInput) {
  return createApiClient().patch(
    apiPath(ApiRouteTemplates.repoMember, data),
    RepositoryMemberResponseValidator,
    { auth: 'required', body: { permissions } },
  )
}

export async function deleteRepoMemberForRequest(data: DeleteRepoMemberInput) {
  return createApiClient().delete(
    apiPath(ApiRouteTemplates.repoMember, data),
    RepositoryMemberResponseValidator,
    { auth: 'required' },
  )
}

export async function deleteRepoInviteForRequest(data: RepoInviteInput) {
  return createApiClient().delete(
    apiPath(ApiRouteTemplates.repoInvite, data),
    RepositoryInviteResponseValidator,
    { auth: 'required' },
  )
}

export async function createRepoInviteLinkForRequest(data: RepoInviteInput) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.repoInviteLinks, data),
    RepositoryInviteLinkResponseValidator,
    { auth: 'required' },
  )
}

export async function sendRepoInviteEmailForRequest(data: RepoInviteInput) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.repoInviteEmails, data),
    RepositoryInviteResponseValidator,
    { auth: 'required' },
  )
}

export async function loadRepoInviteForRequest(data: RepoInviteTokenInput) {
  return createApiClient().get(
    apiPath(ApiRouteTemplates.repositoryInvite, data),
    RepositoryInviteLandingResponseValidator,
    { auth: 'optional' },
  )
}

export async function acceptRepoInviteForRequest(data: RepoInviteTokenInput) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.repositoryInviteAccept, data),
    AcceptRepositoryInviteResponseValidator,
    { auth: 'required' },
  )
}
