# Recipe Shelf authentication

`AUTH_MODE=local` is the default. No provider configuration or client executable is required for a local build. `hybrid` adds **Sign in with Single Sign-On** to the password form. `oidc` disables interactive local login and first-run setup. Invalid settings stop startup. A failed provider request leaves SSO unavailable without changing the mode.

Recipe Shelf retains one shared TOML collection and SQLite index. Browse access still follows **Allow guest browsing**, even in OIDC mode. Turn that option off for a private library. Management and downloads still require a session. Existing API login at POST /api/auth/login issues an application bearer session in local or hybrid mode. OIDC mode disables password issuance. This app previously used the same session table for browser and bearer tokens. Switching to OIDC-only revokes unmarked legacy sessions, including bearer tokens issued before this upgrade. API sessions issued after upgrading are marked separately and remain valid until expiry or revocation. They cannot be used as browser cookies. Renew mobile sessions during hybrid migration. The health check remains public.

## Build and deploy

Use an image built from this revision. The Dockerfile builds the server and the Rust OIDC client together. Each provider request starts a short-lived process next to the server. It uses private pipes, has no listening port, and receives the secret through stdin. No authentication proxy or extra container is needed. For a source installation run these commands from the project root with crates.io access and OpenSSL 3 available for test key generation.

```sh
cargo test --locked
cargo test --manifest-path oidc/Cargo.toml
cargo build --release --locked
cargo build --manifest-path oidc/Cargo.toml --release --target-dir target
```

Install both `recipe-shelf` and `oidc-client` from target/release in the same directory. The client pins the direct OIDC dependency. Keep its generated Cargo.lock for repeatable builds. The server keeps its existing lockfile.

## Register a client

Create a confidential web client using authorization code, query response mode, PKCE S256 and a signed ID token (use RS256). Register exactly `https://recipes.laduke-home.com/auth/oidc/callback` and optionally `https://recipes.laduke-home.com/` for logout. Set a separate secret per application. Give the app the original secret even when the provider stores a hash. Client authentication uses Basic or the provider's advertised client_secret_post. Providers requiring private_key_jwt, encrypted ID tokens or a public client need additional integration.

Use the exact HTTPS issuer including any realm path. Discovery, JWKS and token endpoints must be available directly over trusted HTTPS without HTTP redirects. The client refreshes discovery and keys on each exchange. Use openid as the mandatory scope. profile and email are optional. Request groups or the equivalent scope and configure claim mapping when using restrictions. If groups are absent from the ID token the client can read them from UserInfo with a matching sub. Send a top-level JSON array of strings such as `["recipe-shelf-users","homelab-admins"]`. The claim name is configurable. Nested paths are unsupported.

## Hybrid migration

1. Back up SQLite and application data. Complete local setup first and verify a local administrator password. Keep a recovery administrator separate from newly provisioned users.
2. Register the provider as above. Put the following settings in the deployment environment. Replace the example URLs for other hosts. Store the raw secret outside the repository in a file readable by the container user.
3. Start the SSO-capable image with hybrid mode and the secret overlay using `docker compose -f compose.yaml -f compose.oidc.yaml up -d`. For other deployments set OIDC_CLIENT_SECRET_FILE to the in-container path, or supply OIDC_CLIENT_SECRET directly. Never set both.
4. Sign out, sign in locally, open **Settings → Account** and choose **Link LaDuke Home**. Sign in at the provider and confirm the displayed subject within five minutes of local login. Repeat for each existing user. Keep provisioning off until linking is complete.
5. Sign out and sign back in through SSO in a fresh browser. Check your username, the administrator pages and GET /api/auth/me. Test a member and an excluded user.
6. Optionally apply the OIDC-only overrides below and recreate the container with the same Compose files. No rebuild is needed when changing modes on this image.

```dotenv
AUTH_MODE=hybrid
OIDC_ISSUER=https://auth.laduke-home.com
OIDC_CLIENT_ID=recipe-shelf
OIDC_SECRET_PATH=/absolute/path/outside/the/repository/recipe-shelf.secret
OIDC_SCOPES=openid profile email groups
OIDC_REDIRECT_URI=https://recipes.laduke-home.com/auth/oidc/callback
OIDC_PROVIDER_NAME=LaDuke Home
OIDC_AUTO_REDIRECT=false
OIDC_AUTO_PROVISION=false
OIDC_GROUPS_CLAIM=groups
OIDC_ALLOWED_GROUPS=recipe-shelf-users,homelab-admins
OIDC_ADMIN_GROUPS=homelab-admins
OIDC_POST_LOGOUT_REDIRECT_URI=https://recipes.laduke-home.com/
```

For OIDC-only with automatic onboarding, override these values after migration.

```dotenv
AUTH_MODE=oidc
OIDC_AUTO_REDIRECT=true
OIDC_AUTO_PROVISION=true
```

Only enable provisioning when every allowed identity may create an account. A new user gets a unique username based on preferred_username or a generated identifier and no usable initial password. The first SSO user receives no special role. The permanent identity is the exact issuer and sub. Each user may link one subject per issuer. Email, email_verified, name and picture are unnecessary and never used to merge accounts.

## Policy and sessions

* Group lists are comma-separated and case-sensitive. An empty allowed list admits any otherwise eligible user. Include administrators in the allowed list too. When either group list is configured, missing or malformed groups deny access.
* Local admin flags persist. SSO admin rights apply to the SSO session. Successful SSO sign-in replaces earlier SSO sessions for that user. Rejected membership revokes previous grants. There is no background directory synchronization. Use a shorter AUTH_SESSION_SECONDS (1 through 31536000, default 2592000) to limit stale sessions. Policy changes can invalidate sessions at startup.
* To suspend an account without deleting the link, back up the database and insert its numeric local ID into disabled_accounts(user_id). This revokes sessions immediately. Delete that row to restore access. Deleting the user instead also deletes their link and can allow provisioning again.
* Caddy should preserve Host and Origin, terminate HTTPS, and restrict direct upstream access. The redirect URI fixes the external origin. Set AUTH_TRUSTED_PROXIES only to comma-separated direct proxy IP addresses that maintain X-Forwarded-For. Forwarded user and scheme headers cannot authenticate a request. Exclude callback query strings, cookies and authorization headers from proxy logs.
* GET /auth/oidc/login accepts a local return_to path. GET /auth/oidc/callback consumes browser-bound state once. Use one application process or sticky routing during the five-minute login window. Sessions live in SQLite and use host-only HttpOnly cookies with Secure and SameSite=Lax in SSO modes. Provider tokens are discarded after verification.
* GET /api/auth/config is public. GET /api/auth/me returns JSON or 401. Browser POST /auth/logout requires a matching Origin and clears the server session first. Existing logout routes remain available for local logout. Leave OIDC_POST_LOGOUT_REDIRECT_URI empty for app-only logout. Provider logout uses the discovered end-session URL and client_id. Providers that require id_token_hint may leave their SSO session active. Provider access tokens are never application credentials.

## Recovery and diagnosis

With server access, set `AUTH_MODE=local`, remove the optional secret overlay if unavailable, and recreate the container with the same data volume. Sign in with the retained local administrator. This preserves linked identities. Restore the previous mode after fixing the provider. A fresh installation started directly in OIDC mode without a local administrator lacks this recovery account.

For a sign-in error, retry via /login?manual=1 and verify issuer spelling, public callback, secret, TLS trust and clock synchronization. A restart or a second sign-in tab can invalidate pending state. For access denied check the group array, provisioning setting, suspension and existing links. If linking fails, reauthenticate locally and confirm before the five-minute deadline. Never paste a callback URL or token into logs or support messages.
