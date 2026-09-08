# Hosted-service policy review

Prepared September 7, 2026. Production observations were taken September 8,
2026 UTC. Code reviewed at `c9f5703659cf54f259771280148851ce3ff05b41`.
Branch: `legal/service-policy-drafts`.

This package contains proposed text and implementation requirements. It does
not publish policies, change analytics, alter signup, delete data, or configure
provider retention. It is not a certification of legal compliance.

## Read these first

- [Privacy policy draft](privacy-policy.draft.md)
- [Terms of service draft](terms-of-service.draft.md)
- [Account deletion procedure draft](account-deletion-procedure.draft.md)

The privacy draft describes the intended controls after implementation. Its
analytics and account-deletion passages must not be published as current
capabilities before the checks below pass. Set the effective dates when the
policies actually take effect, not to this review's preparation date.

## Decisions already supplied by Adam

| Topic | Direction |
| --- | --- |
| Operator | Adam Blumoff personally; no company currently exists |
| Audience | U.S. launch; do not represent this as an implemented country restriction |
| Analytics | Keep PostHog, offer a settings opt-out, aim to avoid a popup |
| Signup | Open signup, minimum age 13; parent/guardian permission for minors |
| Contact | adamblumoff@gmail.com |
| Original code | Adam confirms he holds the rights and licenses it under Apache-2.0 |
| Service rules | Basic restrictions on unlawful conduct and abuse |

These do not need to be asked again. A provider retention fact is something to
verify, not a business decision to invent.

## What the additional inspection found

### Analytics must cover the API as well as the browser

[Browser initialization](../../web/src/analytics/analytics-root.tsx) enables
PostHog when production configuration is present. It uses local storage,
identifies signed-in visitors by Scope user ID, disables replay and automatic
capture, and sets `respect_dnt: true`.
[The privacy filter](../../web/src/analytics/privacy.ts) permits page views and
identity linkage, replaces specific URLs with general route categories, limits
campaign/referrer fields, and disables GeoIP enrichment. This does not establish
that the provider discards transport IPs.

[API analytics](../../api/src/product_analytics.rs) additionally captures account
creation, repository initialization, CLI session creation, request actions,
ratings, and discussions. It uses Scope user IDs, disables GeoIP, and requests
no person-profile processing. Properties include role, public/private audience,
score, anchored status, authentication method, and outcome. These are still
personal usage records, including records about activity in private requests.

Production `scope-web` and `scope-api` both have PostHog configuration using
`https://us.i.posthog.com`. This confirms configured destinations, not successful
delivery or the contents of the deployed web bundle. There is no account
analytics preference or common opt-out check in the inspected code. Browser
DNT currently does not govern the independent server events.

**Recommendation:** the account setting must stop optional analytics for that
account across web and API/CLI activity. A browser-only switch would not fulfill
the proposed promise. Keep a local control for signed-out visitors. Test privacy
signals separately from the durable account preference.

### Deletion is several operations, not one deadline

| Data/system | Verified behavior | Remaining check or work |
| --- | --- | --- |
| Scope account | [User records](../../crates/scope-postgres/src/db/entities/auth.rs) store email, handle, verification status, identities, and independent CLI credentials. [Clerk resolution](../../crates/scope-postgres/src/db/clerk_users.rs) can provision a Scope user during authentication. | No complete account deletion workflow found. Block concurrent access/recreation and cover references throughout the schema. |
| Repositories | [Repository deletion](../../crates/scope-postgres/src/db/repo_lifecycle.rs) removes active records and persists cleanup effects. [Cleanup processing](../../api/src/use_cases/content_cleanup.rs) retries failures and preserves referenced source objects. | Rehearse deletion through storage, Git segments, cache references, and outstanding jobs. A successful repository response is not proof that every stored copy is gone. |
| Application run history | [Scheduler](../../api/src/run_retention.rs) runs hourly with a 30-day cutoff and a batch limit of 100. [Pruning](../../crates/scope-postgres/src/db/run_retention.rs) removes terminal runs, attempts, and application logs and queues source cleanup. | Verify production processing and backlog. This cutoff does not govern all logs, caches, or backups. |
| Railway PostgreSQL | Production PITR status reports disabled and no archive bucket wired. Backup schedule query returns an empty list. Two manual volume backups are present. | Decide a finite retention policy and restore handling; do not confuse absence of schedules with absence of backups. |
| Railway object storage | API/worker and cache variables point to Railway's `t3.storageapi.dev` endpoint, region value `iad`. | Provider documentation lists bucket lifecycle configuration and object versioning as unsupported. Verify deletion behavior and provider residual-copy retention; do not propose an S3 lifecycle setting as an available fix here. |
| AWS runners | Worker configuration uses `us-east-1`. [CloudFormation source](../../deploy/aws/cloud-runner.yaml) specifies 14-day CloudWatch runner-log retention. | Live AWS log retention and deletion were not verified. Source configuration is not proof of the deployed setting. |
| Clerk | Authentication is used in source and configured in production. The local CLI session is expired. | Reauthenticate for private instance settings; verify account deletion UI, sessions, signup acceptance, logs, and individual-user backup retention. Do not substitute Clerk's own website privacy policy for its processing of Scope user data. |
| PostHog | Web and API are configured for the U.S. endpoint; no authenticated project-management connector is available in this session. | Verify actual event retention, IP discard, transformations/destinations, and deletion behavior for personless events and linked IDs. |
| Support email | Adam chose a Gmail contact address. | Establish a minimal request log and retention practice for support/deletion correspondence. No mailbox was inspected or message sent. |

The production PostgreSQL backups observed were:

| Backup | Created, UTC | Reported expiry, UTC |
| --- | --- | --- |
| `pre-northflank-cutover-2026-08-17` | 2026-08-18 02:35 | None |
| `Pre-Security-Patch Backup` | 2026-08-25 14:37 | 2026-09-24 14:37 |

The no-expiry snapshot is a concrete obstacle to a fixed backup-erasure promise.
No snapshot was removed or changed. Provider query evidence came from
`railway postgres pitr status`, `backup list`, and `schedule list`, scoped to
the production database IDs in
[the deployment manifest](../../.github/deployment-services.json).
Service-variable inspection returned only relevant configuration names and
non-secret host/region values; credentials are not part of this package.

Railway also lists `scope-media` and `scope-media-worker`, which are absent from
the current deployment manifest. Their current use and retention are unverified.
Include them in the final provider/data inventory if they still process Scope
user data; do not silently assume they are retired.

## Proposed commitments for Adam to review

1. **One account analytics preference.** An account opt-out covers API/CLI events
   and signed-in browser events. A signed-out opt-out stays local, survives
   navigation/reload, and is not silently overridden by signing in. DNT and GPC
   suppress optional analytics for the sending browser; they do not silently
   change the preference on unrelated devices. Authenticated server events from
   that browser must honor its signal too. CLI activity follows the account
   preference. No signup or identifying event should escape before these choices
   are resolved.
2. **Shared history remains unless a specific removal is required.** Account
   closure does not delete someone else's repository or rewrite all Git author
   history. Remove account access and unnecessary profile data; assess requests
   about personal information in shared content separately. Owned repositories
   require deletion or an explicitly supported handoff.
3. **Limited content permission.** Permission covers operating and securing
   Scope, hosted checks, caching, and backups. The draft excludes selling content
   and general-purpose AI training. It also proposes no sale of personal data or
   cross-context behavioral advertising. Verify provider contracts and configured
   destinations before adopting those promises.
4. **Basic service terms.** The draft includes no uptime/support guarantee, a
   narrow abuse policy, and warranty/damages limitations subject to applicable
   law. It adds no arbitration requirement, class-action waiver, dollar liability
   cap, selected state law, or chosen court. Those would need deliberate legal
   and business review, rather than guessing Adam's location.

Recommended backup direction: use a finite automatic schedule and give
exceptional manual snapshots a documented expiry. A daily schedule is a possible
starting point; Railway documents six-day retention for that schedule. Validate
recovery needs before changing it, and inventory other copies first. Choosing a
schedule alone does not establish a universal deletion deadline. This is a
proposal, not an infrastructure change.

## Implementation and publication gates

| Gate | Required result and evidence |
| --- | --- |
| Analytics preference | Domain-owned account preference, persisted through the existing account/resource owners. API capture checks it centrally. Thin settings and privacy-page controls share the same preference behavior. Avoid fetching separately from each component. |
| Analytics verification | Test signed-in opt-out across reload, navigation, another session, account switching, and CLI actions. Test signed-out storage persistence, tabs, sign-in, DNT/GPC, unknown preference, and failures. Check no browser or server capture occurs after opt-out takes effect. Keep valid cached account data while refreshing the preference. Turning off future capture must not claim to erase prior events. |
| Provider facts | Confirm PostHog retention/IP/destination configuration, Clerk user deletion and logs, live AWS log retention, Railway residual copies, and whether media services process data. Record actual observations and dates; do not fill unknowns with SDK defaults. |
| Account deletion | Implement and rehearse the [procedure](account-deletion-procedure.draft.md), including credential invalidation, account-recreation prevention, shared-content treatment, asynchronous providers, cache/object references, retry, and restore. A manual email intake is acceptable; the underlying removal still has to work. |
| Backup handling | Approve a finite policy, explicitly handle the no-expiry snapshot, record exceptions, and ensure restored data respects completed deletion requests. Verify changes in the actual production account. |
| Signup and age | Put clear links and affirmative Terms acceptance at signup through the existing Clerk flow. Record accepted policy version/time through a single owner. Check whether Clerk can expose direct account deletion that bypasses Scope cleanup. Make the 13+ rule and guardian requirement clear; define handling for known under-13 users. Avoid collecting full birth dates just to decorate the terms. |
| Policy publication | Approve wording, choose effective dates, expose public `/privacy` and `/terms`, and link them from signup and a minimal footer/account area. Preserve `/licenses`. Inspect desktop/mobile rendering and keyboard access in the running app before shipping. |
| Final accuracy | Check public text against deployed behavior, current notices, and provider settings. Have counsel review applicable laws, minors/assent, hosted-content obligations, and enforceability before claiming legal compliance. |

Proceed with implementation after Adam reviews the proposed promises. None of
the files here are wired into the application, and their presence does not
activate any policy or acceptance flow.

## Legal and provider basis

Sources checked September 7, 2026 local time. These describe requirements or
provider capabilities; they are not observations of private project settings.

- [FTC consumer privacy guidance](https://www.ftc.gov/business-guidance/privacy-security/consumer-privacy)
  emphasizes honoring privacy promises. This is why drafts must track actual
  data handling and implemented controls.
- [California DOJ's CalOPPA guidance](https://oag.ca.gov/sites/all/files/agweb/pdfs/cybersecurity/making_your_privacy_practices_public.pdf)
  addresses commercial online services collecting Californians' personal data,
  public privacy notices, and tracking disclosures. Being below CCPA business
  thresholds does not settle these separate notice duties. Applicability still
  needs review against the actual operation and audience.
- [FTC COPPA FAQ](https://www.ftc.gov/business-guidance/resources/complying-coppa-frequently-asked-questions)
  explains the actual-knowledge rule for general-audience services. A stated
  13+ minimum alone is not a complete response to known under-13 collection.
- [Clerk DPA, section 9](https://clerk.com/legal/dpa) describes deletion after
  contract termination or expiry. Its 90-day clause is not a per-end-user deletion
  SLA. [Clerk user management](https://clerk.com/docs/guides/users/managing)
  describes end-user deletion; confirm residual-copy handling separately.
- [PostHog data storage and deletion](https://posthog.com/docs/privacy/data-storage)
  documents project-level IP discard, linked identifiers, event deletion, and
  asynchronous completion. Deleting a person without its events is insufficient.
  [JavaScript usage](https://posthog.com/docs/libraries/js/usage) describes capture
  opt-out; it does not automatically govern Scope's Rust server client.
- [Railway backups](https://docs.railway.com/volumes/backups) documents scheduled
  volume backups: daily retained six days, weekly 27 days, monthly 89 days.
  Those defaults do not establish the expiry of observed manual snapshots.
  [Railway buckets](https://docs.railway.com/storage-buckets) documents unsupported
  lifecycle/versioning features and a separate 52-hour whole-bucket restoration
  window. That whole-bucket window is not an individual-object deletion SLA.

The no-popup approach remains the desired design. These checks do not establish
that opt-out is sufficient in every U.S. state or for every visitor. Confirm
applicable state rules, provider contract roles, and actual sharing before
adopting it. Public hosting also needs a review of applicable copyright/takedown
and abuse-report duties. An email abuse clause alone does not establish DMCA
safe-harbor eligibility or every required removal process.

## Licensing and validation

The existing Apache application, attribution, and distribution inventory are
documented in [licensing](../../docs/licensing.md). This branch leaves them intact and
does not change the root README. It does not independently certify ownership or
all upstream provenance. Recheck shipped notices when public policy routes ship.

This delivery is documentation only. All local Markdown links resolve, all four
files pass whitespace/final-newline checks, and the policy files are explicitly
marked as drafts. Factual claims were checked against the linked code and the
bounded provider reads described above. The working tree contains only these
four new documents. No application tests or live deletion experiments were run.
Browser and deletion rehearsals belong to the implementation gates above.
