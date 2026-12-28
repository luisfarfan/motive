# H23 — platform connectors (connect an account, go live without pasting a key)

Status: **connector layer, core commands, MCP tools and studio panel built and
tested against local stand-in servers. Nothing here has contacted a real
platform, and the Keychain path could not run on this Mac** (it has no
team-signed identity; see "Not verified"). Platform facts below were read from
the official documentation on 2026-12-28.

A connector does four things for a stream destination: connect an account with
OAuth, fetch the ingest address and stream key through the platform's official
API, keep the tokens and the key only in the Keychain, and turn the result into
a normal Motive destination. It does **not** approve, select or start anything:
the destination it creates is an H14 draft, and starting an outside stream still
needs the owner's review and the one-use local confirmation in the app
(`docs/h14-destination-contract.md`).

## 1. What each platform officially allows a local app with no server

| Platform | Route in Motive | What the owner must supply | Official limit |
|---|---|---|---|
| Twitch | Device code grant, public client, no secret | Client ID of an app registered as **Public** | Refresh tokens of this flow are single-use and expire after 30 days; access tokens last about 4 hours |
| YouTube | OAuth for installed apps: PKCE (S256) and a loopback redirect on `127.0.0.1` | Client ID of an OAuth client of type **Desktop app**; its secret is optional and not confidential | With the consent screen in "Testing": 7-day authorizations and at most 100 test users. The channel must have live streaming enabled. Default quota 10,000 units/day |
| Kick | OAuth 2.1 with PKCE and a loopback redirect on a fixed port | Client ID **and client secret** of the owner's own app, and the exact redirect URI registered | Kick documents no public-client option: the secret is required for the code exchange and for every refresh |
| TikTok | Manual only (guided) | Nothing to register | No official API gives a stream key to a local app. Not implemented as a connector |
| Facebook Live | Not built | — | Optional in the brief. Needs an app with a secret and review; left out |

### Twitch
- `POST https://id.twitch.tv/oauth2/device` with `client_id` and `scopes`
  returns `device_code`, `user_code`, `verification_uri`, `expires_in` (1800)
  and `interval` (5). Motive shows the code; the owner types it on Twitch.
- Motive polls `POST /oauth2/token` with the device code grant type no faster
  than `interval`; `authorization_pending` keeps waiting and `slow_down` adds 5 s.
- The only scope requested is `channel:read:stream_key`.
- `GET /oauth2/validate` (header `OAuth <token>`) proves the token belongs to
  this Client ID and names the user. `GET /helix/streams/key` returns the key.
  `GET https://ingest.twitch.tv/ingests` (no authentication) lists the ingest
  servers; Motive uses the first `url_template_secure`.
- Refresh sends `client_id`, `grant_type=refresh_token` and the refresh token,
  with no secret. The new refresh token replaces the old one in the Keychain
  before anything else happens, because the old one is dead after one use.
- Twitch asks apps to validate tokens at start and hourly. Motive validates when
  it connects and refreshes when it uses the account (§5, decision 6); it does
  not run a background timer.

### YouTube Live
- Authorization at `https://accounts.google.com/o/oauth2/v2/auth` with
  `code_challenge` (S256), `state` and a redirect to
  `http://127.0.0.1:<free port>` that Motive listens on for at most 5 minutes.
  Token and revoke endpoints are `https://oauth2.googleapis.com/token` and
  `/revoke`.
- Scope: `https://www.googleapis.com/auth/youtube` (creating a stream and a
  broadcast needs write access; the read-only scope is not enough).
- Create destination: `liveStreams.list(mine)`; a stream titled "Motive" is
  reused, otherwise `liveStreams.insert` creates one (RTMP ingestion, variable
  resolution and frame rate, reusable). The destination comes from
  `cdn.ingestionInfo.rtmpsIngestionAddress` and the key from `streamName`.
- "Preparar emisión" is a separate, explicit step: `liveBroadcasts.insert`
  (title, privacy, audience declaration, `enableAutoStart` and `enableAutoStop`,
  monitor stream off) and `liveBroadcasts.bind` to the Motive stream. YouTube
  then goes live when it receives signal and ends when the signal stops.
- API errors `liveStreamingNotEnabled`, `insufficientLivePermissions`,
  `livePermissionBlocked` and quota errors are reported with their own Spanish
  explanation.

### Kick
- Authorization at `https://id.kick.com/oauth/authorize`, token at
  `/oauth/token`, revoke at `/oauth/revoke`. Scopes: `user:read channel:read
  streamkey:read`.
- The redirect URI must match exactly. Motive listens on
  `http://localhost:47821/callback` (IPv4 and IPv6 loopback). The port can be
  changed only in the local file (`redirect_port`).
- `GET https://api.kick.com/public/v1/users` names the account and
  `GET /public/v1/channels` returns `stream.url` and `stream.key`.
- The client secret is the owner's own. It is typed once in the studio panel,
  stored in the Keychain and never shipped, logged, exported or sent to an agent.

### TikTok
TikTok publishes no developer API for obtaining a stream key, and the two
official help pages about streaming software did not serve readable text to an
automated fetch on 2026-12-28, so nothing about them is asserted here. The panel
therefore offers only the honest route: copy the server URL and the key from
TikTok's own LIVE tools and create a normal RTMPS destination by hand. Two real
obstacles are stated in the panel rather than hidden: Motive only sends RTMPS,
and its key policy (H14) rejects keys containing `?` or `&`. Whether TikTok's
keys fit is **not verified**. No unofficial or scraped endpoint is used.

### No ingest presets
The brief suggested ingest presets for manual flows. The official pages do not
publish a fixed RTMPS address to hard-code: YouTube says to copy the RTMPS URL
from Live Control Room, and Twitch documents a per-server format plus the ingest
list API. Motive therefore ships no preset hosts; an address either comes from
the platform's API for the connected account or is typed by the owner.

## 2. What the owner must register, and where the Client IDs go

Motive ships no Client ID and no secret. Each is the owner's own registration.

| Platform | Where | What to register |
|---|---|---|
| Twitch | `https://dev.twitch.tv/console/apps` | A new application with client type **Public**. Any OAuth redirect URL is accepted by the form (for example `http://localhost`); the device flow does not use it. Copy the Client ID |
| YouTube | `https://console.cloud.google.com/apis/credentials` | A Google Cloud project with **YouTube Data API v3** enabled, an OAuth consent screen (in "Testing", add your Google account as a test user) and an OAuth client of type **Desktop app**. Copy the Client ID. Save the client secret too only if Google refuses the exchange without it |
| Kick | `https://kick.com/settings/developer` | Two-factor authentication on the account, then an app with redirect URI exactly `http://localhost:47821/callback` and the three scopes above. Copy the Client ID and the client secret |
| TikTok | — | Nothing |

Three equivalent places to put a **Client ID**:

1. The studio: title bar → account icon → "Cuentas conectadas" → "Configurar".
2. CLI or MCP: `motive ctl '{"op":"configure_connector","platform":"twitch","client_id":"…"}'`.
3. The private file `<data>/connectors/config.json`, where `<data>` is `var/`
   in a development checkout and
   `~/Library/Application Support/local.motive.studio` in the portable app:

```json
{"version":1,"platforms":{
  "twitch":{"client_id":"…"},
  "youtube":{"client_id":"….apps.googleusercontent.com"},
  "kick":{"client_id":"…","redirect_port":47821}}}
```

The file is created `0600` inside a `0700` directory and is read at startup. A
**client secret** has exactly one entry point, the masked field in the studio
panel; the file only ever holds an opaque Keychain reference
(`client_secret_ref`). The Client ID of a connected account cannot be changed
until that account is disconnected.

## 3. Commands, MCP tools and UI

Core operations (so CLI and MCP get them through the one `Production` owner):

| Operation | Effect |
|---|---|
| `connectors` | Query. Per platform: configured app, what is missing, account metadata, job in progress, last result, the official limit in Spanish. Never a token, secret or key |
| `configure_connector {platform, client_id\|null}` | Saves or clears the public Client ID |
| `connect_account {platform}` | Starts the official authorization. The owner finishes it in the browser |
| `cancel_connector_job {platform}` | Asks the running job to stop |
| `refresh_connector {platform}` | Renews the token now |
| `sync_connector_destination {platform}` | Fetches ingest and key, stores the key, creates or updates the **draft** destination `<platform>-<login>` |
| `prepare_connector_broadcast {platform, title, privacy, made_for_kids}` | YouTube only |
| `disconnect_account {platform}` | Revokes at the platform if it answers, deletes the tokens. Marked destructive for MCP clients |

Every command is closed (`deny_unknown_fields`): there is no field that could
carry a secret, an endpoint or a redirect port. The same eight names are MCP
tools. Jobs are asynchronous; results appear under `last` in `connectors`.

Studio: a new account button in the title bar opens the "Cuentas conectadas"
popover, and "Destinos RTMPS" links to it. One flat card per platform shows a
state chip (green only for a connected account, amber for attention), what is
missing with the registration steps, the authorization step (the device code or
the "open authorization page" button), the connected account with its
destination, the YouTube broadcast form and the TikTok manual route. All text is
Spanish. The design canvases in `design/claude-design/` do not draw this screen,
so it follows `design/direction.md` directly: the light room, thin lines instead
of elevated cards, one meaning per signal colour, and no red.

## 4. Security model

- **Agents never see a secret.** Tokens, client secrets and stream keys exist
  only inside a connector worker thread and in the Keychain. `Secret` has no
  `Clone`, `Serialize` or readable `Debug` and wipes itself on drop. A worker
  reports only a fixed error code, so no library message can carry request data.
- **Stream keys are write-only from Rust.** The key is stored in the existing
  H14 streaming service under the destination's canonical v2 binding; the bridge
  refuses to load a `kc_` reference, so only the native RTMPS service can read it.
- **Tokens** live in a separate Keychain service, `local.motive.connectors.v1`,
  under opaque `ct_<uuid>` references bound to platform, account and Client ID.
- **No agent can start a stream.** A synced destination is a draft and is not
  selected. Review, approval, selection and the one-use start confirmation stay
  local, exactly as in H14.
- **Where a destination may point.** An ingest address from an API must be
  `rtmps://` and its host must belong to the platform (Twitch: `.live-video.net`,
  `.twitch.tv`; YouTube: `.youtube.com`; Kick: `.live-video.net`, `.kick.com`).
  Anything else is refused and no key is kept.
- **Where the browser may be sent.** Only an `https` page of the platform's own
  authorization host. The app never opens a browser by itself: the owner presses
  the button. That also means an agent calling `connect_account` cannot open one.
- **Transport.** An ephemeral `NSURLSession` with no cookies, cache or
  credential storage; redirects are refused; replies over 1 MiB are refused;
  20 s timeout. Only `https` is allowed, except the loopback stand-ins below.
- **Stand-in endpoints** can be set only in the private file (`endpoints`), must
  be `http://127.0.0.1:<port>`, and are shown in the panel with a warning. They
  cannot redirect Motive to another machine, and the ingest allowlist still applies.
- **Closing** cancels running jobs and waits for them, so a token that was just
  stored never loses its account record.
- **A grant that cannot be kept is given back.** If the Keychain refuses the
  token after the platform issued it, Motive revokes it at the platform.

## 5. Decisions

1. **Networking in Rust workers over a native `NSURLSession` bridge.** No new
   crate, so `Cargo.toml` and `Cargo.lock` are untouched and six branches do not
   collide there. Cost: tokens pass through Rust memory, which H14 avoided for
   stream keys. That is why keys stay write-only and tokens get their own service.
2. **The Twitch flow is re-implemented, not imported from motive-connect.** Same
   approach (device code, public client, stand-in written from the docs); no
   dependency on that repository, which was only read.
3. **Client IDs travel through commands; secrets and endpoints never do.** A
   Client ID is public. The client secret is local-UI only.
4. **The client secret is typed in a masked GPUI field**, not a native secure
   sheet. H14 keeps stream keys out of GPUI entirely; an app's client secret is
   less sensitive and Kick cannot work without it. The field is emptied before
   the value is stored. A native sheet would be the stricter follow-up.
5. **One account per platform.** Enough for the brief and keeps the file simple.
6. **No background network.** Tokens are refreshed when used (if under 2 minutes
   remain, or once after a 401) and on "Renovar permiso". Motive never contacts
   a platform on its own. Consequence: an account left unused for 30 days
   (Twitch) or 7 days (YouTube in "Testing") must be reconnected, and the card
   says so.
7. **Re-syncing returns the destination to draft** and deletes the superseded
   key only after the new one is linked. A destination with the same ID that the
   account did not create is never overwritten (`DESTINATION_ID_CONFLICT`).
8. **Disconnect keeps the destination and its key.** It is the owner's approved
   destination; removing it is a separate, explicit action in "Destinos RTMPS".
9. **First Twitch ingest entry.** Twitch does not document how to choose among
   `ingests`; Motive takes the first secure template.
10. **Kick ingest without a path gets `/app`.** Kick's docs do not say whether
    `stream.url` includes the application; its ingest is Amazon IVS, whose
    application is `/app`. Unverified against a real account.
11. **YouTube broadcasts default to private and require an explicit audience
    choice.** Nothing is made public by default and the "made for kids"
    declaration is never guessed.
12. **Google's revoke takes the token in the form body**, not in the URL shown
    in Google's sample, so a token never appears in a URL.
13. **The team-signed identity is required, as in H14.** An unsigned or ad hoc
    signed copy can run the whole flow but cannot store anything; it fails with
    `CREDENTIAL_SIGNED_IDENTITY_REQUIRED` and keeps nothing.
14. **Setup is folded by default in the panel.** The first version unfolded the
    registration steps whenever something was missing and one card filled the
    whole popover; the capture of the real app showed it, so cards now show one
    line and a "Configurar" button.

## 6. Verification

Run on 2026-12-28 on this Mac (Apple M1 Pro), branch
`claude/feat-platform-connectors-023858`.

| Check | Result |
|---|---|
| `RUSTUP_TOOLCHAIN=1.99.1 cargo test --locked` | **PASS**, 160 tests, 0 failed, no warnings |
| Connector tests inside that run (`cargo test --locked connectors`) | **PASS**, 23 tests |
| `python3 scripts/verify_h23_connectors.py` on this checkout's own instance | **PASS** for commands and MCP; the device flow ran to the Keychain step and was refused there, as expected without a signed identity |
| Studio panel in the real app | **PARTIAL**: three states captured, the rest not seen (below) |

What the Rust tests prove. They drive the real state machine, the real
`NSURLSession` transport, the real private files and the real H14 destination
registry, against stand-in HTTP servers on `127.0.0.1` that enforce what the
official documentation states (required parameters, the PKCE challenge against
the verifier, the exact redirect URI, single-use Twitch refresh tokens, Kick's
client secret and Basic authentication on revoke, YouTube error reasons). Only
the Keychain is replaced, by an in-memory vault.

- Twitch, YouTube and Kick: connect, fetch ingest and key, create the draft
  destination, refresh, re-sync, disconnect, end to end.
- Failure paths: wrong Client ID, cancel, denied consent, expired or revoked
  refresh token, missing channel, live streaming disabled, a foreign ingest
  host, a non-RTMPS address, an unsupported key, a refused draft, an
  unreachable platform on disconnect, and a Keychain that refuses (the grant is
  revoked and no account is kept).
- After every flow the tests search the status, the private files and the
  stand-in transcript for the tokens and keys and find none outside the vault.
- TikTok is refused as manual-only; commands with unknown fields are refused.

What the stand-ins do **not** prove: that the real platforms behave as their
documentation says. They are my reading of the docs, not recordings.

What the app-level script proves (`var/evidence/h23/connectors-app.json`). It
starts this checkout's debug build with its data and socket under `var/`, and:
the `connectors` query and every refusal code over `motive ctl`; that no command
shape accepts a secret, an endpoint or a redirect port; `config.json` at `0600`
in a `0700` directory; the eight MCP tools over the stdio adapter with no secret
field in any schema; then the Twitch device flow from the GUI process against a
Python stand-in (device request, at least one `authorization_pending` poll, the
grant, `validate`, Get Users). On this Mac the Keychain step ended in
`CREDENTIAL_SIGNED_IDENTITY_REQUIRED`; the script then confirmed the revoke
request, that no account or destination was kept, and that the token appears in
no status, file or log. Both instances exited with code 0.

Studio panel. `docs/evidence/h23-connectors/panel-fresh.png`,
`panel-setup-twitch.png` and `panel-connected.png` are captures of this
checkout's own app window, taken without activating it. Two honest caveats: an
inactive window only paints its first frames and ignores synthetic clicks, so
the panel was opened by a temporary one-line start-up hook that is **not** in
the committed code, and `panel-connected.png` shows a display-only account
record and stand-in endpoints written into `var/` for the capture, not a real
account.

## 7. Not verified

- **Any real platform.** No account was created, nothing was signed in, no real
  Client ID exists. Every platform fact is from documentation.
- **The Keychain vault** (`native/connector-bridge.m`: store, replace, load and
  delete of tokens, and the stream key written under the H14 binding). This Mac
  has no team signing identity (`security find-identity` lists none), so the
  code compiled and its refusal path ran, but no item was ever written. It needs
  one run on a copy built with `scripts/bundle.py --sign-identity …`.
- **A stream reaching a platform**: approving a connector-made destination and
  starting to it. Starting was not attempted (no public streaming).
- **Studio panel states not seen on screen**: waiting for authorization (the
  code card), the Kick and YouTube setup forms, the YouTube broadcast form, the
  TikTok card, the disconnect dialog, the dark theme, and every click. They
  compile and their logic is covered by tests, but nobody looked at them.
- **Kick's `/app` default, TikTok key formats and Google's optional secret** in
  practice.
- **`DESTINATION_ID_CONFLICT`** (decision 7) lives in the `Production` wiring
  and has no automated test; the rest of the sync path does.
- **Facebook Live**: not built.

## 8. Files

New: `src/connectors/` (`mod`, `http`, `oauth`, `vault`, `store`, `twitch`,
`youtube`, `kick`, and test-only `standins`, `tests`), `src/connector_runtime.rs`,
`native/connector-bridge.{h,m}`, `src/ui/studio/connectors.rs`,
`scripts/verify_h23_connectors.py`, this document and three captures.

Small additive edits to existing files:

| File | Edit |
|---|---|
| `src/core.rs` (shared) | Two `mod` lines, one untagged `Command::Connector` variant, one `Production` field and its initialiser, one `poll_connectors()` call, a three-line dispatch, one shutdown condition |
| `src/control.rs` (shared) | Query detection for `connectors`, the tool list, `disconnect_account` in the destructive list |
| `src/ui/studio/mod.rs` (shared) | `mod connectors;`, one struct field and initialiser, `Panel::Connectors` and its ID |
| `src/ui/studio/panels.rs` | Title, one match arm, one exclusion from the stale-form notice |
| `src/ui/studio/chrome.rs` | Title bar button, tooltip, accessibility label, draft reload on open |
| `src/ui/studio/destinations.rs` | One "Conectar cuenta…" button |
| `src/destination_runtime.rs` | Two `pub(super)` methods to admit and adopt a connector draft |
| `build.rs` | One `.file(...)` line |

Not touched: `native/engine.m`, `Cargo.toml`, `Cargo.lock`, `docs/decisions.md`,
`docs/plan.md`, `README.md`, and the motive-connect repository.
