export function TerminalPermissions() {
  return (
    <p className="text-sm leading-6 text-muted-foreground">
      This terminal acts as you across Scope. It can create repositories, read private files,
      push changes, manage access and delete repositories where your permissions allow.
      Sessions expire after 30 days of inactivity.
    </p>
  )
}
