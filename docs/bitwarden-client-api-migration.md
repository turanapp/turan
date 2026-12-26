# Bitwarden client API migration: feasibility and decision

Status: investigation complete. Decision: retain the official CLI integration.
No private-client migration or Keychain trust-token storage is planned or enabled.

## Verified integration boundaries

- Bitwarden's Public API manages organizations, members, collections, groups,
  events and policies. It does not provide personal password-manager login.
- The documented Vault Management API is provided by `bw serve`; switching to it
  still depends on the CLI and does not add its missing remember-2FA option.
- Official Bitwarden applications use a separate private API. Bitwarden explicitly
  distinguishes its change guarantees from those of the Public API.
- The Password Manager SDK repository is official, but explicitly says it is not
  intended for public use, is unsupported for that use, and has an unstable API.
  A third-party migration must not be advertised as a supported public API path.
- The SDK repository has GPLv3 and a separate SDK license, with per-directory
  exceptions. This MIT project's distribution model must be considered before
  choosing SDK code or linking it into the application. No dependency has been
  added or licensing choice made in this investigation.

Sources:

- https://bitwarden.com/help/bitwarden-apis/
- https://bitwarden.com/help/vault-management-api/
- https://contributing.bitwarden.com/getting-started/server/public-api/
- https://github.com/bitwarden/sdk-internal/blob/main/README.md
- https://github.com/bitwarden/sdk-internal/blob/main/LICENSE
- https://bitwarden.com/help/twostep-faqs/

## Requirements for a private-client integration

These are acceptance criteria, not implemented or verified SDK capabilities.

1. Pin the upstream client/SDK revision and verify end-to-end support for password
   login, supported MFA, requesting and consuming a remember token, encryption and
   decryption, sync, create, update and trash. Do not replace the adapter until all
   existing vault operations and policy checks pass against synthetic fixtures.
2. Use maintained vendor crypto implementations. Do not introduce handwritten
   KDF, encryption, MAC verification or vault-format implementations.
3. Keep the trust token separate from access/refresh tokens, session snapshots,
   decrypted vault keys, master passwords and OTPs. Persist only the explicitly
   requested remember token through native Keychain code.
4. Scope its Keychain identity to plugin installation, canonical HTTPS server,
   account identity and stable device identity. Custom servers, EU/US accounts
   and different users must never share a token. Never send it across an HTTP
   redirect or to a server merely claimed by a response.
5. Make remembering a device an explicit login choice, initially disabled. Use
   the server's lifetime if shorter; impose a local maximum of 30 days. Do not
   assume an opaque token is a JWT or trust unverified token claims.
6. Fetch the remember token only for a matching authentication request, through
   the native host. Never expose it through preferences, form defaults, list
   results, errors, logs, argv or unencrypted temporary storage.
7. Clear local trust on explicit forget-device/logout and delete expired or
   rejected tokens. Forgetting locally is not a claim of server-side revocation;
   use a verified official revocation operation if one is available.
8. Preserve the existing generation/OS-epoch cancellation model, nonextendable
   monotonic vault deadlines, app-exit/manual/system lock handling, sensitive
   input cleanup, policy/re-prompt checks and protected clipboard lifecycle.
   Remembering MFA must not retain an unlocked vault across these boundaries.
9. Handle invalid/expired/revoked remember tokens by clearing the exact scoped
   entry and asking for MFA. Do not loop, silently disable MFA, reuse an OTP or
   bypass CAPTCHA/device-verification/organization policy requirements.
10. Return generic errors; test Keychain failures, interruption, token rotation,
    clock changes, cross-account/server/install isolation, rejection/expiry,
    explicit forgetting, process exit and lock/sleep during authentication.

## Decision: retain the CLI

The originally requested supported public-API replacement is not an available
integration identified by this investigation. A private-client integration would
be a different support and maintenance commitment. The user chose to retain the
working CLI adapter after reviewing these findings. The acceptance criteria above
are research notes for a possible future reconsideration, not an active migration.
