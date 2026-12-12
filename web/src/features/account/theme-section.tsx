import { setThemePreference, THEME_PREFERENCES, useThemePreference } from '@/lib/use-theme-type'

export function ThemeSection() {
  const preference = useThemePreference()
  return (
    <section aria-labelledby="theme-title" className="flex flex-wrap items-center justify-between gap-3" id="theme">
      <div>
        <h2 className="text-lg font-semibold tracking-tight" id="theme-title">Theme</h2>
        <p className="text-[13px] text-muted-foreground">Saved in this browser.</p>
      </div>
      <div aria-label="Theme" className="flex gap-5 border-b border-border" role="group">
        {THEME_PREFERENCES.map(({ label, value }) => (
          <button
            aria-pressed={preference === value}
            className="-mb-px min-h-11 border-b-2 border-transparent text-sm text-muted-foreground hover:text-foreground aria-pressed:border-success-strong aria-pressed:text-foreground"
            key={value}
            onClick={() => setThemePreference(value)}
            type="button"
          >
            {label}
          </button>
        ))}
      </div>
    </section>
  )
}
