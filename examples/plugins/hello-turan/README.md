# Hello Turan

Requires Python 3 on `PATH` (not bundled with Turan). No third-party packages.

Copy this entire folder into `~/Library/Application Support/Turan/plugins/`.
In Turan, open **Settings → Plugins**, click **Reload Plugins**, and enable
**Hello Turan**. Search for `hello Ada`.

Select the Hello Turan command to open a native list. Open its Markdown detail
page, or use Compose a greeting to submit a form. Back/Escape returns to the
previous page and then to the launcher query.

Use **Configure** in Settings to change the greeting, case, repetition count, and
style. These demonstrate all four field types and are passed to every request.

The example also offers these actions:

- Copy `Hello, Ada!` to the clipboard.
- Open the plugin guide in the browser.
- Run a plugin action that writes `last-greeting.txt` inside this folder.

Query requests only return results. The file is written only when you select the
save action. Disable the plugin in Settings to stop future requests; remove its
folder and reload to uninstall.

See [the plugin guide](../../../docs/plugins.md) for the full protocol.
