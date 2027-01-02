# Script plugins for Turan

Turan loads local plugins without recompiling the application. A plugin is a
folder with a manifest and an executable or script. API version 1 provides keyword
commands, dynamic search results, native list/detail/form/chat screens, per-plugin
settings, and copy, URL, script, and navigation actions. It does not provide
arbitrary widgets, HTML/webviews or persistent plugin background services.
Official discovery and public GitHub release installation are provided by the host.

## Try the examples

The Hello Turan example below uses Python to demonstrate the JSON protocol.

1. Install Python 3 and make `python3` available on `PATH`. Turan does not bundle a
   scripting runtime. The example has no third-party dependencies.
2. Open **Settings → Plugins → Open Plugins Folder**. This opens
   `~/Library/Application Support/Turan/plugins/`.
3. Copy the entire [`hello-turan`](../examples/plugins/hello-turan) folder into
   that directory. Keep the manifest and script together, one directory deep:

   ```text
   plugins/
     hello-turan/
       turan-plugin.json
       plugin.py
   ```

4. In **Installed**, click **Reload Local Plugins**, then enable **Hello Turan**. New plugins are disabled
   by default; discovery and reload never execute their scripts.
5. Open the launcher and type `hello Ada`. Select a result to copy the greeting,
   open documentation, or save `last-greeting.txt` inside the plugin's folder.

Enablement persists across restarts. Disable a plugin in Settings to stop future
queries. Both local and managed installations have a **Remove** action in Installed. Removal disables the plugin, retains its data and credentials, and archives its folder for recovery. Reload after
adding or updating a manifest. Scripts are read on each invocation, so script
changes take effect on the next request. Moving a plugin to a different canonical
path requires enabling it again. The same id at the same path keeps its enabled
state, including after a local update or reinstall.

## Manifest

Create `turan-plugin.json` in your plugin folder:

```json
{
  "api_version": 1,
  "id": "hello-turan",
  "name": "Hello Turan",
  "version": "1.0.0",
  "description": "Greets a person from the launcher.",
  "entrypoint": ["python3", "plugin.py"],
  "timeout_ms": 2000,
  "commands": [
    {
      "id": "greet",
      "title": "Hello Turan",
      "keyword": "hello",
      "description": "Type hello followed by a name."
    }
  ]
}
```

| Field | Contract |
| --- | --- |
| `api_version` | Required integer `1`. Other API versions are rejected. |
| `id` | Stable plugin id, unique across installed plugins. |
| `name`, `version` | Required nonblank strings, at most 100 UTF-8 bytes each. Use a release version such as `1.0.0`; it is displayed, not compared or automatically updated. |
| `description` | Optional string, at most 1000 bytes. |
| `entrypoint` | Array of 1–32 strings: executable followed by literal arguments. Each string is nonempty, at most 4096 bytes, with no NUL. |
| `timeout_ms` | Optional integer, defaults to `2000`. Allowed range: `100`–`120000`. Applies separately to queries and actions. |
| `commands` | Array of 1–16 command definitions. |
| command `id` | Stable id, unique within this plugin. Sent to the script and used with the plugin id for usage ranking; keep it stable across releases. |
| command `title` | Required nonblank string, at most 200 bytes. Shown in launcher search. |
| command `keyword` | Unique across installed plugins. Starts an explicit plugin query. |
| command `description` | Optional string, at most 1000 bytes. |
| command `view_id` | Optional nonblank string up to 200 bytes. Selecting the command opens this plugin screen. Omit for keyword completion. |
| `preferences` | Optional array of field definitions; see below. |

Plugin ids, command ids, and keywords use 1–100 lowercase ASCII letters, digits,
periods, underscores, or hyphens. Unknown manifest fields are rejected to catch
misspellings. Manifests are limited to 64 KiB. Turan considers up to 128 immediate
plugin subfolders in sorted path order. Malformed folders are reported in Settings
without preventing other plugins from loading. Duplicate ids or keywords reject
the later plugin, even if an earlier plugin is disabled.

An absolute executable path is supported, as is `./my-plugin` relative to the
plugin folder. A bare name such as `python3` or `node` is looked up on `PATH`.
The search path includes `/opt/homebrew/bin`, `/usr/local/bin`, the application's
absolute inherited PATH entries, and standard macOS executable directories.
Interactive shell configuration is not loaded. Use an absolute interpreter path
for a virtual environment or a version manager installed elsewhere.

Arguments are passed directly, without a shell. `~`, `$VARIABLE`, pipes, redirects,
and glob characters are not expanded by Turan. Relative script arguments and file
access resolve against the plugin folder, which is the process working directory.
The process otherwise inherits Turan's environment. Do not place secrets in the
manifest or assume inherited environment variables are absent.

## Command routing and lifecycle

Enabled command titles and keywords appear in normal launcher search. Selecting
one fills its keyword, or opens its `view_id` screen when declared in the command
manifest. Typing a complete keyword starts a query, including when
there is no argument. The first whitespace-separated word is matched without
case sensitivity; the remainder, with outer whitespace removed, is `query`.
For `hello Ada Lovelace`, command `greet` receives `Ada Lovelace`.

Plugins run only for their explicit keyword, not for every launcher keystroke.
Existing library keyword handling and dedicated views take precedence. Choose a
distinctive keyword that avoids built-in commands and your saved library aliases.

Each request starts a **new process**. Turan writes one UTF-8 JSON object followed
by a newline to stdin, closes stdin, reads stdout and stderr, and waits for the
process to exit. There is no persistent session or in-memory state between
requests. Keep query handlers free of side effects: they can run while typing.

Queries are debounced by 120 ms and run off the UI thread. Changing the query,
leaving the search, reloading/disabling plugins, or closing the launcher cancels
obsolete query work. A cancelled request cannot replace the current results.
Turan terminates the process group on completion, timeout, or cancellation,
including descendants that remain in that group. Plugins must complete their work
before exiting; detached/background jobs are unsupported. These are lifecycle
controls, not a sandbox.

## Query request

```json
{"api_version":1,"type":"query","command":"greet","query":"Ada","preferences":{}}
```

`query` is limited to 16 KiB. Read JSON from stdin; never interpolate the query
into shell code. Use argument arrays when calling other executables.

A successful query exits with status 0 and writes one JSON object to stdout:

```json
{
  "items": [
    {
      "id": "copy-greeting",
      "title": "Hello, Ada!",
      "subtitle": "Copy this greeting",
      "action": {"type": "copy", "text": "Hello, Ada!"}
    }
  ]
}
```

The only response field is `items`. Return `{"items":[]}` for no matches. Item
order is preserved. At most 50 items may be returned; item ids must be unique
within a response. Each item requires an `id` (1–200 bytes), a `title` (1–500
bytes), and an `action`. Both id and title must contain non-whitespace text.
`subtitle` is optional and limited to 2000 bytes. Turan adds the plugin name to the
subtitle. Unknown response, item, or action fields invalidate the response.

### Supported actions

| Action | Example | Behavior on selection |
| --- | --- | --- |
| Copy | `{"type":"copy","text":"Hello, Ada!"}` | Copies text through Turan's clipboard action. |
| Open URL | `{"type":"open_url","url":"https://example.com/"}` | Opens an absolute HTTP or HTTPS URL with a host in the default handler. Other schemes are rejected. |
| Open view | `{"type":"view","view_id":"details"}` | Opens a native plugin screen. |
| Run script action | `{"type":"run","action_id":"save-greeting"}` | Starts the same entrypoint with an action request. |

A `run` action id is a nonblank string of at most 200 bytes, with no NUL. It is
opaque to Turan. It does not select an executable, and no response field supplies
shell code for Turan to evaluate.

## Action request

Selecting a `run` item starts a fresh process with the original command and query:

```json
{"api_version":1,"type":"action","command":"greet","query":"Ada","action_id":"save-greeting"}
```

Dispatch on `type` and `action_id` in your script. Perform the requested work and
exit with status 0 for success. Action stdout is ignored; it may be empty or
contain JSON for your own debugging. There is no action-result UI in API v1.
The launcher closes on success and shows an error on failure. An action already
selected runs to completion or its timeout; query cancellation applies to search
requests, not actions already started by the user.

## Native plugin screens

Add `"view_id": "root"` to a command definition to open an independent screen
when its command item is selected. Query and list results can navigate using
`{"type":"view","view_id":"details"}`. Turan sends:

```json
{"api_version":1,"type":"view","command":"greet","query":"Ada","view_id":"root","preferences":{"greeting":"Hello"}}
```

Return one of these objects directly (not inside `items`):

```json
{"type":"list","title":"My commands","items":[{"id":"details","title":"Greeting details","action":{"type":"view","view_id":"details"}}]}
```

```json
{"type":"detail","title":"Greeting details","markdown":"# Hello, Ada!\n\nA **Markdown** detail screen."}
```

```json
{"type":"form","title":"Compose a greeting","fields":[{"id":"name","label":"Name","type":"text","required":true,"default":"Ada"}],"action_id":"compose","submit_label":"Create greeting"}
```

Turan draws these views with native controls. List items have the same validation
and actions as query results. Up/Down and Enter navigate and activate list items.
Details render Markdown, up to 256 KiB. They can optionally include an `actions`
array with the same item/action schema as lists; these appear below the detail.
Enter activates the selected detail action, including copying a result. Titles must be nonblank and at most 200
bytes. Forms use the same field schema as preferences below; at most 32 fields.

Back and Escape return to the previous plugin page, preserving form drafts;
returning from the first page restores the launcher query. Navigation is limited
to 32 pages. Loading can be cancelled by going back. Disabling or reloading a
plugin, or saving preferences, closes open plugin screens and cancels pending
view requests. Copy and script actions inside a screen keep the screen open and
show status instead of closing the launcher.

Submitting a valid form sends a fresh process request:

```json
{"api_version":1,"type":"submit","command":"greet","query":"Ada","view_id":"compose","action_id":"compose","preferences":{"greeting":"Hello"},"values":{"name":"Grace"}}
```

Return a list, detail, form, or chat screen as the submission result. Turan pushes it
onto the page stack so Back restores the submitted form. Invalid input is rejected
locally before submission; validate it again in your script before side effects.
Form submission can have side effects, so handle cancellation consistently with
ordinary process termination. Already-completed effects are not rolled back.

### Search screens

Use `search` for a persistent launcher search bar with compact dropdown controls
and results underneath. This reuses the launcher's input; it does not hide it
behind a separate text form.

```json
{"type":"search","title":"Translate","query":"Hello","placeholder":"Type text to translate…","action_id":"translate","submit_label":"Translate","fields":[{"id":"target","label":"To","type":"select","default":"tr","choices":[{"label":"Turkish","value":"tr"}]}],"items":[],"markdown":""}
```

`fields` supports up to four select controls. The ordinary label/query/field
limits apply. Enter with no current results, or the submit button, sends a
`submit` request containing the current search `query` and `values` with
`text` plus the selected control values. Return an updated `search` screen with
`items`; optional `markdown` can show a long result (up to 256 KiB). Search
responses replace the current search page, retaining its control selections.
Empty search text is submitted too: plugins can use it to list all installed
items or return their own validation message when text is required.

Typing or changing a control immediately invalidates old results and cancels
pending work. It does not issue another script submission automatically. Enter
on a current result runs its action, such as copying a translation. Escape first
closes an open dropdown, then navigates back. Dropdown menus use an opaque
surface even when the launcher background is glass.

### Chat screens

A chat screen combines message history and a compact single-line composer:

```json
{"type":"chat","title":"My Chat","messages":[{"role":"user","content":"Hello"},{"role":"assistant","content":"Hi!"}],"draft":"","action_id":"send","actions":[{"id":"copy","title":"Copy reply","action":{"type":"copy","text":"Hi!"}}]}
```

Messages may have only `user` or `assistant` roles. Each needs nonblank `content`
of at most 64 KiB. Up to 40 messages and 128 KiB of total content are accepted.
`draft` is optional and limited to 16 KiB; it prefills the composer. The composer
submits `{"message":"..."}` as request `values`, using the chat's `action_id` and
the current `view_id`. Enter submits directly. Navigation actions appear as icons to the right of the
composer, and each assistant reply has its own copy icon. The screen uses the
same glass surfaces and compact typography as the launcher.

Return the full updated chat screen after a submission. It replaces the plugin
current chat page rather than adding a page per reply. An optional `view_id` in the chat response changes the route used for subsequent submissions (at most 200 characters). A parent list remains in the navigation stack and refreshes when returning from chat;
failed submissions preserve the existing composer and conversation. The plugin
owns history persistence; the host does not automatically store chat messages.
Assistant Markdown is rendered without automatic images or raw HTML. Model text
is not interpreted as plugin JSON, actions, or commands. API v1 displays complete
replies after the process exits; incremental streaming is not supported.

## Plugin preferences and form fields

Manifest `preferences` and a form screen's `fields` share this schema:

```json
[
  {"id":"greeting","label":"Greeting","type":"text","required":true,"default":"Hello"},
  {"id":"count","label":"Count","type":"number","min":1,"max":3,"default":1},
  {"id":"uppercase","label":"Uppercase","type":"boolean","default":false},
  {"id":"style","label":"Style","type":"select","choices":[{"label":"Friendly","value":"friendly"},{"label":"Formal","value":"formal"}],"default":"friendly"}
]
```

Field ids use the same rules as command ids and must be unique within their
schema. Labels are required, at most 200 bytes. `type` is `text`, `textarea`, `number`, `boolean`, or `select`; manifest
preferences additionally support `secret`. Textarea creates a multiline input,
while select creates a searchable dropdown. `required` defaults to false; for text it rejects blank
input. Text values are limited to 16 KiB. Numbers must be finite and within any
specified inclusive `min`/`max` bounds. Boolean values are JSON booleans. Select
values are strings matching one of 1–32 choices. Choice values must be unique;
labels must be nonblank; both are limited to 200 bytes. Unknown schema fields
are rejected. Supply defaults with the correct type and inside their bounds.

Without `default`, text starts empty, boolean false, number at `min` or zero, and
select at its first choice. A required text preference without a nonblank default
must be saved before queries or views can run.

In **Settings → Plugins → Configure**, Turan renders the fields and persists them
when **Save Settings** is selected. Values are isolated by plugin id and canonical
installation directory and included as `preferences` in every request. Form
values are sent only as `values` on submit; they do not change preferences.
Ordinary preferences are stored as SQLite data. For API keys, declare a secret
field in the manifest instead:

```json
{"id":"api_key","label":"API key","type":"secret"}
```

Secret inputs are masked and support up to 4096 UTF-8 bytes, with no line breaks
or NUL. Nonempty defaults are forbidden. Secrets are stored through macOS Keychain,
isolated by plugin id, canonical directory, and field id. They are excluded from
SQLite preferences, catalog snapshots, manifests, and process arguments. When
an enabled plugin runs, its declared secrets are resolved in the background and
included in its stdin request's `preferences`; enabled plugins must still be
trusted with those values. Declared secret values are redacted from process error
messages. Plugins remain responsible for avoiding credential leaks in their own
files, results, and diagnostics.

An empty secret input keeps the saved value. **Remove saved key**, followed by
Save, deletes it; a new nonempty value replaces it. A secret field marked
`required:true` must have a stored value before requests can run. An optional
secret lets the plugin display setup screens and report a missing key only when
it needs one. macOS can request permission for Keychain access. Dynamic view forms
do not support `secret` fields; credentials belong in plugin preferences.
Moving or uninstalling a plugin does not automatically delete Keychain entries;
remove saved keys through Configure before uninstalling when desired.

On reload, newly added fields receive defaults, removed fields are ignored, and
invalid saved types or values cause the plugin's preferences to fall back to
defaults with a diagnostic. Save the new settings to replace the old values.

## Publishing first-party and community plugins

The same API is used for Turan-maintained and community plugins. Official status comes from the app's configured registry, never from a manifest field.

### Install and update in Turan

**Settings → Plugins** has three tabs:

- **Discover** loads the official HTTPS registry. Entries without a published release are listed as unavailable.
- **Installed** provides enable/disable, Configure, per-plugin Check Updates and Remove for all plugins, plus Review Update and Previous Version when available. Local official plugins can resolve their source from the curated registry; other local plugins can connect a GitHub repository after an ID-matched release review. The same version can be adopted once to connect a local installation.
- **Add from GitHub** accepts `https://github.com/owner/repository` for a public repository. It resolves the latest stable GitHub Release, shows source, version, release notes and declared access, then waits for explicit confirmation. It does not clone or compile source or run installer scripts.

New managed installations are disabled until enabled by the user. Updates preserve enablement and require explicit confirmation. Removal disables the plugin and preserves settings, Keychain credentials and data. The entire package and any previous version are archived under `plugin-removed/`, including custom files from manual installations. Previous Version swaps back to the last installed package and disables it for review. Data is not rolled back: plugins must maintain data-format compatibility.

Update checks run on the first render of Plugin Settings, every six hours while the settings entity exists, and when **Check Updates** is clicked. They download metadata only; packages are downloaded only after confirmation. Offline or rate-limit errors do not prevent existing plugins from running. There is no automatic update installation or package signing in this version.

### Release format (schema version 1)

Publish a stable SemVer tag (for example `v1.2.0`) with a release asset named `turan-release.json`. Embed the complete, exact `turan-plugin.json` as `manifest`:

```json
{
  "schema_version": 1,
  "manifest": {
    "api_version": 1,
    "id": "example.translator",
    "name": "Translator",
    "version": "1.2.0",
    "description": "Translate text",
    "permissions": ["network:api.example.com", "storage:plugin-data"],
    "entrypoint": ["./translator"],
    "commands": [{"id": "translate", "title": "Translate", "keyword": "translator"}]
  },
  "targets": {
    "aarch64-apple-darwin": {
      "asset": "translator-1.2.0-aarch64-apple-darwin.zip",
      "sha256": "<64 hexadecimal characters computed from the final ZIP>",
      "size": 12345
    }
  }
}
```

The checksum and size above are illustrative; generate both from the actual package. Optional `permissions` are at most 20 short strings. They describe access for user review and are **not enforced capabilities**: a plugin still runs with the user's account access. New declarations are highlighted on update review.

Supported targets are `aarch64-apple-darwin` and `x86_64-apple-darwin`. Omit unsupported architectures. The manifest version must equal the release tag's version, and both metadata and package assets must belong to the same repository and release. Stable updates use numerical SemVer ordering; ordinary installs cannot downgrade or switch the installed repository.

The ZIP has a **flat package root**, with `turan-plugin.json` and an executable relative entrypoint (`./translator`). Include runtime resources under that root. Mark the executable with Unix execute bits. Native binaries avoid interpreter requirements; bundled scripts may use a shebang but Turan does not install their runtime. Source archives are not install packages.

Limits are 1 MiB for registry/release JSON, 64 MiB compressed package, 256 MiB expanded contents and 256 ZIP entries. Traversal, absolute paths, links, special files, duplicate paths, hidden files, `.state` and the host's receipt filename are rejected. The downloaded size and SHA-256 must match metadata, and the extracted manifest must exactly equal the reviewed manifest. Checksums detect corruption; they do not independently authenticate a repository owner.

### Data and installation lifecycle

Managed packages live in `~/Library/Application Support/Turan/plugins/<id>/`. Existing local folders retain their original path when adopted by a same-version or newer managed release, keeping SQLite and Keychain identities stable. An installation receipt records the repository and version. A retained installation record keeps the original folder on reinstall so settings, credentials and data reconnect to the same identity. Other plugins' IDs and command keywords cannot be overwritten.

Persistent data lives outside the package in `~/Library/Application Support/Turan/plugin-data/<folder>/` (mode 0700). Managed processes receive `TURAN_PLUGIN_DATA_DIR` pointing there; store persistent files inside that directory. Existing `.state` directories are migrated to its `state/` subdirectory and replaced with a compatibility link. Arbitrary files written elsewhere inside a package are not automatically treated as data; migrate such files explicitly before adopting managed installation. Manual-folder processes do not receive this environment variable.

Updates stage and validate the new package, then use an atomic macOS directory swap. The previous package is kept in `plugin-backups/<folder>/`; no plugin executable runs during installation. A failed validation leaves the active package intact. Data and credentials survive removal, and retained data remains bound to its original repository to prevent a new source from reusing it silently. Remove saved keys through Configure before uninstalling if you want to delete credentials.

### Official registry

The configured endpoint is `https://turanapp.github.io/registry/registry.json`. Its separate project lives outside this repository. This endpoint must be published before Discover can load official listings; GitHub installation works independently.

```json
{"schema_version":1,"plugins":[{"id":"example.translator","name":"Translator","description":"Translate text","repository":"https://github.com/owner/translator","available":false}]}
```

Set `available: true` only after publishing compatible release assets. Official installation additionally checks that the release's manifest ID matches the curated entry. The app does not infer official status from an ID prefix or GitHub owner. See [GitHub's release API documentation](https://docs.github.com/en/rest/releases/releases) for the stable-release source used by the installer.

## Errors, limits, and trust

- Stdout is limited to **1 MiB** and stderr to **8 KiB**, for queries and actions.
  Exceeding either limit terminates the request.
- Write diagnostic messages to stderr. Logs mixed into query stdout make it
  invalid JSON. Nonzero exits show the status and captured stderr. Missing
  runtimes, timeouts, invalid JSON, unsupported actions, and invalid items produce
  a non-actionable error result without blocking other launcher searches.
- One invalid item invalidates the whole response. Turan does not display a
  partially validated action list.
- Plugins are local programs, **not sandboxed**. They can access files, network,
  and commands with the user's account and whatever macOS permissions apply to
  Turan and its child processes. No per-plugin capability or permission isolation
  is provided. Enable only code you trust and review updates before replacing an
  enabled plugin. Output and runtime limits do not restrict filesystem or network
  access and cannot contain a deliberately escaping process.
- Turan does not install interpreters, download dependencies, or automatically
  install updates without user confirmation. Plugin authors must state runtime requirements.

## Develop and test

From the example directory, exercise the exact protocol without starting Turan:

```sh
printf '%s\n' '{"api_version":1,"type":"query","command":"greet","query":"Ada"}' | python3 plugin.py
printf '%s\n' '{"api_version":1,"type":"action","command":"greet","query":"Ada","action_id":"save-greeting"}' | python3 plugin.py
```

The second command writes `last-greeting.txt` in the current directory. A name
such as `Ada; echo example` remains query text; it is never executed by Turan.

For another runtime, keep the JSON contract and change `entrypoint`, e.g.
`["node", "plugin.js"]` or `["./my-compiled-plugin"]`. Your program must read a
request, emit a response, and exit within the configured timeout. For an executable
entrypoint, set its executable bit before distributing the folder.

Before sharing a plugin, test empty and Unicode queries, no results, multiple
results, each action, invalid input, nonzero exit behavior, and missing runtime
diagnostics. Copy it into the plugins directory and verify the install, enable,
query, disable, and reload flow in Turan. Remove the example output file before
redistributing it.

Select fields use the core Rust `ui::select::GlassSelect` component, shared independently of the plugin runtime.

## Item action menus and password-manager controls

List and search items may include an optional `actions` array, using the same
item schema. In native plugin screens, **⌘K** opens the selected item's searchable
menu. Up/Down, Enter and Escape navigate, activate and dismiss it. Menus permit
up to 50 actions and one level only. Existing plugins without `actions` keep
their current behavior. Query results in the main launcher do not render these
menus; open a native screen to use them.

```json
{"id":"login-1","title":"Example","action":{"type":"view","view_id":"login-1"},"actions":[{"id":"copy","title":"Copy Password","action":{"type":"secure_copy","action_id":"password:login-1"}}]}
```

Native screens also support `secure_copy` and `reveal_secret` actions. Both
request the secret on activation, via a fresh process request of type
`secure_copy`, with the specified `action_id` and the current command/view context.
Return exactly `{"text":"the secret"}` (at most 16 KiB). No secret belongs in the
item itself. These actions are only activated inside native plugin screens.

`secure_copy` writes a concealed/transient macOS pasteboard entry. Turan history
ignores it. A cleaner starts before publishing text and clears it within 30 seconds, or
at the earlier session deadline, only while Turan still owns the entry. It also
cleans on the parent process exiting, including SIGKILL; it never receives or
reads the password text. Lock, sleep and normal app exit clear the entry too.
Other clipboard readers can still read it. `reveal_secret`
displays text temporarily in the screen and hides it after 15 seconds or on
navigation. Plugins remain responsible for authenticating each fetch and checking
that the vault has not expired or locked.

Form fields support `"type":"password"` for transient, masked text. Password
fields cannot have nonempty defaults and are rejected in manifest preferences;
use `secret` for Keychain-backed preferences. Password fields enforce the normal
16 KiB text limit and `required` rule. The host replaces password inputs after
submission and when leaving the form, discarding the reachable undo/redo state.
Copy and Cut actions on password/secret inputs are intercepted, including menu
actions, to prevent unmarked secret clipboard entries. Submission errors do not echo plugin
stderr containing submitted values. Password values are not automatically saved
in Keychain or preferences.

Search and form responses can set `"reset_navigation":true` to discard previous
pages when accepted, for example after login, lock or a successful mutation.
Search, form and detail responses can specify an expiration with both
`"expires_at":1790000000` (Unix seconds) and `"expiry_view_id":"vault"`.
At that time, the host clears screen history, drafts and revealed secrets,
cancels pending work, and reloads that route. An individual timer is capped at
24 hours. The plugin must independently enforce the deadline on every request;
UI timers do not revoke tokens or run when the application is closed.

Each invocation receives `TURAN_PLUGIN_TEMP_DIR`, a private host-owned scratch
directory. Use it for temporary sensitive state instead of persistent package
files. The host kills the process group before deleting this directory on
completion, errors, cancellation and timeouts. It is not persistent storage and
is not a RAM filesystem. A host crash, forced host termination or power loss can
leave files behind; it does not guarantee secure erasure.

### Volatile sessions for sensitive plugins

A manifest can opt into `"volatile_session":true`. This changes only that plugin's
response protocol: **every** successful response is an envelope:

```json
{"response":{"type":"form","title":"Unlock","reset_navigation":true,"fields":[{"id":"password","label":"Master password","type":"password","required":true}],"action_id":"unlock","submit_label":"Unlock"},"session":null}
```

An unlocked response may return `session` as
`{"data":"opaque private state","ttl_seconds":300,"expires_at":1790000000}`.
`data` is at most 8 MiB and is passed as the next request's optional `session`
string. It is stored only in the native host's memory, never SQLite, Keychain,
usage records or a package file. The host zeroizes its retained opaque buffer
when dropped. Framework/interpreter memory is not guaranteed to be completely
wiped. TTL must be 1–2592000 seconds (up to 30 days); the absolute Unix deadline and an existing
monotonic deadline can only shorten it. Only an explicit `submit` action named
`unlock` can establish a session. Returning `session:null`, an error,
cancellation, invalid response, plugin closure, reload/disable, settings changes,
OS lock/sleep/session changes or app exit revokes access. A generation stamp also
rejects queued requests, delayed clipboard/reveal results and stale responses
following invalidation. A live session's deadline is never extended by activity.

For these invocations, when an unlock or existing session is involved,
`TURAN_PLUGIN_TEMP_DIR` is a private mounted encrypted disk image instead of an
ordinary temporary directory, and `TURAN_PLUGIN_ENCRYPTED_TEMP=1`. Encryption uses
macOS DiskImages (AES-256) and a system-random per-invocation key kept only in
native memory and sent through stdin. The container is 0600 and its containing
directory and mount are 0700. Creation/attachment/guardian failure aborts the
request; there is no plaintext fallback. OS-provided encryption protects the
image at rest, not against code running as the user while it is mounted.

An independent mode of the signed host executable watches a close-on-exec pipe.
When the parent exits or is killed, it detaches and removes the mount. The helper
receives only a private filesystem path, never credentials or the image key.
The host also checks helper liveness during requests. Abandoned mounts and legacy
plaintext CLI scratch are cleaned on startup; cleanup failure prevents sensitive
sessions from being enabled. No launch agent, persistent service or plugin-owned
detached daemon is installed. If the OS itself stops, the remaining disk image
is encrypted with a key that was not persisted.

`{"type":"lock_session","view_id":"lock"}` revokes the current session locally
before loading the target view. **⌘⇧L** locks a sensitive plugin even while work is
pending. Sensitive screens clear owned clipboard content on navigation as well.
Native plugins remain trusted local code; these controls are not an OS sandbox.

Secret preferences may declare `"secret_scope":["server_url","client_id"]`.
Dependencies must name distinct non-secret text/select preferences. The Keychain
identity includes these exact values; changing them requires a fresh secret,
removes the prior scoped secret after a successful transactional save, and never
falls back to the old unscoped credential. Secret preferences with
`"unlock_only":true` are read/sent only for `submit`/`unlock`; this flag requires
volatile sessions. Prefer it for authentication credentials that ordinary vault
operations do not need.


### Interactive sign-in verification

A volatile plugin may also declare `"interactive_auth":true`. For only the
`submit`/`unlock` invocation, the host keeps stdin open after its first JSON line.
The plugin must read that initial request with a line reader, not a read-to-EOF
operation. It may emit a line `{"turan_auth_challenge":"two_factor"}` or
`{"turan_auth_challenge":"device_verification"}` and flush stdout. The native
screen temporarily shows a masked verification-code input and returns a single
`{"code":"…"}` JSON line on the same pipe. The process remains bounded by its
ordinary timeout and cancellation rules; no daemon is started.

Only those fixed challenge kinds are accepted. The host never renders arbitrary
CLI prompt/diagnostic text. Replies are single-use, matched to request generation,
challenge ID and security epoch. Screen lock, cancellation and process completion
remove the reply channel/input. Codes are never command arguments, preferences,
query text, view IDs or log output. The final stdout line remains the ordinary
volatile-session response envelope. Forms may include an optional plain-text
`message` (at most 1000 bytes) for safe validation feedback.


Sensitive plugins may declare `read_only_views` (exact routes, or a trailing `:`
route prefix) and `read_only_actions` (exact submit action IDs). Cancellation of
these requests preserves an existing native session; authentication and mutation
cancellation still revoke it. Never declare a mutating route/action read-only.
`reuse_encrypted_scratch` defaults to false. Opted-in clients must put all CLI
files in per-request `turan-bw-` directories, which the host removes before reusing
the encrypted mount. `Item.kind` may be `action` or `password` to label list rows.


Detail screens may provide an optional `fields` array of `{ "label": "Username",
"value": "example" }` objects. These use aligned native label/value rows, separate
from Markdown and actions. At most 16 fields are accepted, with labels up to 100
characters and values up to 8192 bytes. Password fields must remain masked; use
secure-copy/reveal actions to request sensitive values only on activation.


### Memory-only vaults and remembered MFA devices

`memory_only_session: true` requires `volatile_session: true`. It skips the encrypted
scratch image for clients that keep all keys, tokens and vault state in native memory
and pipes. It is a declaration, not an OS sandbox: these clients must never write
session data to the ordinary temporary directory. Legacy clients retain the encrypted
scratch requirement by default. The same generation, security epoch, monotonic timeout,
clipboard and lock/sleep rules apply to both implementations.

`remember_device: true` additionally requires `interactive_auth: true`. On an explicit
`submit/unlock` in password mode, the host supplies a `device` string containing JSON
with a stable random `id` and an optional two-factor remember `token`. These are scoped
in native Keychain to the plugin installation, normalized HTTPS server and email from
the submitted `server` and `email` fields. A `remember_device` boolean opts into issuing
new trust; an already saved token is reused automatically. A `submit/forget_device`
form with server/email removes that scope. No master password or vault decryption key
belongs in this record.

The final volatile envelope may include `device_token` (string or null) and
`device_token_rejected` (boolean). A new token is accepted only after a successful
explicit unlock, opt-in, session commit and cancellation/generation/epoch checks.
The host bounds its local lifetime to 30 days and rolls it back if revocation occurs
during a blocking Keychain write. Existing tokens are not renewed merely by activity.
A client may emit the exact fixed frame `{"turan_device_token_rejected":true}` during
interactive unlock to remove rejected trust immediately, even if the user subsequently
cancels verification. It carries no credential or scope supplied by the plugin.
Keychain errors fail closed; there is no preferences or file fallback.

These fields require Turan 0.6.0 or later. Older hosts, including Turan 0.5.0,
reject them rather than running a less protected fallback.
