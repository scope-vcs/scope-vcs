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
import type {
  AcceptRepositoryInviteResponse,
  RepositoryCollaborationResponse,
  RepositoryInviteResponse,
  RepositoryInviteLandingResponse,
  RepositoryInviteLinkResponse,
  RepositoryMemberResponse,
  RepoSummaryResponse,
} from './types.generated'
import { apiPath } from './paths'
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

export async function updateRepoMetadataForRequest(
  data: UpdateRepoMetadataInput,
): Promise<RepoSummaryResponse> {
  return createApiClient().patch(
    apiPath('repoMetadata', data),
    RepoSummaryResponseValidator,
    {
      auth: 'required',
      body: { description: data.description, website_url: data.website_url },
    },
  )
}

export async function deleteRepoForRequest(data: RepoParams) {
  return createApiClient().delete(
    apiPath('repo', data),
    DeleteRepoResponseValidator,
    { auth: 'required' },
  )
}

export async function loadRepoCollaborationForRequest(
  data: RepoParams,
  signal?: AbortSignal,
): Promise<RepositoryCollaborationResponse> {
  return createApiClient().get(
    apiPath('repoMembers', data),
    RepositoryCollaborationResponseValidator,
    { auth: 'required', signal },
  )
}

export async function createRepoInviteForRequest(
  data: CreateRepoInviteInput,
): Promise<RepositoryInviteResponse> {
  return createApiClient().post(
    apiPath('repoInvites', data),
    RepositoryInviteResponseValidator,
    {
      auth: 'required',
      body: {
        email: data.email,
        permissions: data.permissions,
      },
    },
  )
}

export async function updateRepoMemberForRequest(
  data: UpdateRepoMemberInput,
): Promise<RepositoryMemberResponse> {
  return createApiClient().patch(
    apiPath('repoMember', data),
    RepositoryMemberResponseValidator,
    {
      auth: 'required',
      body: {
        permissions: data.permissions,
      },
    },
  )
}

export async function deleteRepoMemberForRequest(
  data: DeleteRepoMemberInput,
): Promise<RepositoryMemberResponse> {
  return createApiClient().delete(
    apiPath('repoMember', data),
    RepositoryMemberResponseValidator,
    { auth: 'required' },
  )
}

export async function deleteRepoInviteForRequest(
  data: RepoInviteInput,
): Promise<RepositoryInviteResponse> {
  return createApiClient().delete(
    apiPath('repoInvite', data),
    RepositoryInviteResponseValidator,
    { auth: 'required' },
  )
}

export async function createRepoInviteLinkForRequest(
  data: RepoInviteInput,
): Promise<RepositoryInviteLinkResponse> {
  return createApiClient().post(
    apiPath('repoInviteLinks', data),
    RepositoryInviteLinkResponseValidator,
    { auth: 'required' },
  )
}

export async function sendRepoInviteEmailForRequest(
  data: RepoInviteInput,
): Promise<RepositoryInviteResponse> {
  return createApiClient().post(
    apiPath('repoInviteEmails', data),
    RepositoryInviteResponseValidator,
    { auth: 'required' },
  )
}

export async function loadRepoInviteForRequest(
  data: RepoInviteTokenInput,
): Promise<RepositoryInviteLandingResponse> {
  return createApiClient().get(
    apiPath('repositoryInvite', data),
    RepositoryInviteLandingResponseValidator,
    { auth: 'optional' },
  )
}

export async function acceptRepoInviteForRequest(
  data: RepoInviteTokenInput,
): Promise<AcceptRepositoryInviteResponse> {
  return createApiClient().post(
    apiPath('repositoryInviteAccept', data),
    AcceptRepositoryInviteResponseValidator,
    { auth: 'required' },
  )
}
