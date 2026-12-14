import { createFileRoute } from '@tanstack/react-router'

export const Route = createFileRoute('/$owner/$repo/requests/')({ component: RequestSelection })

const SHORTCUTS = [
  ['j k', 'Move through requests'],
  ['/', 'Filter requests'],
  ['[', 'Collapse the list'],
] as const

function RequestSelection() {
  return (
    <div className="flex min-h-[100cqh] flex-1 flex-col justify-center px-(--app-inset) py-12">
      <div className="mx-auto w-full max-w-72">
        <h1 className="text-[15px] font-medium">Select a request</h1>
        <p className="mt-1 text-sm text-muted-foreground">Its discussion and changes open here.</p>
        <dl className="mt-6 grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 text-[13px] pointer-coarse:hidden">
          {SHORTCUTS.map(([keys, label]) => (
            <div className="contents" key={keys}>
              <dt className="flex gap-1">
                {keys.split(' ').map((key) => (
                  <kbd className="grid h-5 min-w-5 place-items-center rounded-sm border border-border px-1 font-sans text-[11px] text-muted-foreground" key={key}>
                    {key}
                  </kbd>
                ))}
              </dt>
              <dd className="text-muted-foreground">{label}</dd>
            </div>
          ))}
        </dl>
      </div>
    </div>
  )
}
