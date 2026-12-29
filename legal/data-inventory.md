# Personal data inventory

This inventory is the maintainer-facing source for the
[privacy policy](privacy-policy.md). Update both together when Scope starts
collecting new personal data, adds a service provider, or changes a retention
period.

Location analytics update prepared October 21, 2026, for a future release. This
inventory describes the planned data flow below; it does not record production
activation. The current privacy policy took effect November 18, 2026. Before
activation, verify PostHog's IP discard and location filtering settings, deliver
advance notice to account holders by email or in the product, and publish the
release's effective date in the privacy policy. Merging this change does not
activate collection.

## Data

| Data | Stored in | Retention | Deleted by |
| --- | --- | --- | --- |
| Handle, verified email, Clerk subject | `scope_users`, `scope_auth_identities`; Clerk | Until account deletion | Account deletion use case; Clerk user deletion effect |
| CLI session token hashes and labels | `scope_cli_sessions` and CLI login tables | Until account deletion or session expiry | Cascades with the user |
| Names, program IDs, last use and revocation of connected agents | `scope_agent_connections` | Until account deletion | Cascades with the user |
| Repository contents, including commit author names and emails | Postgres and repository object storage on Railway | Until repository deletion | Repository deletion and the object cleanup queue |
| Requests, revisions, discussions, replies, ratings | Postgres | Until repository deletion; authored work in other people's repositories remains with a null author after account deletion | Repository deletion; account deletion |
| Media attachments | Railway media bucket `scope-request-media` (US East) | Until repository deletion | Media cleanup |
| Repository invitations, invited email | `scope_repository_invites`, invite email delivery rows; sent through Resend | 30 days after acceptance, revocation or expiry | Invite retention pass |
| Workflow runs and logs mirrored from GitHub Actions: run, job and step details and job logs | Postgres: `scope_github_workflow_runs`, `scope_github_workflow_jobs`, `scope_github_workflow_job_logs` | 30 days after the run finishes; a run an open request still tests keeps its run and job rows without steps or logs until the request closes or merges | Workflow run retention pass in `api/src/retention.rs`, under the rule in `scope_domain::github::workflow_retention` |
| Database backups | Railway volume backups of production Postgres: daily kept 6 days, weekly kept 27 days | 42 days | Railway backup expiry |
| Product analytics events, including country, region and city after location analytics activation | PostHog US project, through the web `/e` proxy and backend transport | PostHog project retention, including retained approximate location | PostHog; signed-in events use opaque `scope_usr_…` IDs associated with Scope accounts; account deletion removes the user row but does not itself delete retained PostHog events |
| Browser visitor IP for planned approximate location enrichment | Passed temporarily through the web `/e` proxy from trusted hosting proxy headers to PostHog US; not retained as an analytics event property | Only for location enrichment; raw IP discarded from stored events, with latitude, longitude and postal codes removed | PostHog ingestion settings and location filtering, verified before activation |
| Server logs: request method, path, timing, errors; Railway HTTP logs also record client IP addresses | Railway logs | Railway log retention | Railway |
| Application logs and request traces: service log lines, which can include repository names, file paths and error details; spans with internal IDs, routes and timing | PostHog US project, sent by each service over OpenTelemetry | PostHog log and trace retention, 14 days by default | PostHog |

Planned location analytics measures where visitors use Scope at country, region
and city level to guide product improvements. It uses IP-based estimates, not browser GPS or
device location access. Backend events keep GeoIP enrichment disabled.
Railway's operational HTTP logs continue to include client IP addresses under
Railway's retention policy. Until location analytics is activated, the web
analytics proxy removes visitor IP addresses before forwarding to PostHog.

Analytics identifiers are pseudonymous. Signed-out events use a fresh random ID
held in page memory. Signed-in events use the internal Scope user ID. Approximate
location will follow the same association and retention as those events.

## Browser storage

| Key | Purpose | Consent needed |
| --- | --- | --- |
| Clerk cookies | Sign-in | No, strictly necessary |
| `scope-theme` in `localStorage` | Theme the user chose | No, user-requested |
| `scope-requests-sidebar` cookie, one year | Whether the user collapsed the requests sidebar, read during server rendering | No, user-requested |
| Attachment drafts in `sessionStorage` | Unsent attachments in the current tab | No, user-requested |
| `web/src/lib/home-flash.ts` values in `sessionStorage` | One-time notices shown after a redirect, cleared on read | No, strictly necessary |

Analytics IDs live in page memory only. Browser analytics, including planned
location collection, stops when Do Not Track or Global Privacy Control is set.
Adding any analytics or tracking storage requires a consent mechanism first.

## Service providers

| Provider | Purpose | Region |
| --- | --- | --- |
| Clerk | Authentication | US |
| Railway | Hosting, Postgres and its backups, object storage, logs | US |
| PostHog | Product analytics, planned approximate location enrichment, application logs and traces | US |
| Resend | Invitation email | US |

Vercel hosts DNS for scopevcs.com and receives no user data.
