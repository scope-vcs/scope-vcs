# Scope privacy policy

> Draft for Adam's review, prepared September 7, 2026. Not in effect and not
> ready to publish. The analytics controls and deletion process described below
> are proposed behavior. Resolve the publication gates in
> [the review notes](service-policy-review.md) before setting an effective date.

## Who operates Scope

Adam Blumoff operates Scope at scopevcs.com and its connected hosted API and
CLI services. Scope is a pre-alpha repository hosting and collaboration service
intended for a U.S. audience. For privacy questions or requests, email
[adamblumoff@gmail.com](mailto:adamblumoff@gmail.com).

This policy covers information handled by these hosted services. If you run your
own copy of Scope, that installation's operator controls its data practices.

## Information we collect and why

- **Account information.** Your email address, verification status, handle,
  internal account ID, and authentication-provider identifiers let us create
  your account, sign you in, and manage access. Clerk handles authentication
  information associated with your chosen sign-in method.
- **Repository and collaboration data.** We process the files, Git history,
  commit author information, requests, discussions, ratings, memberships, and
  invitations you submit so we can host repositories and support collaboration.
  Invitations can include another person's email address.
- **Runs and access information.** When you use hosted checks, we process the
  source needed for the run, its configuration, results, logs, and cached build
  data. We also maintain authentication and CLI access records. Information
  printed by your commands can appear in run logs.
- **Technical information.** Our hosting and authentication providers receive
  network information such as IP addresses and request metadata. We use
  operational and security records to run the service, investigate errors, and
  prevent abuse.
- **Usage analytics.** PostHog helps us understand page visits and use of account,
  CLI, repository, request, rating, and discussion features. Events can include
  an internal Scope user ID, browser/session identifiers, time, a general page
  category, referring site, campaign tags, and limited action details such as
  role, public/private audience, rating score, or outcome. These are linked usage
  records, not anonymous statistics.
- **Messages you send us.** We use your contact details and messages to respond
  to support, privacy, and abuse reports.

Scope's analytics event definitions exclude repository contents, discussion
text, email addresses, access tokens, and specific repository URLs. We disable
automatic click capture and session recording. Network delivery still reveals
an IP address to the receiving provider.

## Visibility and service providers

Other people can access information according to the repository, file, request,
and membership permissions you choose. Information made public can be copied
or downloaded. Removing it from Scope cannot recall copies held by others.

We use Clerk for authentication; Railway for application hosting, databases,
object storage, and related operations; Amazon Web Services for hosted check
execution and runner logs; PostHog for usage analytics; and Google Gmail for
messages sent to the contact address. Providers process information needed to
perform those services. Their infrastructure and subprocessors may process
information in the United States and other countries.

We may disclose information when required by law or when reasonably necessary
to investigate abuse, protect people and the service, or establish or defend
legal claims. We do not sell personal information or use it for cross-context
behavioral advertising.

## Analytics and browser storage choices

Authentication and essential browser storage support sign-in, security, and
your preferences. Optional analytics uses separate browser identifiers.

You can turn off **Usage analytics** in your account settings. That choice stops
future optional analytics for your account from the website and hosted API,
including actions made through the CLI. It applies across signed-in sessions.
It does not disable authentication, security logging, or the records needed to
perform actions you request.

Signed-out visitors can use the analytics control on this privacy page. That
choice applies to the current browser. Clearing browser storage or using
another browser can remove that local preference. A local opt-out remains in
effect when you sign in; the account control explains how to apply it to your
other sessions.

We treat browser Do Not Track and Global Privacy Control signals as requests
to disable optional analytics for that browser. The account control also
disables server analytics associated with CLI activity and other sessions.
Turning analytics off does not itself erase previously collected events. You
can request deletion by email.

## Retention and deletion

We keep account and repository data to provide the service while your account
and repositories remain active. Deleting a repository removes its active
repository record and schedules associated storage cleanup. Cleanup is
asynchronous and may take longer if a job fails and needs to retry. Shared
objects can remain while another valid reference needs them.

Completed run history and its application logs become eligible for cleanup
after 30 days. This is a cleanup policy, not a promise that every copy disappears
at exactly 30 days. Infrastructure logs, cached data, and provider records have
separate retention arrangements.

Email us to request access to, correction of, or deletion of personal
information, or to close your account. We may ask for information needed to
verify your control of the account. Do not send passwords or access tokens.
Account deletion requires resolving repositories you own. Contributions to
repositories controlled by other people, including Git commit history, may
remain; we assess requests concerning personal information in those records
separately.

Backups and provider systems can retain copies after active data is removed.
We may also retain limited information needed for legal obligations, security,
disputes, and handling the request. We will explain relevant limitations when
responding. We do not promise one deletion deadline for every system. Applicable
privacy rights and response deadlines still apply.

## Age, security, and changes

Scope is for people aged 13 or older. Minors need a parent or guardian's
permission. If you believe a child under 13 has supplied personal information,
contact us so we can investigate, stop further collection where appropriate,
and remove the information as required.

We use access controls and other safeguards to protect information, but no
service can guarantee complete security. Keep your own copies of important
repositories and avoid putting credentials in source files or logs.

We will post updates here with their effective date and provide a prominent
notice of material changes. Where a change requires consent, we will obtain it
before applying that change.
