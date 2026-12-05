# GitHub App spike for Syncraft

**Researched:** 2026-12-06 · **API version in current docs:** `X-GitHub-Api-Version: 2026-03-10`
**Status key:** **[D]** = stated in official GitHub docs/changelog · **[U]** = unverified against a live
GitHub App (no credentials were used) · **[C]** = community report, not GitHub documentation.

No app code was written and nothing outside `docs/research/` was modified. No tokens were requested,
printed, or stored.

---

## TL;DR — what the plan gets wrong

| Assumption in the plan | Reality | Status |
|---|---|---|
| `repository_creation` permission may not exist | It exists: `repository_creation:write`, shipped 2026-10-13. It is the *correct minimal* permission for `POST /user/repos`. | [D] |
| "Repository creation W" replaces "Administration RW" | Partly. Creation yes; **collaborator add/remove and invitation listing still require `administration:write`** — there is no narrower permission for those. | [D] |
| New repo is automatically accessible to the installation | Documented as yes ("the app is automatically given access to repositories it creates"), but a community report says it fails with `repository_creation` on "only select repositories" installations. Design a fallback. | [D]+[C] |
| Disabling user-token expiry is a supported choice | Still possible *today* only as a **registration-time** checkbox, and **impossible for apps registered on/after 2027-01-05**. After creation the setting is one-way (opt-in only). | [D] |
| A collaborator can push with their own app user token without the app being installed on the owner's repo | Wrong. A GitHub App user token only reaches resources in accounts where **the app is installed**. | [D] |
| A GitHub App user token can accept a repo invitation | Not documented. The endpoint accepts user tokens only (never installation tokens), and the token's permission checks likely fail before the user is a collaborator. Needs a live test + browser fallback. | [U] |
| Install can be "All repositories" / "Any account" | Both valid. If the app requests repository permissions the installer must choose All repositories or pick specific ones; docs state no minimum, the UI enforces ≥1. | [D]/[U] |

---

## 1. Device flow (GitHub App)

**Prerequisite:** `Enable Device Flow` must be selected under *Identifying and authorizing users* in the
app settings; otherwise the flow fails with `device_flow_disabled`. [D]

### Step 1 — request codes

```
POST https://github.com/login/device/code
```

| Param | Where | Required | Notes |
|---|---|---|---|
| `client_id` | query/form | **Required** | The app **client ID**, not the app ID, not the client secret. |
| `scope` | query/form | Optional | Only `offline_access` is supported for GitHub Apps. It forces an expiring token + refresh token for that one authorization, regardless of app settings. |

Response (`expires_in: 900`, `interval: 5` defaults):

```json
{ "device_code": "…40 chars…", "user_code": "WDJB-MJHT",
  "verification_uri": "https://github.com/login/device",
  "expires_in": 900, "interval": 5 }
```

Headers: GitHub's docs describe these as **query parameters**; a form-encoded body (`Content-Type:
application/x-www-form-urlencoded`) is the OAuth 2.0 convention and what clients normally send — **not
explicitly documented for GitHub Apps [U]**. Send `Accept: application/json` or the response comes back as
`application/x-www-form-urlencoded` (`device_code=…&expires_in=900&…`). No `Authorization` header. [D]

### Step 2 — user action

Show `user_code` and open `https://github.com/login/device`. The code/flow is valid for 15 minutes
(900 s); after that you must start over. [D]

### Step 3 — poll for the token

```
POST https://github.com/login/oauth/access_token
  client_id=…&device_code=…&grant_type=urn:ietf:params:oauth:grant-type:device_code
```

Optional on this step: `repository_id` — "the ID of a single repository that the user access token can
access… use this parameter to restrict the access of the user access token further". Useful for a
single-world binding; ignored if the app or user cannot access the repo.

Poll **no faster than `interval`** (default 5 s). While pending, GitHub returns **HTTP 200** with an
`error` field — check the body, not the status code. [D]

| Error | Meaning / action |
|---|---|
| `authorization_pending` | Keep polling at `interval`. |
| `slow_down` | Add **5 s** to your interval permanently; the response carries the new `interval`. |
| `expired_token` | Device code dead ("you will see the `token_expired` error"); restart at step 1. |
| `access_denied` | User clicked cancel; the code is burned. |
| `incorrect_client_credentials` | Wrong client ID (device flow needs no client secret). |
| `incorrect_device_code` / `bad_verification_code` | Code wrong/expired/not from step 1; restart. |
| `unsupported_grant_type` | `grant_type` must be the device-code URN. |
| `device_flow_disabled` | Enable Device Flow in app settings. |
| `unverified_user_email` | User must verify their primary email. |

Success payload:

```json
{ "access_token": "ghu_…", "token_type": "bearer", "scope": "",
  "expires_in": 28800, "refresh_token": "ghr_…", "refresh_token_expires_in": 15897600 }
```

`scope` is **always the empty string** (GitHub Apps don't use scopes for permissions). If the app issues
non-expiring tokens, `expires_in` / `refresh_token` / `refresh_token_expires_in` are omitted. [D]

### Token expiry behavior

- Access token = **8 h** (`28800`), refresh token = **6 months** (`15897600`), fixed values. [D]
- Refresh rotates: "Once you use a refresh token, that refresh token and the old user access token will
  no longer work." Persist the new pair atomically. [D]
- Expired/rotated refresh → `bad_refresh_token` → full re-auth (device flow again). [D]

### Refresh — does it need the client secret?

```
POST https://github.com/login/oauth/access_token
  client_id=…&grant_type=refresh_token&refresh_token=ghr_…   (+ client_secret?)
```

Docs: `client_secret` is **"Required unless the user access token was generated using the device flow."**
Syncraft only uses the device flow, so **refresh does not require the client secret** — good, because a
desktop binary cannot keep one. (Separate GHES caveat: GHES may not support expiring tokens at all, so
never assume a refresh token is present in the response.) [D]

### Can expiration be disabled for a GitHub App?

| Mechanism | Effect |
|---|---|
| Registration checkbox **"Expire user authorization tokens"** | Deselect it to issue non-expiring tokens. "If Expire user authorization tokens is available, you can optionally deselect it…". [D] |
| **Optional Features → User-to-server token expiration → Opt-in** | Only turns expiration **on**; there is no documented UI to turn it off again. Treat as one-way. [D] |
| `scope=offline_access` | Per-authorization override that forces expiry + refresh token even when the app has it disabled. [D] |

**Hard deadline:** "Starting January 5, 2027, newly registered GitHub Apps and OAuth apps on GitHub.com
will only support expiring user access tokens. For these apps, you can't disable token expiration during
registration." — 30 days from this research date. Plan for 8-hour tokens + refresh as the only durable
design; a non-expiring token is a legacy escape hatch that will not be available to an app registered
after that date. Also: enabling expiration later does **not** retro-expire already-issued tokens; delete
them via `DELETE /applications/CLIENT_ID/token` or have users re-auth. [D]

---

## 2. Repository creation with a GitHub App user token

### Can an app user token call `POST /user/repos`?

Yes, as documented. The permission table maps `POST /user/repos` to **"Repository creation"** with access
`write` and token types **`UAT, IAT`**. The 2026-10-13 changelog explicitly lists "for the current user"
among the endpoints supported by `repository_creation:write`. [D]

The endpoint itself only mentions OAuth scopes: "OAuth app tokens and personal access tokens (classic) need
the `public_repo` or `repo` scope to create a public repository, and `repo` scope to create a private
repository." GitHub App user tokens have no scopes, so that sentence does not apply to them. [D]

```
POST /user/repos
{ "name": "syncraft-<slug>", "private": true, "auto_init": true,
  "description": "…", "has_issues": false, "has_wiki": false }
→ 201 Created (full Repository object)
```

Notable body fields: `name` (required), `private` (default `false`), `auto_init` (default `false` — set
`true` so the repo has a default branch and the Contents API has somewhere to commit), `description`,
`has_issues`/`has_wiki`/`has_projects`, `is_template`, `hash_algorithm`. Errors: `400`, `401`, `403`,
`404`, `422` (name taken / invalid), `451`. [D]

### Which permission is required?

| Permission | Level | Status |
|---|---|---|
| `repository_creation` | **write** | **Correct minimal choice.** "Allows the caller to create a repository in the account where it's granted." Covers org repos, template generation, forks, and `POST /user/repos`. [D] |
| `administration` | write | Still works, but grants deletion/transfer and every other admin endpoint. "If your app only needs 'Administration' permission to create repositories, request the 'Repository creation' permission instead." [D] |

Before 2026-10-13, `administration:write` was required; the new permission is a least-privilege split. [D]
Organization installs: "An app using this permission still requires an organization administrator to
install the app", and repository creation is one of three permission sets needing org-owner approval. [D]

### Does the app get access to the repo it creates?

Documented: **yes, automatically.**

- "If the app creates any repositories, the app will automatically be granted access to those repositories as well." [D]
- "Your app is automatically given access to repositories it creates." [D]
- Changelog: "When the repository is created, the app or user that created it will be given access to it." [D]

Caveat: an open community discussion, *"`repository_creation` permission: the app doesn't get access to the
repository it creates"* (#210736), reports the opposite on an app installed with "Only select repositories"
— the app cannot read the repo it just created with `repository_creation:write`, while it can with
`administration:write`. This is **[C]** and unconfirmed, but it is exactly the case Syncraft will hit if a
user picks "Only select repositories". **Mitigation:** after `POST /user/repos`, verify access with
`GET /repos/{owner}/{repo}` and, if it 404s, call
`PUT /user/installations/{installation_id}/repositories/{repository_id}` (user token, user must be repo
admin) to attach the repo explicitly. New since the same changelog: `installation_repositories:write`
lets a caller do that add/remove without broad `repo` scope. [D]

---

## 3. Collaborators

### Endpoints

| Action | Endpoint | Required app permission | Tokens | Result |
|---|---|---|---|---|
| Add / change | `PUT /repos/{owner}/{repo}/collaborators/{username}` body `{"permission":"push"}` | **Administration: write** | UAT, IAT | `201` new invitation created · `204` already a collaborator (or org member) · `403` · `422` |
| List | `GET /repos/{owner}/{repo}/collaborators` | **Metadata: read** | UAT, IAT | `200` array; `404` |
| Check one | `GET /repos/{owner}/{repo}/collaborators/{username}` | Metadata: read | UAT, IAT | `204` / `404` |
| Effective permission | `GET /repos/{owner}/{repo}/collaborators/{username}/permission` | Metadata: read | UAT, IAT | `200` (`permission`: legacy `admin`/`write`/`read`/`none`; `role_name`: exact role) |
| Remove | `DELETE /repos/{owner}/{repo}/collaborators/{username}` | Administration: write | UAT, IAT | `204` |

Notes that matter for Syncraft:

- `permission` is **"Only valid on organization-owned repositories"** and defaults to `push`. For a
  user-owned private repo the invite grants push by default; for org repos pass `"permission": "push"`
  explicitly. `push` is the level that can push commits; `pull` cannot. [D]
- "The invitee will receive a notification that they have been invited to the repository, which they must
  accept or decline." **A collaborator cannot push until the invitation is accepted.** [D]
- Rate limit: **50 invitations per repository per 24 h** (unlimited for org members of an org repo). [D]
- Removing a collaborator also "Cancels any outstanding invitations sent by the collaborator", unassigns
  issues, and in some cases deletes their forks. [D]

### Can a collaborator's own user token push without the app being installed on the owner's repo?

**No** — if the token is a GitHub App **user access token**. The docs are explicit:

- "The app can only access resources in an account where it is installed. If your app is only installed on
  a user's personal account, it cannot access resources in an organization that the user is a member of
  unless the app is also installed on that organization." [D]
- "a user access token can only access resources that both the user and app can access… if an app is
  granted access to repository `A` and `B`, and the user can access repository `B` and `C`, the user access
  token can access repository `B` but not `A` or `C`." [D]

Consequences for the "invite a friend to a world" flow:

1. The **owner** must install the app on their account with the world repo selected (or the app must have
   created it). Installation is per **account**, so this is the owner's install, not the collaborator's.
2. The **collaborator** must *authorize* the app (device flow) so they have a user token. Authorizing does
   **not** require installing: "An app does not need to be installed in order for a user to authorize the
   app." [D]
3. The collaborator's user token then has access to the owner's repo **only because the app is installed on
   the owner's account and that repo is in the installation**. The collaborator never installs anything.
4. If the owner's installation is "Only select repositories" and the repo is not in it, the collaborator
   gets `404`/`403` on API calls and cannot clone/push with that token.

### Installation token vs user access token (this is where designs break)

| | Installation token (`ghs_`) | User access token (`ghu_`) |
|---|---|---|
| Identity | The app/bot; no user context | The authorizing user, with the app's badge |
| Scope | Repositories in the installation, bounded by app permissions only | Intersection of *user's* access **and** app's install/permissions |
| Use for git | "use an installation or user access token to authenticate for HTTP-based Git access… request the 'Contents' repository permission… `git clone https://x-access-token:TOKEN@github.com/owner/repo.git`" | Same mechanics, but limited to repos the app can see |
| Commits attributed to | `app-name[bot]` | The user |

For a user's personal push you **must** use that user's `ghu_` token; the owner's installation token would
push as the bot and would not reflect the collaborator's authorship. And that user token needs the app
installed on the owner's account, per above. Also note that a `ghu_` token is at most the *user's* rights:
if the collaborator has only `push` on the repo, the token can push but cannot administer it. [D]

---

## 4. Invitations

| Purpose | Endpoint | Permission | Tokens |
|---|---|---|---|
| Pending invitations for **me** | `GET /user/repository_invitations` | Administration: read | **UAT only** |
| Accept | `PATCH /user/repository_invitations/{invitation_id}` | Administration: write | **UAT only** |
| Decline | `DELETE /user/repository_invitations/{invitation_id}` | Administration: write | **UAT only** |
| Pending invitations on **my repo** | `GET /repos/{owner}/{repo}/invitations` | Administration: read | UAT, IAT |
| Change an invitation's permission | `PATCH /repos/{owner}/{repo}/invitations/{invitation_id}` `{"permissions":"write"}` | Administration: write | UAT, IAT |
| Cancel an invitation | `DELETE /repos/{owner}/{repo}/invitations/{invitation_id}` | Administration: write | UAT, IAT |

Accept returns `204` (errors `304`, `403`, `404`, `409`, `451`); decline returns `204` (errors `304`, `403`,
`404`, `409`). `GET /user/repository_invitations` also returns `401`, `403`, `404`. [D]

Important: the **`repo:invite` scope is an OAuth-app concept**, not a GitHub App permission — "grants
targeted access to invitations without also granting access to repository code" only applies to OAuth app
tokens. GitHub App user tokens carry no scopes; the permission that gates these endpoints is
**Administration** (read to list, write to accept/decline). [D]

### Can a GitHub App user access token accept an invitation?

**Not documented, and probably not.** What is documented:

- Installation tokens are explicitly **not** allowed on `PATCH /user/repository_invitations/{id}` (token
  column says `UAT` only). So the app cannot accept on the user's behalf as itself. [D]
- A user token's reach is "resources in an account where it is installed" and "only has permissions that
  both the user and the app have". At accept time the invitee **is not yet a collaborator** on that repo,
  so the user half of the intersection is empty. [D]
- Nothing in the invitations docs says GitHub App user tokens are supported — the page only discusses
  OAuth scopes.

Expected result: `403 Resource not accessible by integration` or `404`. **[U] — must be verified live.**

**Recommendation:** treat API acceptance as best-effort and always provide the browser fallback: open
`https://github.com/{owner}/{repo}/invitations` (or the user's notifications page) and let the user click
Accept. If Syncraft truly needs programmatic acceptance for a repo the app is not installed on, the only
documented path is a **classic OAuth token with `repo:invite`**, i.e. a second, separate OAuth app —
a significant complexity increase for a desktop app; the browser fallback is the pragmatic choice.

---

## 5. Installation setup

| Question | Answer | Status |
|---|---|---|
| "All repositories" possible? | Yes: "If the app requires repository permissions, select **All repositories** or **Only select repositories**." | [D] |
| Must at least one repository be selected? | Effectively yes when the app requests repository permissions: the installer picks All, or picks specific repos from the dropdown. "If the app does not require repository permissions, these options will be omitted." Docs never state a minimum count; the UI enforces ≥1 for "Only select repositories". | [D]/[U] |
| "Any account"? | Yes. Registration offers "**Only on this account**" or "**Any account**". "Any account" is the public-app setting: "**Any account:** You can install this GitHub App on any account you control." Public apps cannot be made private again once installed elsewhere. | [D] |
| Can the app read all public repos regardless? | "The app will always have at least read-only access to all public repositories on GitHub." | [D] |
| Does install require the user to authorize (OAuth)? | No. `Request user authorization (OAuth) during installation` is optional; if set, the setup URL is unavailable and users land on the callback URL instead. | [D] |
| Setup URL redirect | Optional; `installation_id` is appended but **"Bad actors can hit this URL with a spoofed `installation_id`… you should not rely on the validity"** — confirm via `GET /user/installations` with the user's token. `Redirect on update` re-fires it when repos are added/removed. | [D] |
| Org-level friction | If the app requests Administration or Repository creation, an **organization owner must approve/install**; repo admins can later add their repos to an existing org installation. | [D] |

### First-run flow for a user-created private repo

1. Device-flow sign-in (`ghu_`) — this can happen **before** installation, since authorization doesn't
   require installation. [D]
2. Installation: app installed on the user's account, "All repositories" (simplest — future repos covered
   only if the app creates them, see below) or "Only select repositories".
3. `POST /user/repos` → app is auto-granted access to the repo it created. [D] Verify with
   `GET /repos/{owner}/{repo}`.
4. If the repo already existed and isn't in the installation: `PUT
   /user/installations/{installation_id}/repositories/{repository_id}` (user token, admin on repo), or send
   the user to the installation settings page. [D]
5. Cache `repository.id` (stable) rather than `full_name` (renames).

Gotcha: with "All repositories", repos created **by the user outside the app** are still included, but
repos the *app* creates are what the auto-grant text covers. With "Only select repositories", neither is
guaranteed except by the auto-grant sentence above — hence the verify-then-attach step.

---

## 6. Exact calls Syncraft should use

All requests: `Authorization: Bearer <ghu_ token>`, `Accept: application/vnd.github+json`,
`X-GitHub-Api-Version: 2026-03-10`, base `https://api.github.com`.

| # | Purpose | Call | App permission | Token |
|---|---|---|---|---|
| 1 | Current user | `GET /user` | none (account `email_addresses` for private email) | UAT |
| 2 | Create private world repo | `POST /user/repos` `{"name":"syncraft-<slug>","private":true,"auto_init":true}` | `repository_creation: write` | UAT |
| 3 | Repo metadata | `GET /repos/{owner}/{repo}` | `metadata: read` | UAT |
| 4 | Add collaborator (push) | `PUT /repos/{owner}/{repo}/collaborators/{username}` `{"permission":"push"}` | `administration: write` | UAT |
| 5 | List collaborators | `GET /repos/{owner}/{repo}/collaborators` | `metadata: read` | UAT |
| 6 | Remove collaborator | `DELETE /repos/{owner}/{repo}/collaborators/{username}` | `administration: write` | UAT |
| 7 | Pending invites for me | `GET /user/repository_invitations` | `administration: read` | UAT only |
| 8 | Accept invite (best effort) | `PATCH /user/repository_invitations/{invitation_id}` | `administration: write` | UAT only [U] |
| 9 | Read file | `GET /repos/{owner}/{repo}/contents/{path}?ref={branch}` | `contents: read` | UAT or IAT |
| 10 | Write file | `PUT /repos/{owner}/{repo}/contents/{path}` `{"message","content":base64,"sha"?,"branch"?}` | `contents: write` | UAT or IAT |
| 11 | My installations | `GET /user/installations` | none | UAT only |
| 12 | Repos in installation | `GET /user/installations/{installation_id}/repositories` | `metadata: read` | UAT only |
| 13 | Attach repo to installation | `PUT /user/installations/{installation_id}/repositories/{repository_id}` | `installation_repositories: write` (or admin) | UAT only |

Details worth encoding once:

- `POST /user/repos` is not idempotent: a duplicate name returns `422`. Slugify deterministically and treat
  `422` as "pick another slug / offer to attach the existing repo".
- Contents writes: `content` must be **base64**; updating an existing file **requires** the current blob
  `sha` (fetch via `GET /repos/{owner}/{repo}/contents/{path}` first) or you get `409`/`422`. Each write is
  one commit (plus one commit for the tree), so this API is not a bulk-upload mechanism.
- Contents read limits: ≤1 MB full features; 1–100 MB only `application/vnd.github.raw+json` (and `content`
  is empty with `encoding: "none"` in object mode); >100 MB unsupported. Directories cap at 1,000 entries. [D]
- Contents writes are serial: running create/update and delete in parallel conflicts by design.
- `PUT /repos/{owner}/{repo}/contents/{path}` requires the **Workflows** permission in addition to Contents
  if the path is inside `.github/workflows` — Syncraft should simply refuse to touch that directory.
- Git-over-HTTPS for world data (large binary files) is a different path: `Contents: write` is the stated
  permission, `git clone https://x-access-token:<token>@github.com/owner/repo.git`. A `ghu_` token works as
  the password; the docs describe `x-access-token` as the username.
- `GET /user` returns the private profile only with the right scopes for OAuth/PAT; for GitHub Apps it's the
  account permission `email_addresses` (read) that exposes email. `login`/`id` are always present.

---

## 7. Permission reality check against the plan

Plan: *Contents RW, Metadata R, Administration RW, Repository creation W, no webhooks, installable on any
account.*

| Claim | Verdict |
|---|---|
| `contents: read/write` | **Valid.** Required for contents read/write and for git-over-HTTPS. Also needed by collaborators to push. |
| `metadata: read` | **Valid and mandatory.** Metadata read-only is granted by default and cannot effectively be removed: "If you set the metadata permission to No access and select a permission that requires repository access, GitHub will override your selection and set the metadata permission back to Read-only." Needed for `GET /repos/{owner}/{repo}`, collaborator listing, `GET /repos/{owner}/{repo}/invitations`. |
| `administration: read/write` | **Valid.** Needed for add/remove collaborator and invitation listing/accept. **Over-privileged but unavoidable** — the same permission also permits repo deletion and transfer; there is no narrower permission for collaborator management. Read is enough only for listing. |
| `repository_creation: write` (`repository_creation` in the API's permissions object) | **Valid, and the plan is right to ask for it** — but it only arrived 2026-10-13. It does not exist as a *scope*; it is a fine-grained permission available to GitHub Apps and fine-grained PATs. Do **not** also request `administration:write` "just for creation". |
| "Repository creation W" as a substitute for "Administration RW" | **Wrong as stated.** Creation → `repository_creation:write`; collaborators and invitations → still `administration:write`. Keep both. |
| "no webhooks" | **Valid.** Deselect `Active` at registration: "if you do not want your app to receive webhook events, deselect Active". Note that `github_app_authorization` (user revokes the app) cannot be unsubscribed from — with webhooks disabled you simply won't receive it, so detect revocation lazily via `401 Bad Credentials`. |
| "installable on any account" | **Valid** ("Any account" = public app). Consequences: anyone can install it, so the app must not assume it owns the installation, and org installs of `administration`/`repository_creation` need org-owner approval. "All repositories" vs "selected" is the *installer's* choice and can change under you — always verify repo access rather than assuming. |
| "only touches repos it created" | Achievable but not enforceable by permission. `repository_creation:write` limits *creation*; `contents`/`administration` are repo-scoped and apply to **every repo in the installation**. If a user installs with "All repositories", the app can read/write/administrate all of them. Enforce the invariant in Syncraft (record the repo IDs it created, refuse to touch anything else) and document the honest permission story: "can access repos the user grants; Syncraft only ever touches `syncraft-*` repos it created." Do not claim the token is technically restricted. |

**Minimal defensible permission set:** `contents: write`, `metadata: read`, `administration: write`,
`repository_creation: write`, webhooks off. Optionally add `workflows: write` only if you will ever commit
under `.github/workflows` (don't).

---

## 8. Can any of this be tested without real credentials?

**Live GitHub: no.** Every call above needs a registered GitHub App (client ID), a real user to complete
the browser half of the device flow, and network access to `github.com`/`api.github.com`. The device flow
in particular cannot be completed headlessly — `authorization_pending` only clears after a human enters the
code. No fixture server can prove token-type behavior (UAT vs IAT), the `repository_creation` auto-grant,
or invitation acceptance; those are server-side policy decisions.

**What *is* testable offline:**

- URL/permission table as data → assert every call Syncraft makes has a permission in the manifest (guards
  against the plan drifting from reality).
- The device-flow poll state machine with a fake transport: `authorization_pending` loop, `slow_down`
  interval bump, `expired_token` restart, `access_denied` abort, timeout at `expires_in`.
- Token refresh/rotation bookkeeping and the "no refresh token means non-expiring" branch.
- `SecretString` redaction (`Debug`/`Display` already emit `[redacted]`) — assert no token reaches logs or
  error strings.
- Request/response JSON shapes against the documented example payloads in this file (contract tests).

**Current repo state:** `crates/syncraft-core` has 5 `#[test]`s in `models.rs` and no HTTP client; `reqwest`
appears only in `error.rs` (`From<reqwest::Error>`). `config.rs` resolves the client ID from
`SYNCRAFT_GITHUB_CLIENT_ID`, `config/app.toml`, or the app config dir, and `error.rs::github_not_configured`
already tells users to register an app "with Device Flow enabled". There is no GitHub integration code or
test to run, so nothing can be validated against a real API from this workspace.

---

## 9. Open questions that need a live spike

1. Does `PATCH /user/repository_invitations/{id}` with a `ghu_` token succeed when the app is installed on
   the inviting user's repo but the invitee is not yet a collaborator? Expected `403`/`404`.
2. Does an app with `repository_creation:write` (not `administration:write`), installed with "Only select
   repositories", get read access to a repo it creates via `POST /user/repos`? Docs say yes; discussion
   #210736 says no.
3. Is `POST /user/repos` really accepted with an **installation** token? The permissions table says
   `UAT, IAT`; a widely-cited integration write-up says installation tokens get
   `403 Resource not accessible by integration` because the endpoint has no user identity context. Syncraft
   only needs UAT, so this is informational — but do not build on the IAT path.
4. Exact `X-Accepted-GitHub-Permissions` advertised for `user/repository_invitations` with an app token —
   cheap to read from a failing response and settles (1).
5. Whether a non-expiring token can be re-enabled/disabled post-creation in the UI; docs only describe
   "Opt-in".

---

## Sources

- Device flow + errors + refresh + expiring tokens: <https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps>
- GitHub App user tokens, device flow, error codes: <https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-user-access-token-for-a-github-app>
- Refreshing user access tokens, 8 h / 6 months, client-secret exemption: <https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/refreshing-user-access-tokens>
- UAT scope/limits and installation requirement: <https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/authenticating-with-a-github-app-on-behalf-of-a-user>
- Registration (deselect *Expire user authorization tokens*, *Enable Device Flow*, visibility): <https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/registering-a-github-app>
- Optional features (opt-in only): <https://docs.github.com/en/apps/maintaining-github-apps/activating-optional-features-for-github-apps>
- Modifying a registration (device flow, permissions, webhooks, visibility): <https://docs.github.com/en/apps/maintaining-github-apps/modifying-a-github-app-registration>
- Choosing permissions (creation vs administration, auto-grant, git access): <https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/choosing-permissions-for-a-github-app>
- Setup URL / `installation_id` warning: <https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/about-the-setup-url>
- Installing your own app (All repositories / auto-grant): <https://docs.github.com/en/apps/using-github-apps/installing-your-own-github-app>
- Reviewing/modifying installed apps (auto-grant on later creation): <https://docs.github.com/en/apps/using-github-apps/reviewing-and-modifying-installed-github-apps>
- Per-endpoint permission + token-type (UAT/IAT) tables: <https://docs.github.com/en/rest/authentication/permissions-required-for-github-apps>
- Repositories (`POST /user/repos`, `GET /repos/{owner}/{repo}`): <https://docs.github.com/en/rest/repos/repos>
- Repository contents (`GET`/`PUT /repos/{owner}/{repo}/contents/{path}`, size limits): <https://docs.github.com/en/rest/repos/contents>
- Collaborators: <https://docs.github.com/en/rest/collaborators/collaborators>
- Repository invitations: <https://docs.github.com/en/rest/collaborators/invitations>
- Installations (`GET /user/installations`, add/remove repo): <https://docs.github.com/en/rest/apps/installations>
- Users (`GET /user`): <https://docs.github.com/en/rest/users/users>
- Making a GitHub App public or private ("Any account" = public, installable by anyone): <https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/making-a-github-app-public-or-private>
- Changelog, 2026-10-13 (`repository_creation:write`, `installation_repositories:write`, `offline_access`): <https://github.blog/changelog/2026-10-13-github-app-improvements-for-least-privilege-and-management/>
- Community report contradicting auto-grant: <https://github.com/orgs/community/discussions/210736> [C]
