import { loadOptionalResource } from '@/api/http'
import { createServerFn } from '@tanstack/react-start'
import { parseThemeUpdate, readTheme, themeTarget, writeTheme } from '@/api/themes'

export const loadTheme = createServerFn({ method: 'GET' })
  .validator(themeTarget)
  .handler(({ data }) => loadOptionalResource(() => readTheme(data)))

export const publishTheme = createServerFn({ method: 'POST' })
  .validator(parseThemeUpdate)
  .handler(({ data }) => writeTheme(data))
