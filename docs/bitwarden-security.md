# Bitwarden security hardening

The native Rust 0.4.0 adapter keeps its authentication/session boundary in the native Turan
host. The personal API credential remains in Keychain; opened-vault state and
session keys are volatile. Official Bitwarden CLI handles vault encryption and
server communication. No vault cryptography is implemented here.

## Resolved findings

| Finding | Control | Evidence |
| --- | --- | --- |
| Temporary tokens left on ordinary disk after a crash | State is materialized only in an OS-encrypted image with a random, nonpersisted key. A pre-acknowledged independent helper owns crash cleanup. No plaintext fallback. | Real encrypted filesystem, wrong-password refusal, restrictive permissions, real SIGKILL cleanup and dead-helper tests. |
| API key follows a changed server/account | Keychain storage includes the exact dependency values; changed scope requires re-entry, with transactional rollback. Old unscoped keys are not read and are removed during migration. | Scoped credential and rollback tests; real Keychain round trip with an isolated synthetic record. |
| Missing OS lock/sleep handling | Native workspace/distributed observers atomically revoke session generations and cancel work. Queued requests carry stamps captured before Keychain access; late responses/grants are rejected. | Busy-request invalidation, delayed copy/reveal and local NSWorkspace notification-delivery tests. Physical OS lock/sleep still needs packaged-app acceptance testing. |
| Expired session remains reusable in Keychain | Session keys/tokens are no longer stored there. The host enforces both absolute and nonextendable monotonic deadlines, sweeps expired native state and zeroizes its retained opaque buffer. | Expiry, rollback, invalidation and no-renewal tests; plugin snapshot/account binding tests. |
| Clipboard survives lock or process exit | Concealed/transient markers precede text. A cleaner is acknowledged before publication and watches parent EOF and deadline. Only its ownership type/change counter can be cleared. | Named native pasteboard tests for EOF, deadline, activation gap and newer content; SIGKILL test checks both encrypted workspace and a separate synthetic pasteboard. |
| Secret field can copy normally or retain Undo history | Copy/Cut action capture applies to secret/password inputs. Clearing replaces the entity and its subscriptions. | GPUI behavior test simulates input, selection, Copy/Cut, clearing, Undo and Redo using its mock clipboard. |
| Unverified enterprise policy | All accounts with organization memberships are refused. Restored sessions sync and recheck membership before use; re-prompt and organization items are denied directly too. | Organizational denial, re-prompt refusal and restored-state tests. |
| Runtime/environment substitution | Explicit absolute CLI and Node paths with ownership/mode checks. The plugin is a native Rust executable with no Python runtime. No shell wrappers or inherited loader/proxy/Node/Bitwarden overrides; CLI HOME/TMP/cache are inside encrypted storage. | Argument/environment and executable-path tests; full synthetic child-process round trip. Publisher authenticity remains an installation responsibility. |

Errors and cancellation of authentication or mutations revoke the session.
Manifest-declared read-only view/search requests and secure-copy requests preserve
the existing native snapshot when cancelled. They cannot create a session, extend
its deadline or restore it after a generation/epoch change. Disable/reload/settings changes, app exit, explicit
lock and **⌘⇧L** revoke it. Clipboard publication rechecks its grant after the
cleaner is ready. Exposed text is bounded by both its short display/clipboard
lifetime and the vault deadline. There is no automatic remote credential paste.

## Reproducible verification

From the Turan repository, with the Bitwarden plugin source in the sibling folder:

```sh
TURAN_BITWARDEN_TEST_DIR="$PWD/../turan-plugins/bitwarden-plugin" \
  sh scripts/test-bitwarden-security.sh
```

The runner uses Cargo's default `target/debug/turan` for the small native helper
modes, so it builds the real host binary first. Fetch locked dependencies once
before using its offline mode on a fresh machine. Native tests require a macOS
user session with DiskImages, Keychain and pasteboard services available. The
ordinary unit suite does not attempt these OS operations.

The explicitly selected integration scenarios cover:

1. Real Keychain create/read/scoped lookup/delete, using an isolated test service.
2. Local NSWorkspace notification delivery, without actually sleeping the Mac.
3. A private named pasteboard: ownership markers, EOF and deadline cleanup.
4. Another private pasteboard: newer content and pre-activation parent loss.
5. An actual encrypted image: permissions, ciphertext, wrong-key refusal, cleanup.
6. SIGKILL of a synthetic host process: both image and private pasteboard cleanup.
7. Killing the image helper: liveness rejection and parent fallback cleanup.
8. Real native Rust/CLI child processes, native memory sessions and encrypted workspaces:
   unlock, list, masked detail, current-password fetch, edit/preserve fields,
   create, trash and lock, all backed by a synthetic local CLI/server fixture.

9. Email/password login without API credentials, with two-step and new-device
   verification over the live request pipe; the selected EU realm survives restore.
10. Locking while an email verification code is pending rejects late replies,
    cancels the CLI and leaves no reusable session.

These tests never connect to a real Bitwarden account, retrieve a real API key,
modify a production vault or write to the user's general clipboard. Only the
native Keychain test creates a real Keychain item, containing a fixed synthetic
value; its cleanup guard deletes that item even if an assertion fails. The
published-registry network test and the internal crash-child harness are not
executed as standalone acceptance tests by this runner.

## Remaining release acceptance

No independent security audit or live Bitwarden account test has been performed.
Use a dedicated account with disposable records for the following; never send
master passwords/API credentials in chat or commit them to the repository:

- Run the supported published CLI against Bitwarden US/EU and the intended
  self-hosted version, including authentication failure, token refresh and API
  conflicts. Current integration tests exercise the adapter protocol with a
  synthetic CLI, not the provider's encryption/authentication implementation.
- With the packaged, signed app, physically lock/sleep the Mac and switch users
  while a secret is displayed, copied or a request is pending. Verify a fresh
  unlock is required and owned clipboard content is cleared on return.
- Deny/lock Keychain access and verify secure initialization/unlock refuses work,
  including legacy migration failure. Verify scope changes require a new API key.
- Exercise long names/diacritics, keyboard/context-menu Copy/Cut, Escape/Back and
  focus behavior in the real application. GPUI behavior tests are not a visual
  review of the shipped UI.

Other clients' timeouts cannot be synchronized through this CLI API. The adapter
uses its own stricter absolute lifetime; organizational accounts remain blocked
until policy support exists. Clipboard content is inherently available to other
applications granted access, and external history tools may ignore concealment
markers. Encryption protects the image at rest, not a mounted view or a compromised
user/root account. The host zeroizes its retained session buffers, but cannot
promise complete erasure of framework/interpreter, OS swap or memory-dump copies.
Simultaneously killing all cleanup processes can leave a mounted image until
startup recovery; after power loss only the encrypted container remains, with no
saved image key. Passing these tests is not a claim of zero vulnerabilities.


The Bitwarden manifest opts into reusing its encrypted scratch mount. Each request
still restores its CLI state from the native memory snapshot into a fresh private
`turan-bw-` directory. That directory is removed before the empty mount is pooled.
Only the same session generation and OS epoch can reuse the mount. Expiry, manual
lock, system lock/sleep, settings changes and process exit discard it; the existing
EOF guardian remains active. No plaintext or Keychain session cache is introduced.
The synthetic vault round trip asserts mount reuse, empty work directories after
copy, and preservation of the original session after cancelled read-only requests.


The Bitwarden source checkout uses Cargo for build, unit/process tests and release
packaging. Its synthetic CLI fixture is also Rust, feature-gated and excluded from
release packages. Host acceptance tests copy these native executables rather than
running Python adapters or Python CLI stubs. The generic plugin-protocol tutorial
can still demonstrate Python; it is not a Bitwarden runtime or test dependency.


Protected clipboard ownership belongs to the application, not the plugin view.
Dismissing the launcher or navigating ordinary vault pages does not erase the
copied value before it can be pasted into another application. The independent
cleaner still enforces the shorter of 30 seconds and the vault deadline. A
password-free authorization lease is swept for session-generation/OS-epoch
revocation, so disabling/reloading the plugin, manual/system lock, expiry and app
exit still clear Turan's owned secret entry without erasing newer clipboard data.
A GPUI regression test intercepts clear requests to verify navigation/view drop
never clears the real clipboard; isolated native-board tests verify paste-readable
synthetic text before the deadline and cleanup afterward.


Missing or unusable CLI/Node dependencies are checked before requesting a master
password or preparing the CLI workspace. The plugin returns a normal setup screen
with official installation links, configuration instructions and a retry action.
No installation command is executed. A secure-copy request still fails closed,
and a missing dependency never restores a vault session. A native host protocol
test verifies this setup screen is accepted rather than becoming a generic
secure-response error; process tests cover missing Node, unsafe CLI permissions
and recovery after installing the configured executable.
