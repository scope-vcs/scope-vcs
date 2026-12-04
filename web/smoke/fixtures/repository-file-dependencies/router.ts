export function useSearch({ select }: { select: (search: Record<string, unknown>) => unknown }) {
  return select({})
}

export function useNavigate() {
  return () => Promise.resolve()
}
