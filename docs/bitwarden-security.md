# Bitwarden security verification

The Bitwarden 0.5.0 Rust adapter for Turan 0.6.0 or later connects directly to the Bitwarden client API. CLI,
Node and Python runtimes are no longer dependencies. Master passwords, decrypted
user/item keys and access/refresh tokens are never persisted. Native Turan manages
volatile sessions and installation/server/account-scoped Keychain MFA trust.

| Boundary | Control | Verification |
| --- | --- | --- |
| Network credentials | Fixed HTTPS realm routes, validated TLS/hostname, no redirects/proxy inheritance, bounded bodies/timeouts | Local TLS server rejects untrusted certificates; a redirect destination receives no request; HTTP/oversized bodies fail |
| Vault encryption | RustCrypto PBKDF2/Argon2id/HKDF/AES/HMAC; authenticate before decrypt; fresh random IVs; unsupported formats fail closed | Official hash/stretch vectors, tampering/wrong-key tests, KDF resource bounds, per-item keys |
| Persistent MFA trust | Native Keychain only, exact installation/server/account and stable ID, explicit initial opt-in, 30-day maximum | Scope/expiry/clock/corruption/Keychain-failure tests; real isolated native remember/reuse/forget round trip |
| Rejected trust | Fixed rejection frame deletes exact scoped record before MFA | Native cancellation test verifies deletion before cancelling the prompt |
| Authentication races | Capture generation/epoch before Keychain use; recheck around session commit and credential write; revoke late writes | Busy-request and queued-request invalidation, live MFA cancellation and delayed-grant tests |
| Vault lifetime | Absolute and native monotonic deadlines; refresh/activity cannot extend; lock/sleep/app exit revoke | Deadline/rollback/notification tests; native direct API restore/cancel integration |
| Clipboard | Concealed/transient ownership, acknowledged independent cleaner, EOF/deadline and native authorization | Isolated named macOS pasteboards; never the user's general clipboard |
| Protected inputs | Masked MFA/master-password fields; no Copy/Cut or stale Undo after clear | Native GPUI input behavior tests |
| CRUD preservation | Encrypted unmanaged fields remain encrypted; blank edit password retained; revision checks and soft trash | Mock transport plus full native API fixture CRUD |
| Policy | Refuse organization accounts, re-prompt, non-login/deleted items, key-connector and unsupported policy; recheck sync identity/stamp/key | Membership/stamp/key rotation/permission tests |
| Files and memory | API sessions stay in memory/pipes; private remembered-email file only; recursive secret-buffer cleanup and Argon2 memory zeroization | Child-process file inventory; secret hygiene and symlink/permission tests |

The memory-only declaration is not an OS sandbox. A plugin runs with the user's
account permissions, as before. The host still supports encrypted scratch and its
crash guardians for legacy clients. Passing tests is not an independent audit or a
promise of complete erasure of framework/dependency/OS memory copies.

## Reproduce

```sh
TURAN_BITWARDEN_TEST_DIR="$PWD/../turan-plugins/bitwarden-plugin" \
  sh scripts/test-bitwarden-security.sh
```

Fetch locked dependencies first. The runner builds the actual host helper and
plugin fixture, then runs ordinary tests and explicitly selected native macOS
Keychain, workspace notification, pasteboard and legacy scratch-guardian tests.
It uses disposable synthetic accounts/records and isolated plugin-data directories.
It never obtains a real account's password/token or writes to the general clipboard.
Synthetic API transports and TLS private keys are excluded from production packages.

## Remaining acceptance

Use a separate disposable Bitwarden account to check real US/EU/custom-server login,
MFA and remember-token reuse/rejection; verify token refresh and stale-write conflicts
with the intended server version. No live account authentication is performed by
the automated fixture. Test physical Mac lock/sleep/user switching in the packaged
app while a secret is displayed/copied or authentication is pending. Verify the vault
requires unlocking and only owned clipboard content is cleared on return. Visually
check native login/forget forms, focus and keyboard navigation. Do not send account
credentials in chat.

The plugin maintains its own 60-minute default vault timeout (1 minute–30 days),
independent of another Bitwarden client's setting. Remembered MFA trust skips only
the corresponding verification step; it cannot decrypt the vault without the master
password. Local Forget Device does not claim server-side revocation. Organization
accounts and unsupported encryption/authentication policies require the official
client. Private client API compatibility can require future updates.
