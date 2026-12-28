import { useId, useState, type ReactNode } from 'react'

type Trigger = {
  id: string
  'aria-controls': string
  'aria-expanded': boolean
  onClick: () => void
}

export function RequestDisclosure({ label, renderTrigger, renderPanel, defaultOpen = false }: {
  defaultOpen?: boolean
  label: string
  renderTrigger: (trigger: Trigger) => ReactNode
  renderPanel: (close: () => void) => ReactNode
}) {
  const [open, setOpen] = useState(defaultOpen)
  const id = useId()
  function close() {
    setOpen(false)
    document.getElementById(id + '-trigger')?.focus({ preventScroll: true })
  }
  return (
    <div className="contents" onKeyDown={(event) => {
      if (open && event.key === 'Escape' && !event.defaultPrevented) {
        event.preventDefault()
        close()
      }
    }}>
      {renderTrigger({ id: id + '-trigger', 'aria-controls': id, 'aria-expanded': open, onClick: () => setOpen(!open) })}
      {open && (
        <section aria-label={label} className="request-inline-panel" id={id}>
          {renderPanel(close)}
        </section>
      )}
    </div>
  )
}
