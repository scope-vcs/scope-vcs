import { useHydrated } from '@/lib/use-hydrated'
import { useUnixClock } from '@/lib/use-unix-clock'
import { requestAgeLabel } from './request-workspace-model'

export function RequestAgeLabel({ unix }: { unix: number }) {
  const hydrated = useHydrated()
  return requestAgeLabel(unix, useUnixClock(), hydrated)
}
