import { createFileRoute } from '@tanstack/react-router'

export const Route = createFileRoute('/$owner/$repo/runs')({
  validateSearch: (search: Record<string, unknown>): { workflow?: string } => ({
    workflow: typeof search.workflow === 'string' && search.workflow.trim() ? search.workflow : undefined,
  }),
})
