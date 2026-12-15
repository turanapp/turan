# Turan macOS registration patch

Source: global-hotkey 0.10.0 from crates.io, under the included MIT/Apache licenses.

In src/platform_impl/macos/mod.rs, RegisterEventHotKey uses options = 0
instead of kEventHotKeyExclusive. On the development Mac, Command+Space
with Spotlight disabled returned eventHotKeyExistsErr (-9878) with exclusive
registration and noErr (0) with normal registration.

All other platform implementations are unchanged. Registration success alone
does not prove event delivery if a different application owns the shortcut.
