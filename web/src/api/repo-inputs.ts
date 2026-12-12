import type {
  CreateRepoInviteInput,
  RepoInviteInput,
  DeleteRepoMemberInput,
  RepoInviteTokenInput,
  UpdateRepoMemberInput,
  UpdateRepoMetadataInput,
} from './types'
import type { RepositoryMemberPermissions } from './types.generated'
import { parseViewId } from './repo-views'
import { parseRepoParams, requiredText } from './input-primitives'

export function parseUpdateRepoMetadataInput(input: unknown): UpdateRepoMetadataInput {
  const params = parseRepoParams(input)
  const data = input as Partial<UpdateRepoMetadataInput>
  if (
    data.description !== null && typeof data.description !== 'string' ||
    data.website_url !== null && typeof data.website_url !== 'string'
  ) {
    throw new Error('Repository description and website must be text or empty.')
  }
  return { ...params, description: data.description, website_url: data.website_url }
}

export function parseCreateRepoInviteInput(input: unknown): CreateRepoInviteInput {
  const params = parseRepoParams(input)
  const data = input as Partial<CreateRepoInviteInput>
  return { ...params, email: requiredText(data.email, 'Invite email is required.'), permissions: parseMemberPermissions(data.permissions) }
}

export function parseUpdateRepoMemberInput(input: unknown): UpdateRepoMemberInput {
  const params = parseRepoParams(input)
  const data = input as Partial<UpdateRepoMemberInput>
  return {
    ...params,
    member_user_id: requiredText(data.member_user_id, 'Repository member route is incomplete.'),
    permissions: parseMemberPermissions(data.permissions),
  }
}

export function parseDeleteRepoMemberInput(input: unknown): DeleteRepoMemberInput {
  const params = parseRepoParams(input)
  const data = input as Partial<DeleteRepoMemberInput>
  return {
    ...params,
    member_user_id: requiredText(data.member_user_id, 'Repository member route is incomplete.'),
  }
}

export function parseRepoInviteInput(input: unknown): RepoInviteInput {
  const params = parseRepoParams(input)
  const data = input as Partial<RepoInviteInput>
  return {
    ...params,
    invite_id: requiredText(data.invite_id, 'Repository invite route is incomplete.'),
  }
}

export function parseRepoInviteTokenInput(input: unknown): RepoInviteTokenInput {
  const data = input as Partial<RepoInviteTokenInput> | null
  return { token: requiredText(data?.token, 'Invite token is missing.') }
}

function parseMemberPermissions(input: unknown): RepositoryMemberPermissions {
  const data = input as Partial<RepositoryMemberPermissions> | null
  if (!data?.view) throw new Error('Select a repository view for the member.')
  return {
    can_change_file_visibility: data.can_change_file_visibility === true,
    can_push: data.can_push === true,
    view: parseViewId(data.view),
  }
}
