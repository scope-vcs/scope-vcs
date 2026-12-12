import { useEffect, useState } from 'react'
import { toast } from 'sonner'

export async function writeClipboard(value: string) {
  try {
    await navigator.clipboard.writeText(value)
    return true
  } catch {
    return false
  }
}

export async function copyText(value: string) {
  if (!(await writeClipboard(value))) {
    toast.error('Copy failed')
    return false
  }
  toast.success('Copied')
  return true
}

export function useCopiedFlag(durationMs: number) {
  const [copied, setCopied] = useState(false)
  useEffect(() => {
    if (!copied) return
    const timer = window.setTimeout(() => setCopied(false), durationMs)
    return () => window.clearTimeout(timer)
  }, [copied, durationMs])
  return [copied, setCopied] as const
}
