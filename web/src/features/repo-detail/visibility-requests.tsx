import { useAuth } from '@clerk/tanstack-react-start'
import { Link, useNavigate, useSearch } from '@tanstack/react-router'
import { ChevronRight, Plus, X } from 'lucide-react'
import { useCallback, useState, type SubmitEvent } from 'react'
import type { RepoParams } from '@/api/types'
import type { CreateVisibilityRequest, RepoConfigFileRule, RepoConfigResponse, VisibilityRequestSummary } from '@/api/types.generated'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Select } from '@/components/ui/select'
import { formatUnixDateUtc } from '@/lib/date-format'
import { deepEqual } from '@/lib/structural-sharing'
import { resourceErrorMessage, useCachedResource } from '@/lib/use-cached-resource'
import { decideVisibility, loadVisibility, proposeVisibility } from '@/routes/-visibility-actions'
import { useRepoLayout, useRepoScope, useRepoViews } from './repo-layout-context'
import { createRepoResource, invalidateRepoResources, repoResourceKey, resyncTopics } from './repo-resource'
import { discardOnRefreshError } from './repo-resource-fetch'
import { SettingsSection } from './repo-settings-sections'
import { VisibilityImpact } from './visibility-impact'

const route = '/$owner/$repo/settings'
const resource = createRepoResource<Awaited<ReturnType<typeof loadVisibility>>>({
  name: 'visibilityRequests',
  invalidatedBy: ['repository'],
  dropsValueOn: discardOnRefreshError,
  maxWeight: 4 * 1024 * 1024,
  weightOf: value => JSON.stringify(value).length * 2,
})

export function VisibilityRequests({ params }: { params: RepoParams }) {
  const { visibility_id: selected, before } = useSearch({ from: route })
  return <VisibilityPage key={JSON.stringify([params.owner, params.repo, selected, before])} params={params} selected={selected} before={before} />
}

function VisibilityPage({ params, selected, before }: { params: RepoParams; selected?: string; before?: string }) {
  const { repo } = useRepoLayout()
  const { userId } = useAuth()
  const scope = useRepoScope(repo)
  const navigate = useNavigate({ from: route })
  const { owner, repo: name } = params
  const load = useCallback((signal: AbortSignal) =>
    loadVisibility({ data: { owner, repo: name, viewerId: userId, id: selected, before }, signal }), [owner, name, userId, selected, before])
  const { value, error, refreshing, retry } = useCachedResource({
    identity: userId && scope ? repoResourceKey(scope, selected ?? ('list:' + (before ?? ''))) : null,
    resource, load, version: String(repo.change_version),
    fallbackError: 'Could not load visibility requests.',
  })
  const [editing, setEditing] = useState(false)
  const [busy, setBusy] = useState(false)
  const [failure, setFailure] = useState('')
  const request = value?.detail?.id === selected ? value?.detail : undefined
  const disabled = busy || refreshing || Boolean(error)

  async function save(mutation: ReturnType<typeof proposeVisibility>) {
    setBusy(true)
    setFailure('')
    try {
      const result = await mutation
      if (!result.request) {
        setFailure(result.error)
        retry()
        return
      }
      if (scope) invalidateRepoResources(scope, result.request.status === 'approved' ? resyncTopics() : [{ topic: 'repository' }])
      setEditing(false)
      if (selected !== result.request.id) void navigate({ search: { section: 'visibility', visibility_id: result.request.id } })
    } catch (reason) {
      setFailure(resourceErrorMessage(reason, 'Could not verify the result. Check the request list before retrying.'))
      retry()
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingsSection title="Visibility requests" action={selected ? (
      <Link className="text-foreground underline" params={params} to={route} search={{ section: 'visibility' }}>All requests</Link>
    ) : !editing && (
      <Button disabled={disabled || !value} size="sm" onClick={() => { setFailure(''); setEditing(true) }}>
        <Plus aria-hidden /> Propose changes
      </Button>
    )}>
      {error && <p role="alert">{error} <button className="underline" onClick={retry}>Try again</button></p>}
      {!value && !error && <p role="status">Loading requests…</p>}
      {value && selected && !request && <p role="status">{refreshing ? 'Loading request…' : 'This visibility request is unavailable.'}</p>}
      {request && value && (
        <article className="space-y-4 wrap-anywhere">
          <header>
            <h3 className="font-semibold whitespace-pre-wrap"><bdi>{request.reason}</bdi></h3>
            <Attribution request={request} />
          </header>
          <VisibilityImpact request={request} />
          {request.status === 'open' && (
            <>
              {request.needs_another_reviewer && !request.stale && (
                <p>A different reviewer with permission to change file visibility must approve this request.</p>
              )}
              {request.stale && (
                <div className="space-y-2">
                  <p className="text-warning-strong">The repository changed. Approval requires a new review.</p>
                  {deepEqual(value.config.config.files, request.before) ? (
                    <Button size="sm" disabled={disabled} onClick={() => void save(proposeVisibility({ data: {
                      ...params, viewerId: userId,
                      body: { config_hash: value.config.config_hash, files: request.after, reason: request.reason },
                    } }))}>Open a new request with these rules</Button>
                  ) : <p>The file rules changed too. Start from the latest rules in All requests.</p>}
                </div>
              )}
              {value.config.access.can_change_file_visibility && repo.access.can_change_file_visibility ? (
                <div className="flex flex-wrap gap-2">
                  {[true, false].map(approve => (
                    <Button key={String(approve)} disabled={disabled || (approve && (request.stale || request.needs_another_reviewer))} size="sm"
                      variant={approve ? 'success' : 'secondary'}
                      onClick={() => void save(decideVisibility({ data: {
                        ...params, viewerId: userId, request_id: request.id, body: { approve },
                      } }))}>
                      {approve ? 'Approve and apply' : 'Decline'}
                    </Button>
                  ))}
                </div>
              ) : <p className="text-muted-foreground">Only members with permission to change file visibility can decide this request.</p>}
            </>
          )}
        </article>
      )}
      {value && !selected && (editing ? (
        <Proposal config={value.config} saving={busy} submitDisabled={disabled}
          cancel={() => { setEditing(false); setFailure('') }}
          clearError={() => setFailure('')}
          submit={body => void save(proposeVisibility({ data: { ...params, viewerId: userId, body } }))} />
      ) : (
        <ul className="divide-y divide-border">
          {before && <li className="py-2"><Link className="underline" params={params} to={route} search={{ section: 'visibility' }}>Latest requests</Link></li>}
          {!before && !value.requests.length && <li className="text-muted-foreground">No visibility requests yet. Propose new rules to see which files and views would change.</li>}
          {value.requests.map(item => (
            <li key={item.id}>
              <Link className="-mx-2 flex items-center gap-2 rounded-sm px-2 py-3 hover:bg-muted/60 focus-visible:outline-2 focus-visible:outline-ring"
                params={params} to={route} search={{ section: 'visibility', visibility_id: item.id }}>
                <span className="min-w-0 flex-1">
                  <bdi className="line-clamp-2 font-medium wrap-anywhere">{item.reason}</bdi>
                  <Attribution request={item} />
                </span>
                {item.status === 'open' && <span className="text-xs font-medium">{item.stale ? 'Outdated' : 'Review'}</span>}
                <ChevronRight className="size-4 shrink-0 text-muted-foreground" aria-hidden />
              </Link>
            </li>
          ))}
          {value.next_before && (
            <li className="py-2">
              <Link className="underline" params={params} to={route} search={{ section: 'visibility', before: value.next_before }}>Older requests</Link>
            </li>
          )}
        </ul>
      ))}
      {failure && <p className="my-3 text-destructive" role="alert">{failure}</p>}
    </SettingsSection>
  )
}

function Attribution({ request }: { request: VisibilityRequestSummary }) {
  return (
    <span className="mt-1 block text-xs leading-5 text-muted-foreground">
      Proposed by {request.author === 'deleted account' ? 'a deleted account' : '@' + request.author} · {formatUnixDateUtc(request.created_at_unix)} UTC
      {request.status !== 'open' && (
        <span className="block">
          {request.status === 'approved' ? 'Approved' : 'Declined'} by {request.decided_by ? '@' + request.decided_by : 'a deleted account'} · {formatUnixDateUtc(request.decided_at_unix)} UTC
        </span>
      )}
    </span>
  )
}

function ruleRows(config: RepoConfigResponse) {
  return config.config.files.rules.map((rule, index) => ({ key: String(index), rule }))
}

function Proposal({ config, saving, submitDisabled, cancel, clearError, submit }: {
  config: RepoConfigResponse
  saving: boolean
  submitDisabled: boolean
  cancel: () => void
  clearError: () => void
  submit: (body: CreateVisibilityRequest) => void
}) {
  const [base, reset] = useState(config)
  const [zone, setZone] = useState(base.config.files.default)
  const [rows, setRows] = useState(() => ruleRows(base))
  const files = { default: zone, rules: rows.map(row => row.rule) }
  function edit(key: string, rule: RepoConfigFileRule) {
    setRows(rows.map(row => row.key === key ? { key, rule } : row))
  }
  const [reason, setReason] = useState('')
  const stale = base.config_hash !== config.config_hash
  const canSubmit = !submitDisabled && !stale && Boolean(reason.trim()) && !deepEqual(files, base.config.files)
  const views = useRepoViews()
  const options = views.zones.map(zone => (
    <option key={zone} value={zone}>{zone}{views.zoneKind(zone) === 'anyone' && ' · Anyone'}</option>
  ))
  const submitProposal = (event: SubmitEvent<HTMLFormElement>) => {
    event.preventDefault()
    if (canSubmit) submit({ config_hash: base.config_hash, files, reason: reason.trim() })
  }
  return (
    <form onSubmit={submitProposal} onChange={clearError}>
      <fieldset disabled={saving} className="min-w-0 space-y-4">
        <legend className="mb-4 text-muted-foreground">Opening a request shows the impact. Only approval changes access.</legend>
        <label className="flex flex-wrap items-center justify-between gap-2">
          Default zone for unmatched files
          <Select value={zone} onChange={event => setZone(event.target.value)}>{options}</Select>
        </label>
        <div>
          <h3 className="font-medium">File rules</h3>
          <p className="mt-1 mb-2 text-xs text-muted-foreground">Use a path like /README.md or a pattern like /api/**. More specific paths take priority. For duplicate paths, the last rule wins.</p>
          <ol className="space-y-2">
            {rows.map(({ key, rule }, index) => (
              <li key={key} className="grid grid-cols-[minmax(0,1fr)_2rem] items-center gap-2 sm:grid-cols-[minmax(0,1fr)_minmax(8rem,32%)_2rem]">
                <Input aria-label={`Path for rule ${index + 1}`} className="h-8 font-mono" value={rule.path} required
                  placeholder="/docs/**" onChange={event => edit(key, { ...rule, path: event.target.value })} />
                <Select aria-label={`Zone for rule ${index + 1}`} className="max-sm:col-start-1" value={rule.zone}
                  onChange={event => edit(key, { ...rule, zone: event.target.value })}>
                  {options}
                </Select>
                <Button aria-label={`Remove rule ${index + 1}`} className="max-sm:col-start-2 max-sm:row-start-1" size="icon-sm" variant="ghost" type="button"
                  onClick={() => setRows(rows.filter(row => row.key !== key))}><X aria-hidden /></Button>
              </li>
            ))}
          </ol>
          <Button className="mt-2" type="button" variant="secondary" size="sm"
            onClick={() => setRows([...rows, { key: crypto.randomUUID(), rule: { path: '', zone } }])}>
            <Plus aria-hidden /> Add rule
          </Button>
        </div>
        <label className="block font-medium">Why should access change?
          <Input className="mt-1" value={reason} onChange={event => setReason(event.target.value)} required />
        </label>
        {stale && <p role="alert">The rules changed while you were editing. Your draft is preserved.{' '}
          <button type="button" className="underline" onClick={() => { reset(config); setRows(ruleRows(config)); setZone(config.config.files.default) }}>Reset to latest rules</button>
        </p>}
        <div className="flex gap-2">
          <Button size="sm" type="submit" disabled={!canSubmit}>Open request</Button>
          <Button size="sm" type="button" variant="secondary" onClick={cancel}>Cancel</Button>
        </div>
      </fieldset>
    </form>
  )
}
