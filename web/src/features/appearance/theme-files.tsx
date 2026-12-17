import { useRef, useState } from 'react'
import { useAuth } from '@clerk/tanstack-react-start'
import { toast } from 'sonner'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { parseTheme, type Target } from './theme'

function collection(key: string) {
  try {
    const entries: unknown = JSON.parse(localStorage.getItem(key) ?? '[]')
    if (Array.isArray(entries)) return entries.filter((s): s is string => typeof s === 'string')
  } catch { return [] }
  return []
}

export function ThemeFiles({ source, target, change, valid }: {
  source: string; target: Target; change: (text: string) => void; valid: boolean
}) {
  const { userId } = useAuth()
  const key = 'scope-theme-library:' + userId
  const [saved, setSaved] = useState(() => collection(key))
  const [name, setName] = useState('')
  const file = useRef<HTMLInputElement>(null)

  function store(next: string[]) {
    try {
      localStorage.setItem(key, JSON.stringify(next))
      setSaved(next)
      return true
    } catch {
      toast.error('Could not save in this browser. Export a file instead.')
      return false
    }
  }

  function duplicate() {
    const copy = { ...parseTheme(source, target), name: name.trim() }
    Reflect.deleteProperty(copy, 'repositoryThemes')
    const text = JSON.stringify(copy, null, 2)
    try {
      parseTheme(text, 'repository')
      if (store([text, ...saved.filter(s => s !== text)])) {
        setName('')
        toast.success('Saved a copy in this browser')
      }
    } catch (error) {
      toast.error(error instanceof Error ? error.message : 'Invalid copy.')
    }
  }

  async function open(file: File) {
    try {
      if (file.size > 1024 * 1024) throw new Error('Use a library up to 1 MiB.')
      const text = await file.text()
      if (!text.trimStart().startsWith('[')) {
        if (file.size > 16384) throw new Error('Use a theme up to 16 KiB.')
        change(text)
        return
      }
      const entries: unknown = JSON.parse(text)
      if (!Array.isArray(entries) || !entries.length) throw new Error('Choose a library with named themes.')
      const copies = entries.map((item: unknown) => {
        const copy = JSON.stringify(item, null, 2)
        if (!parseTheme(copy, 'repository').name) throw new Error('Each theme needs a name.')
        return copy
      })
      if (store([...new Set([...copies, ...saved])])) toast.success('Imported theme library')
    } catch (error) {
      toast.error(error instanceof Error ? error.message : 'Could not open theme.')
    }
  }

  function download(library = false) {
    const text = library ? '[' + saved.join(',') + ']' : source
    const link = document.createElement('a')
    link.href = URL.createObjectURL(new Blob([text], { type: 'application/json' }))
    link.download = library ? 'themes.json' : 'theme.json'
    link.click()
    setTimeout(() => URL.revokeObjectURL(link.href), 1000)
  }

  return <details className="text-[13px]" open={new URLSearchParams(location.search).has('themePreview') || undefined}>
    <summary className="cursor-pointer font-medium hover:underline">Library and files</summary>
    <div className="mt-3 flex flex-wrap gap-2">
      <input hidden type="file" accept=".json,application/json" ref={file} onChange={event => {
        const chosen = event.target.files?.[0]
        if (chosen) void open(chosen)
        event.target.value = ''
      }} />
      <Button type="button" size="sm" variant="secondary" onClick={() => file.current?.click()}>Import JSON</Button>
      <Button type="button" size="sm" variant="secondary" onClick={() => download()}>Export JSON</Button>
      {saved.length > 0 && <Button type="button" size="sm" variant="secondary" onClick={() => download(true)}>Export library</Button>}
    </div>
    <div className="mt-3 flex gap-2">
      <Input className="h-8" aria-label="Copy name" placeholder="Name this copy" value={name} maxLength={80} onChange={event => setName(event.target.value)} />
      <Button type="button" size="sm" variant="secondary" disabled={!valid || !name.trim()} onClick={duplicate}>Save copy</Button>
    </div>
    {saved.length > 0 && <ul className="mt-3 divide-y">
      {saved.map(text => {
        try {
          const label = parseTheme(text, 'repository').name as string
          return <li key={text} className="flex items-center justify-between gap-2 py-2">
            <button type="button" className="min-w-0 text-left wrap-anywhere hover:underline" onClick={() => change(text)}>{label}</button>
            <button type="button" className="text-muted-foreground hover:text-foreground" onClick={() => store(saved.filter(item => item !== text))}>Remove</button>
          </li>
        } catch { return null }
      })}
    </ul>}
  </details>
}
