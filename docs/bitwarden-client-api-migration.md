# Bitwarden direct client integration

Status: implemented in Turan 0.6.0 and Bitwarden plugin 0.5.0. The plugin no longer requires the CLI.

The plugin uses HTTPS identity/API routes, not the organization Public API, a local
`bw serve` process or the internal SDK. Bitwarden's private protocol can change.
RustCrypto libraries supply the established KDF/encryption/MAC primitives; no
Bitwarden SDK source is vendored. Protocol references are the official clients'
identity token/device/two-factor request models and the SDK's public interoperability
vectors. See the plugin README for supported formats and resource bounds.

Native Turan supplies a stable device identity and optional remembered MFA token
only for an explicit matching authentication request. New trust requires an opt-in,
a successful vault unlock, a validated native session commit and checks around the
Keychain write. Installation, canonical HTTPS realm and normalized account scopes
are separate; Keychain records include the bound device ID and a maximum 30-day
local deadline. Server rejection removes trust immediately, including cancelled MFA.
Only local trust is forgotten; no unverified remote revocation endpoint is called.

Master passwords are never persisted. User/item keys and access/refresh tokens stay
in native volatile state. Remembering MFA does not preserve an unlocked vault across
expiry, app exit, system lock/sleep or manual lock. The new memory-only capability
skips disk materialization while retaining the existing host cancellation/deadline,
sensitive input and clipboard guards. Legacy plugins retain encrypted scratch.

Synthetic tests exercise the real plugin process/native host protocol, Keychain,
remember/reject/forget, refresh, CRUD and cancellation. Physical lock/sleep and live
US/EU/custom-server login still need dedicated-account acceptance. Neither those
tests nor an independent security audit are implied by passing the synthetic suite.

References:

- [Official client implementation](https://github.com/bitwarden/clients)
- [Private versus Public API](https://contributing.bitwarden.com/getting-started/server/public-api/)
- [Official SDK limitations and licensing](https://github.com/bitwarden/sdk-internal/blob/main/README.md)
- [Host protocol](plugins.md#memory-only-vaults-and-remembered-mfa-devices)
- [Verification and security boundaries](bitwarden-security.md)
