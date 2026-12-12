import type { RepositoryMemberPermissions, ViewDefinition, ViewId } from '../../api/types.generated'
import type { RepoViews } from '../../api/repo-views'

export function viewFiles(view: ViewDefinition, views: RepoViews) {
  const zones = views.zonesOf(view.id)
  if (zones === 'all') return 'Every file, including private files'
  return zones.length ? `Files labeled ${zones.map(views.zoneName).join(', ')}` : 'No files'
}

export function permissionsForView(view: ViewId): RepositoryMemberPermissions {
  return { view, can_push: false, can_change_file_visibility: false }
}

export function pushImpact(view: ViewId, views?: RepoViews) {
  if (!views?.get(view)) {
    return 'Direct pushes are allowed. In a limited view, pushes to main merge automatically without review.'
  }
  return view === views.full
    ? 'Direct pushes to the repository are allowed.'
    : 'Pushes to main create a request in this view that merges automatically without review.'
}

export function permissionSummaryText(permissions: RepositoryMemberPermissions, views: RepoViews) {
  return [
    `${views.name(permissions.view)} view`,
    !permissions.can_push ? 'No direct pushes'
      : permissions.view === views.full ? 'Direct pushes allowed' : 'Pushes to main merge automatically',
    ...(permissions.can_change_file_visibility ? ['Can change file visibility'] : []),
  ].join(' · ')
}
