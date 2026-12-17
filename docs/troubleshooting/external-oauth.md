# External MCP OAuth diagnostics

Start the existing collector with `RUST_LOG=info,hennery_sessions=debug`.
For a combined collector and local host, use:

```sh
RUST_LOG=info,hennery_sessions=debug hennery up
```

Keep the normal data directory and public URL options. Do not start a second
collector on the same data directory. Service installations must pass the
variable to the service process, rather than only to an interactive shell.

Search collector logs for `external OAuth`. Token issuance records include the
grant ID, grant type, access-token lifetime, grant expiry and whether a refresh
token was issued. No token values, authorization codes or secrets are logged.

Record the time of authorization and the first failed tool call before
reconnecting. Correlate issuance and rejection records by grant ID when present:

- `refresh_issued=false`: no refresh token was issued; check `offline_access`.
- `refresh_token_reuse`: an old refresh token was presented and the grant was revoked.
- `authorization_code_reuse`: a consumed authorization code was presented and the grant was revoked.
- `refresh_token_not_found`: the refresh credential did not match this client/resource.
- `grant_expired_or_inactive`: the grant expired or is no longer active.
- `scope_mismatch`: refresh requested a different set of scopes.

The token endpoint also logs fixed OAuth error categories. A generic
`invalid_grant` alone does not establish token reuse. These records do not cover
all admission failures (for example malformed form data or rate limiting), and
absence of a refresh record alone does not prove a client defect.
