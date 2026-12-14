import type { RepositoryMemberPermissions, ViewDefinition } from '@/api/types.generated'
import type { RepoViews } from '@/api/repo-views'
import { useId } from 'react'
import { permissionsForView, pushImpact, viewFiles } from './repo-member-permission-model'

export function ViewLabel({ view }: { view: ViewDefinition }) {
  return (
    <>
      <span className="font-medium">{view.name}</span>
      {view.name.toLowerCase() !== view.id && <code className="ml-1 text-xs text-muted-foreground">{view.id}</code>}
    </>
  )
}

export function MemberAccessSummary({
  permissions,
  views,
}: {
  permissions: RepositoryMemberPermissions
  views?: RepoViews
}) {
  const view = views?.get(permissions.view)
  const autoMerge = permissions.can_push && view && view.id !== views?.full
  return (
    <dl className="text-sm">
      <div className="grid gap-x-4 gap-y-1 py-2 sm:grid-cols-[var(--settings-label,9rem)_minmax(0,1fr)]">
        <dt className="font-medium">Read access</dt>
        <dd>
          {view && views ? (
            <>
              <ViewLabel view={view} />
              <p className={view.id === views.full ? 'text-warning-strong' : 'text-muted-foreground'}>
                {viewFiles(view, views)}
              </p>
            </>
          ) : <>Files in the <code>{permissions.view}</code> view</>}
        </dd>
      </div>
      <div className="grid gap-x-4 gap-y-1 py-2 sm:grid-cols-[var(--settings-label,9rem)_minmax(0,1fr)]">
        <dt className="font-medium">Changes</dt>
        <dd className={autoMerge ? 'font-medium text-warning-strong' : undefined}>{permissions.can_push
          ? pushImpact(permissions.view, views)
          : 'Propose changes for review. Direct pushes are off.'}</dd>
      </div>
      <div className="grid gap-x-4 gap-y-1 py-2 sm:grid-cols-[var(--settings-label,9rem)_minmax(0,1fr)]">
        <dt className="font-medium">File visibility</dt>
        <dd>{permissions.can_change_file_visibility ? 'Can change who can read files.' : 'Cannot change visibility rules.'}</dd>
      </div>
    </dl>
  )
}

export function PermissionEditor({
  disabled,
  onChange,
  permissions,
  views,
}: {
  disabled?: boolean
  onChange: (permissions: RepositoryMemberPermissions) => void
  permissions: RepositoryMemberPermissions | null
  views: RepoViews
}) {
  const group = useId()
  return (
    <fieldset className="min-w-0 text-sm wrap-anywhere" disabled={disabled}>
      <legend className="mb-2 font-medium">Which view can they read?</legend>
      <div>
        {views.definitions.map((view) => (
          <label className="-mx-2 flex cursor-pointer items-start gap-3 rounded-sm px-2 py-2 hover:bg-muted/60" key={view.id}>
            <input
              checked={permissions?.view === view.id}
              className="mt-1 shrink-0 accent-success"
              name={group}
              onChange={() => onChange(permissionsForView(view.id))}
              required
              type="radio"
              value={view.id}
            />
            <span>
              <ViewLabel view={view} />
              <span className={view.id === views.full ? 'block text-warning-strong' : 'block text-muted-foreground'}>
                {viewFiles(view, views)}
              </span>
            </span>
          </label>
        ))}
      </div>
      {permissions && (
        <div className="mt-4 space-y-3">
          <label className="flex cursor-pointer items-start gap-3">
            <input
              checked={permissions.can_push}
              className="mt-1 shrink-0 accent-success"
              onChange={(event) => onChange({ ...permissions, can_push: event.target.checked })}
              type="checkbox"
            />
            <span>
              <span className="font-medium">Allow direct pushes</span>
              {permissions.view !== views.full && (
                <span className={permissions.can_push ? 'block text-warning-strong' : 'block text-muted-foreground'}>
                  Pushes to main merge automatically without review.
                </span>
              )}
            </span>
          </label>
          {permissions.view === views.full && (
            <label className="flex cursor-pointer items-start gap-3">
              <input
                checked={permissions.can_change_file_visibility}
                className="mt-1 shrink-0 accent-success"
                onChange={(event) => onChange({ ...permissions, can_change_file_visibility: event.target.checked })}
                type="checkbox"
              />
              <span className="font-medium">Allow changes to who can read files</span>
            </label>
          )}
        </div>
      )}
    </fieldset>
  )
}
