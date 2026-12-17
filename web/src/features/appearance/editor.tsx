import { use, useState } from 'react'
import { useNavigate } from '@tanstack/react-router'
import { toast } from 'sonner'
import { Check } from 'lucide-react'
import type { RepoSummaryResponse } from '@/api/types.generated'
import { ThemeSwitch } from '@/components/site-footer'
import { Button } from '@/components/ui/button'
import { Select } from '@/components/ui/select'
import { useThemeType } from '@/lib/use-theme-type'
import { publishTheme } from '@/routes/-theme-actions'
import { PreviewContext } from './appearance'
import { Controls } from './controls'
import { Sample } from './sample'
import { ThemeFiles } from './theme-files'
import { useLayers } from './theme-resource'
import { contrastError, edit, field, guide, palettes, parseTheme, presets, resolve, surfaces, themeFields, type Layer, type Surface, type Target } from './theme'
import './editor.css'

type Props = { repo?: RepoSummaryResponse }
const pretty = (layer: Layer) => JSON.stringify(layer, null, 2)

export function ThemeEditor({ repo }: Props) {
  const model = useLayers(repo)
  const { preview } = use(PreviewContext)
  const owner = repo?.access.actor === 'Owner'
  const [target, select] = useState<Target>(() => {
    if (!repo) return 'account'
    if (preview) return preview.target
    return owner && new URLSearchParams(location.search).get('themePreview') === 'repository' ? 'repository' : 'personal'
  })
  const [drafts, setDrafts] = useState<Partial<Record<Target, { source: string; version: number }>>>(() =>
    preview ? { [preview.target]: preview } : {})
  const states = Object.values(model.states)
  const failed = states.find(state => state.status === 'failed') ?? states.find(state => state.error)
  return <section className={repo ? "theme-editor" : "theme-editor scroll-mt-20 py-6 md:py-8"} id="appearance" aria-label="Appearance">
    <div className="theme-heading">
      <h2>Appearance</h2>
      {owner ? <div className="theme-tabs" role="group" aria-label="Who sees this theme">
        <button type="button" aria-pressed={target === 'personal'} onClick={() => select('personal')}>For me</button>
        <button type="button" aria-pressed={target === 'repository'} onClick={() => select('repository')}>For everyone</button>
      </div> : !repo && <ThemeSwitch />}
    </div>
    {failed && <p role="alert">Couldn’t {failed.value ? 'refresh' : 'load'} appearance. <button type="button" className="underline" onClick={failed.retry}>Retry</button></p>}
    {failed?.status === 'failed' ? null : !model.states[target].value || states.some(s => s.status === 'loading')
        ? <p role="status">Loading themes…</p>
        : <Draft key={target} model={model} repo={repo} target={target} draft={drafts[target]}
          setDraft={draft => setDrafts(previous => ({ ...previous, [target]: draft }))} />}
  </section>
}

type DraftValue = { source: string; version: number } | undefined

function Draft({ repo, model, target, draft, setDraft }: Props & {
  model: ReturnType<typeof useLayers>; target: Target; draft: DraftValue; setDraft: (draft: DraftValue) => void
}) {
  const { states, layers } = model
  const { setPreview } = use(PreviewContext)
  const navigate = useNavigate()
  const personal = target === 'personal'
  const shared = target === 'repository'
  const current = states[target].value ?? { version: 0, theme: null }
  const baseline = pretty(layers[target] ?? {})
  const [page, setPage] = useState<Surface>('request')
  const [override, setOverride] = useState(false)
  const [advanced, setAdvanced] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const actual = useThemeType()
  const [alternate, flip] = useState(false)
  const mode = alternate ? (actual === 'dark' ? 'light' : 'dark') : actual
  const source = draft?.source ?? baseline
  const version = draft?.version ?? current.version
  const prefix = override ? 'surfaces.' + page + '.' : ''
  let layer: Layer = {}
  let invalid = ''
  try {
    layer = parseTheme(source, target)
  } catch (reason) {
    invalid = reason instanceof Error ? reason.message : 'Invalid JSON.'
  }
  const viewing = shared ? { repository: layer } : { ...layers, [target]: layer }
  const style = resolve(viewing, page)
  const controls = override ? style : resolve(viewing)
  const clear = !Object.keys(layer).length
  const problem = invalid || contrastIssue({ [target]: layer })
  const clash = personal && !problem ? contrastIssue(viewing) : ''
  const valid = !problem

  function change(text: string) {
    setPreview(null)
    setError('')
    setDraft({ source: text, version })
  }
  function update(next: Layer) { change(pretty(next)) }

  async function save() {
    setBusy(true)
    setError('')
    try {
      const result = await publishTheme({ data: {
        owner: repo?.owner_handle, repo: repo?.name, target, expected_version: version, theme: clear ? null : source,
      } })
      if (!result.value) {
        if (result.conflict) {
          states[target].retry()
          setError('This theme changed elsewhere. Export your draft before resetting to the latest version.')
        } else setError(result.message ?? 'Could not save theme.')
        return
      }
      model.saved(target, result.value)
      setPreview(null)
      setDraft(undefined)
      toast.success(clear ? 'Theme cleared' : shared ? 'Repository theme published' : 'Appearance saved')
    } catch {
      setError('Could not save the theme. Your draft is still here.')
    } finally {
      setBusy(false)
    }
  }

  return <fieldset disabled={busy} className="min-w-0">
    <p className="mt-1 text-[13px] text-muted-foreground">{shared ? 'Visible to all readers. Preview shows the shared theme without personal settings.'
      : personal ? 'Only you see these overrides in this repository.' : 'Your defaults across Scope. Individual repositories can add their own style.'}</p>
    {target === 'account' && <label className="mt-3 flex items-center gap-2 text-[13px]">
      <input type="checkbox" disabled={!!invalid} checked={layer.repositoryThemes !== false} onChange={e => update(edit(layer, 'repositoryThemes', e.target.checked ? undefined : false))} />
      Allow repository themes
    </label>}
    <div className="theme-presets" role="group" aria-label="Base theme">
      {Object.entries(presets).map(([name, preset]) => {
        const c = palettes[preset.palette as keyof typeof palettes][mode]
        const active = layer.extends === name
        return <button key={name} type="button" disabled={!!invalid} aria-pressed={active} aria-label={name.charAt(0).toUpperCase() + name.slice(1)}
          onClick={() => update(edit(layer, 'extends', active ? undefined : name))}>
          <span className="theme-strip">{[c.background, c.border, c.muted, c.foreground, c.accent].map(background => <i key={background} style={{ background }} />)}</span>
          {name} {active && <Check className="inline" size={14} />}
        </button>
      })}
    </div>
    <div className="theme-body">
      <div className="theme-fields">
        <div className="theme-tabs" role="group" aria-label="Theme editor">
          <button type="button" aria-pressed={!advanced} disabled={!!invalid} onClick={() => setAdvanced(false)}>Customize</button>
          <button type="button" aria-pressed={advanced} onClick={() => setAdvanced(true)}>JSON</button>
        </div>
        {advanced || invalid ? <Source source={source} change={change} target={target} layer={layer} invalid={invalid} /> : <>
          <label className="theme-field">Edit
            <Select value={override ? page : ''} onChange={event => {
              setOverride(!!event.target.value)
              if (event.target.value) setPage(event.target.value as Surface)
            }}>
              <option value="">All pages</option>
              {surfaces.map(name => <option key={name} value={name}>{name} only</option>)}
            </Select>
          </label>
          <Controls layer={layer} update={update} style={controls} mode={mode} prefix={prefix} />
        </>}
        <ThemeFiles source={source} target={target} change={text => { setAdvanced(true); change(text) }} valid={valid} />
      </div>
      <Sample style={style} surface={page} mode={mode} repo={repo} changeSurface={setPage} toggle={() => flip(!alternate)} />
    </div>
    {clash && <p className="mb-3 text-sm wrap-anywhere text-warning" role="status">
      {clash} Scope uses its default colors where the layers conflict. You can still save this theme.
    </p>}
    {(problem || error) && <p className="mb-3 text-sm wrap-anywhere text-danger" role="alert">{problem || error}</p>}
    <div className="theme-actions">
      <div className="flex gap-2">
        <Button type="button" size="sm" variant="ghost" disabled={!draft} onClick={() => {
          setDraft(undefined); setPreview(null); setError('')
        }}>Reset draft</Button>
        {current.theme && <Button type="button" size="sm" variant="ghost" onClick={() => update({})}>Clear theme</Button>}
      </div>
      <div className="flex flex-wrap gap-2">
        {repo && <Button size="sm" variant="secondary" type="button" disabled={!valid} onClick={() => {
          setPreview({ target, source, version })
          void navigate({ to: '/$owner/$repo', params: { owner: repo.owner_handle, repo: repo.name } })
        }}>Try on repository</Button>}
        <Button type="button" size="sm" onClick={() => void save()} disabled={!valid || source === baseline || (clear && !current.theme)}>
          {busy ? 'Saving…' : clear && current.theme ? 'Confirm clear' : shared ? 'Publish theme' : 'Save appearance'}
        </Button>
      </div>
    </div>
  </fieldset>
}

function contrastIssue(layers: Parameters<typeof resolve>[0]) {
  for (const surface of [undefined, ...surfaces]) {
    const resolved = resolve(layers, surface)
    const issue = contrastError(resolved, 'light') ?? contrastError(resolved, 'dark')
    if (issue) return (surface ? surface + ' · ' : '') + issue
  }
  return ''
}

function paths(fields: Layer, prefix = ''): string[] {
  return Object.entries(fields).flatMap(([key, value]) =>
    value && typeof value === 'object' && !Array.isArray(value)
      ? paths(value as Layer, prefix + key + '.') : [prefix + key])
}

function Source({ source, change, target, layer, invalid }: {
  source: string; change: (text: string) => void; target: Target; layer: Layer; invalid: string
}) {
  const [path, setPath] = useState('')
  const fields = themeFields(target)
  const keys = paths(fields)
  return <>
    <div className="flex items-center gap-2">
      <input className="h-8 min-w-0 flex-1 rounded-md border bg-card px-2 text-xs" placeholder="Find a property" list="theme-fields" value={path} aria-label="Find a property" onChange={e => setPath(e.target.value)} />
      <datalist id="theme-fields">{keys.map(key => <option key={key} value={key} />)}</datalist>
      <Button type="button" variant="secondary" size="sm" disabled={!!invalid || !keys.includes(path) || field(layer, path) !== undefined} onClick={() => {
        const rule = field(fields, path)
        const value: unknown = Array.isArray(rule) ? rule[0] : rule === 'name' ? 'My theme' : rule === 'radius' ? 6 : field(palettes.scope, path.split('colors.')[1] ?? '')
        change(pretty(edit(layer, path, value)))
        setPath('')
      }}>Insert</Button>
    </div>
    <textarea className="min-h-64 w-full rounded-md border bg-card p-3 font-mono text-xs" aria-label="Theme JSON" value={source} spellCheck={false} onChange={event => change(event.target.value)} />
    <details><summary>JSON reference</summary><p className="text-xs leading-5 text-muted-foreground">{guide}</p></details>
  </>
}
