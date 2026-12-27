export function GitHubPublicSharingConsent({
  approved,
  disabled,
  fullName,
  onChange,
}: {
  approved: boolean
  disabled: boolean
  fullName: string
  onChange: (approved: boolean) => void
}) {
  return (
    <>
      <p className="border-l-2 border-warning pl-3 font-medium text-warning-strong">
        Anyone can read everything Scope sends to {fullName}, including private requests
        and files from restricted views. Copies may remain public after you disconnect.
      </p>
      <label className="flex cursor-pointer items-start gap-3">
        <input
          checked={approved}
          className="mt-0.5 size-4 shrink-0 accent-success"
          disabled={disabled}
          onChange={(event) => onChange(event.target.checked)}
          required
          type="checkbox"
        />
        <span>I allow public sharing from all views with {fullName}, including future requests.</span>
      </label>
    </>
  )
}
