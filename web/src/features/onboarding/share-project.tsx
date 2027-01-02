import type { ReadableRepoSummary, RepoListedFile, RepoParams } from '@/api/types'
import type { RepoConfigFileRule, RepoConfigResponse, VisibilityPreview } from '@/api/types.generated'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { mainScrollContainer } from '@/components/main-content'
import { PageContent } from '@/components/page-header'
import { Button } from '@/components/ui/button'
import { useRepoLayout, useRepoScope, useRepoViews } from '@/features/repo-detail/repo-layout-context'
import { invalidateRepoResources, resyncTopics } from '@/features/repo-detail/repo-resource'
import type { RepoRouteContext } from '@/features/repo-detail/repo-route-context'
import { preloadRepoFileList, useRepoFileList } from '@/features/repo-detail/use-repo-code-resources'
import { visibilityIdentity, visibilityResource } from '@/features/repo-detail/visibility-resource'
import { useHydrated } from '@/lib/use-hydrated'
import { resourceErrorMessage, useCachedResource } from '@/lib/use-cached-resource'
import { loadVisibility, previewVisibility, proposeVisibility, publishVisibility } from '@/routes/-visibility-actions'
import { useAuth } from '@clerk/tanstack-react-start'
import { Link, useNavigate } from '@tanstack/react-router'
import { ArrowLeft, ArrowRight, Bookmark, Eye, GitMerge, GitPullRequest, Globe, LoaderCircle, LockKeyhole, RefreshCw, TriangleAlert, UserRoundCheck, UsersRound } from 'lucide-react'
import { Fragment, useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { FileChoices, SetupSteps } from './file-choices'
import { ReviewFacts } from './review-access'
import { assignZone, matchingChoices, previewMatches, selectablePaths, simpleRules, starterZones, zoneOf, type Assignments } from './sharing'
import { ViewPreview } from './view-preview'

const version = { kind: 'main' } as const

export function canSetUp(repo: ReadableRepoSummary, view: string) {
  return repo.access.actor === 'Owner' && repo.access.can_change_file_visibility && repo.vcs_backend === 'native'
    && view === repo.access.view && repo.views.some(item => item.id === view && item.zones === 'all')
}

export function preloadSharing(params: RepoParams, { scope, viewerId, live: { repo }, view }: RepoRouteContext) {
  return Promise.all([
    preloadRepoFileList({ params, scope, repo, version, view }),
    viewerId && visibilityResource.ensure(visibilityIdentity(scope), String(repo.change_version),
      signal => loadVisibility({ data: { ...params, viewerId }, signal })),
  ])
}

export function ShareProject({ params, imported }: { params: RepoParams; imported: Assignments }) {
  const { repo } = useRepoLayout()
  const scope = useRepoScope(repo)
  const { userId } = useAuth()
  const hydrated = useHydrated()
  const { owner, repo: name } = params
  const content = useRepoFileList({ params, repo, version })
  const visibility = useCachedResource({
    resource: visibilityResource,
    identity: scope && userId ? visibilityIdentity(scope) : null,
    version: String(repo.change_version),
    load: useCallback((signal: AbortSignal) => loadVisibility({ data: { owner, repo: name, viewerId: userId }, signal }), [owner, name, userId]),
    fallbackError: 'Could not load sharing settings.',
  })
  const [published, setPublished] = useState<number | null>(null)
  const error = content.error ?? visibility.error
  return (
    <PageContent>
      <div className="@container mx-auto max-w-3xl space-y-5 text-sm wrap-anywhere">
        {published !== null ? <Published params={params} count={published} />
          : error ? <p role="alert">{error} <button type="button" className="underline" onClick={() => { content.retry(); visibility.retry() }}>Try again</button></p>
          : hydrated && content.value && visibility.value && scope && userId ? (
            <SharingForm imported={imported} config={visibility.value.config} files={content.value.files} params={params}
              viewerId={userId} scope={scope} onPublished={setPublished} refreshing={visibility.refreshing || content.refreshing} />
          ) : <p role="status">Loading your files…</p>}
        <Link className="inline-block py-2 text-muted-foreground hover:underline" params={params} to="/$owner/$repo">Back to repository</Link>
      </div>
    </PageContent>
  )
}

function SharingForm({ imported, config, files, params, viewerId, scope, refreshing, onPublished }: {
  imported: Assignments
  config: RepoConfigResponse
  files: RepoListedFile[]
  params: RepoParams
  viewerId: string
  scope: string
  refreshing: boolean
  onPublished: (count: number) => void
}) {
  const navigate = useNavigate()
  const views = useRepoViews()
  const { repo } = useRepoLayout()
  const base = config.config.files
  const zones = starterZones(views, base.default)
  const valid = useMemo(() => selectablePaths(files), [files])
  const original = simpleRules(base, valid, views.zones)
  const key = 'share:' + scope
  const [draft, setDraft] = useState(() => {
    if (imported.size && zones && !base.rules.length) {
      const paths = matchingChoices(imported, base, valid, zones)
      return { paths, hash: config.config_hash, skipped: imported.size !== paths.size }
    }
    try {
      const saved = sessionStorage.getItem(key)
      if (saved) {
        const value = JSON.parse(saved) as { hash: string; rules: RepoConfigFileRule[] }
        if (value.hash === config.config_hash && Array.isArray(value.rules)) {
          const paths = simpleRules({ default: base.default, rules: value.rules }, valid, views.zones)
          if (paths) return { paths, hash: value.hash }
        }
      }
    } catch {}
    return { paths: original ?? new Map<string, string>(), hash: config.config_hash }
  })
  const [review, setReview] = useState<{ preview: VisibilityPreview; version: number } | null>(null)
  const [confirmed, setConfirmed] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const [requestId, setRequestId] = useState<string>()
  const heading = useRef<HTMLHeadingElement>(null)
  const reviewing = !!review
  useLayoutEffect(() => {
    heading.current?.focus({ preventScroll: true })
    mainScrollContainer()?.scrollTo(0, 0)
  }, [reviewing])
  const advanced = <Link className="underline" params={params} search={{ section: 'visibility', visibility_id: requestId }} to="/$owner/$repo/settings">Open visibility requests</Link>
  if (!original || !zones || !config.access.can_change_file_visibility) {
    return <p>This project uses custom access rules. Review them before changing who can see your files. {advanced}</p>
  }
  const { paths } = draft
  const [zone] = zones
  const project = (next: Assignments) => files.map(file => valid.has(file.path) ? { path: file.path, label: zoneOf(next, file.path, base.default) } : file)
  const assigned = project(paths)
  const visible = assigned.filter(file => file.label === zone)
  const changed = paths.size !== original.size || [...paths].some(([path, label]) => original.get(path) !== label)
  const stale = draft.hash !== config.config_hash || [...paths.keys()].some(path => !valid.has(path)) || (review && review.version !== repo.change_version)
  const dataFor = (next: Assignments) => ({
    ...params,
    viewerId,
    body: { config_hash: draft.hash, files: { default: base.default, rules: [...next].map(([path, zone]) => ({ path, zone })) }, reason: 'Set file zones for ' + params.repo },
  })
  const license = files.find(file => valid.has(file.path) && /^\/licen[cs]e(\..+)?$/i.test(file.path))

  function edit(next: Assignments) {
    setDraft({ paths: next, hash: config.config_hash })
    setReview(null)
    setConfirmed(false)
    setError('')
    setRequestId(undefined)
  }

  const disabled = busy || !!stale || refreshing || !changed || (!!review && (!confirmed || !!error))

  async function check(next: Assignments) {
    if (busy || stale || refreshing) return
    setBusy(true)
    setError('')
    setConfirmed(false)
    try {
      const result = await previewVisibility({ data: dataFor(next) })
      if (!result.preview) return setError(result.error)
      if (!previewMatches(result.preview, files, project(next))) {
        return setError('The server found different files. Refresh and review your choices before publishing.')
      }
      setDraft({ paths: next, hash: draft.hash })
      setReview({ preview: result.preview, version: repo.change_version })
    } catch (cause) {
      setError(resourceErrorMessage(cause, 'Could not check your files. Try again.'))
    } finally {
      setBusy(false)
    }
  }

  async function submit() {
    if (disabled) return
    if (!review) return check(paths)
    setBusy(true)
    setError('')
    const data = dataFor(paths)
    try {
      const result = review.preview.can_publish
        ? await publishVisibility({ data: { ...data, expected: review.preview.preview_id } })
        : await proposeVisibility({ data })
      if (!result.request) {
        if ('request_id' in result && typeof result.request_id === 'string') setRequestId(result.request_id)
        return setError(result.error)
      }
      try { sessionStorage.removeItem(key) } catch {}
      invalidateRepoResources(scope, resyncTopics())
      if (result.request.status === 'approved') onPublished(visible.length)
      else await navigate({ params, to: '/$owner/$repo/settings', search: { section: 'visibility', visibility_id: result.request.id } })
    } catch (cause) {
      setError(resourceErrorMessage(cause, 'Check visibility requests before retrying. Your change may have been saved.'))
    } finally {
      setBusy(false)
    }
  }

  function saveDraft() {
    try {
      sessionStorage.setItem(key, JSON.stringify({ rules: dataFor(paths).body.files.rules, hash: draft.hash }))
      void navigate({ to: '/$owner', params: { owner: params.owner } })
    } catch {
      setError('Your browser could not save this selection. Keep this tab open to continue.')
    }
  }

  return (
    <>
      <SetupSteps step={review ? 3 : 2} />
      <div className="space-y-1.5">
        <h1 ref={heading} tabIndex={-1} className="page-title outline-none">{review ? 'Who sees what?' : 'Group files into zones'}</h1>
        <p className="text-muted-foreground">{review ? 'A view shows one or more zones. Switch views to see the files.' : 'Each file belongs to one zone. Views combine zones for different people.'}</p>
      </div>
      {draft.skipped && <p role="status">Some files changed during import. Check the remaining zones.</p>}
      <fieldset disabled={busy || !!stale} className="min-w-0">
        {!review ? <FileChoices files={files} zones={zones} paths={paths} onChange={edit} /> : (
          <div className="space-y-5">
            <ViewPreview files={assigned} views={views} zones={zones} params={params} paths={paths} />
            <div className="space-y-4">
              <ReviewFacts preview={review.preview} license={visible.length ? { name: license?.path.slice(1), shared: !!license && paths.get(license.path) === zone } : null}
                onShareLicense={license && (() => void check(assignZone(paths, license.path, zone, base.default, files)))} />
              {!review.preview.can_publish && <p className="flex items-center gap-3 font-medium"><UserRoundCheck aria-hidden className="size-4 shrink-0" />Another reviewer must approve this</p>}
              <label className="flex cursor-pointer items-start gap-3 rounded-lg border border-input p-4 font-medium has-checked:border-success-border has-checked:bg-success-soft">
                <input className="mt-0.5 size-4 shrink-0 accent-success" type="checkbox" checked={confirmed} onChange={event => setConfirmed(event.target.checked)} />
                {visible.length ? `Anyone can copy ${visible.length === 1 ? 'this file' : `these ${visible.length} files`}. I checked for secrets.` : 'I checked who can see my files.'}
              </label>
            </div>
          </div>
        )}
      </fieldset>
      {stale && <div role="alert" className="flex flex-wrap items-center gap-3 text-warning-strong"><TriangleAlert aria-hidden className="size-4 shrink-0" />Your files changed
        <Button size="sm" variant="secondary" type="button" onClick={() => edit(draft.hash === config.config_hash ? new Map([...paths].filter(([path]) => valid.has(path))) : original)}><RefreshCw />Review the latest files</Button></div>}
      {error && <p role="alert" className="text-destructive">{error} {advanced}</p>}
      <div className="flex flex-wrap items-center justify-between gap-3">
        {review ? <Button type="button" variant="secondary" disabled={busy || !!stale} onClick={() => edit(paths)}><ArrowLeft />Edit zones</Button>
          : <Button type="button" variant="ghost" disabled={busy || !!stale} onClick={saveDraft}><Bookmark />Save in this tab</Button>}
        <Button type="button" variant={review ? 'success' : 'default'} disabled={disabled} onClick={() => void submit()}>
          {busy && <LoaderCircle className="animate-spin" />}
          {!review ? 'See views' : !review.preview.can_publish ? 'Send for review' : !paths.size ? 'Make private' : visible.length ? 'Publish views' : 'Save views'} {review ? review.preview.can_publish && (visible.length ? <Globe /> : <LockKeyhole />) : <ArrowRight />}
        </Button>
      </div>
    </>
  )
}

const contributionSteps = [
  { icon: Globe, label: 'Anyone reads' },
  { icon: GitPullRequest, label: 'They suggest' },
  { icon: GitMerge, label: 'You decide' },
]

function Published({ params, count }: { params: RepoParams; count: number }) {
  const { anyone, definitions } = useRepoViews()
  const team = definitions.find(view => view.readers === 'assigned' && view.zones !== 'all')
  return (
    <>
      <SetupSteps step={4} />
      <h1 className="page-title">Your views are ready</h1>
      {team && <div className="flex flex-wrap gap-2">
        <Button asChild variant="secondary"><Link params={params} search={{ view: team.id }} to="/$owner/$repo/code"><UsersRound />Open {team.name} view</Link></Button>
        <Button asChild variant="secondary"><Link params={params} search={{ section: 'invite' }} to="/$owner/$repo/settings">Invite people</Link></Button>
      </div>}
      {!count && <p>No files are public.</p>}
      {count > 0 && anyone && <>
        <CopyableCodeBlock copyLabel="Copy public link" value={window.location.origin + '/' + params.owner + '/' + params.repo} />
        <div className="flex flex-wrap items-center gap-2">
          <Button asChild><Link params={params} search={{ view: anyone }} to="/$owner/$repo/code"><Eye />View as a visitor</Link></Button>
          <Button asChild variant="secondary"><Link params={params} to="/$owner/$repo/requests"><GitPullRequest />Review contributions</Link></Button>
        </div>
        <ol className="flex items-start justify-between gap-2 py-6 text-center text-[13px] font-medium sm:justify-start sm:gap-6">
          {contributionSteps.map(({ icon: Icon, label }, index) => (
            <Fragment key={label}>
              {index > 0 && <li aria-hidden className="mt-3.5 text-muted-foreground"><ArrowRight className="size-4" /></li>}
              <li className="grid justify-items-center gap-2">
                <span className="grid size-11 place-items-center rounded-full bg-success-soft text-success-strong"><Icon aria-hidden className="size-5" /></span>{label}
              </li>
            </Fragment>
          ))}
        </ol>
      </>}
    </>
  )
}
