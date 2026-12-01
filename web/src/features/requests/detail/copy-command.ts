import { toast } from 'sonner'

export async function copyCommand(command: string) {
  try {
    await navigator.clipboard.writeText(command)
  } catch {
    toast.error('Copy failed')
    return
  }
  toast.success('Copied')
}
