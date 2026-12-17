export function layoutColor(value: string, background: boolean) {
  if (value === 'var(--accent)') return background ? value : 'var(--theme-accent)'
  if (/^var\(--(foreground|background|surface|muted-foreground|border)\)$/.test(value)) return value
  throw new Error('Use a supported theme color.')
}

export function protectControlColors(stack: { style?: Record<string, string> }[]) {
  for (const { style } of stack) {
    if (!style) continue
    delete style.color
    delete style.backgroundColor
  }
}
