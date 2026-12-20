---
name: turan-design
description: Use when building, editing, or visually reviewing Turan's Rust/GPUI screens and plugin interfaces to follow its existing minimal glass design language.
---

# Turan design language

Turan is a desktop launcher designed for fast keyboard use. New screens should feel like a continuation of the main launcher: compact, calm, translucent, and focused on content. Plugin screens follow the same design language.

## Code references

Paths are relative to the project root. Before making changes, read the relevant screen and the references needed for the task. Use the current code as the source of truth for dimensions and APIs:

- `src/appearance.rs`: `Palette`, light/dark themes, `surface()`, and `divider()`.
- `src/glass.rs`: native window glass implementation.
- `src/launcher.rs`: main search field, list rows, selection, and spacing.
- `src/ui/select.rs`: shared `GlassSelect` and `SelectOption`.
- `src/command_icons.rs`: SVG symbols and application asset paths.
- `src/plugin_screen.rs`, `src/plugin_form.rs`: plugin screens and controls rendered by the host.

## Surfaces and colors

- Get colors from `Palette::current(cx)`. Avoid adding fixed gray, white, or black colors for individual screens.
- Use `palette.surface(palette.card/inset/selected/...)` for ordinary surfaces and `palette.divider()` for separators. Choose the appropriate palette field for text and status colors.
- The window and shared theme provide the glass effect. Prefer a few subtle surfaces over large opaque panels, nested cards, and borders around every section.
- Dropdown menus are a readability exception: their surfaces must be opaque enough to prevent underlying text from showing through the options. Preserve the glass style with thin borders, rounded corners, and compact padding. Do not apply low opacity to menus indiscriminately.
- Make hover and selected states clearly distinguishable. Check contrast in both light and dark themes.

## Scale and layout

These are starting references; prefer the dimensions of neighboring components:

| Element | Reference |
| --- | --- |
| Body and reply text | 13 px, 19 px line height |
| Secondary text and control labels | 11–12 px |
| Compact headings and chat input | 14 px; approximately 22 px line height for input |
| Main search text | 22 px, approximately 30 px line height |
| Small icon action | 24 × 24 px |
| Compact select | Approximately 30 px high |
| Main list row | Approximately 52 px high |
| Horizontal screen padding | Approximately 18–24 px, depending on the existing screen |
| Spacing between related controls | Approximately 8 px |

- Use compact controls instead of oversized form headings, tall buttons, and large filled reply cards.
- Do not let large text inherit the smaller body line height. Consider input height, line height, and padding together. Ascenders and descenders must remain visible in samples such as `günaydın`, `gypq`, and `İĞŞç`.
- Keep controls away from window edges. Align headings, content, and input areas deliberately.
- In narrow layouts, use `min_w_0`, appropriate flex behavior, and truncation where needed. Preserve full reply text in scrollable content instead of truncating it to fit.

## Shared components

- Reusable visual controls belong in the main Rust project under `src/ui/`. Plugins describe these controls through data; avoid separate selects or themes for each plugin.
- Use `GlassSelect` for select controls. Give the trigger padding, align its value to the left and its chevron to the right, and provide clear hover/selection states, keyboard navigation, and search when needed.
- Use application asset paths for SVGs: `Icon::empty().path(Symbol::ChevronDown.path())`. Do not rely on default icons unavailable through the asset loader or substitute emoji for icons.
- Place secondary actions next to the relevant content as small icons with tooltips. Avoid a separate bottom button row for every action. Explain icon actions with a tooltip or accessible label.
- Keep loading, error, and empty states at the same compact scale. Ensure focus, selected rows, and disabled states remain visible.

## Current screen decisions

These are current product decisions. Adapt them when the user requests a different flow:

- In translation screens, text is entered in the main search field at the top, which stays visible after results arrive. Align language selectors to the right in the compact toolbar below it.
- DeepSeek Chat opens with **New Chat** first, followed by saved conversations. Selecting an entry opens the conversation; going back returns to and refreshes the list.
- The chat composer is compact and single-line, like the launcher. **Enter sends** instead of inserting an invisible extra line. Prevent empty submissions and duplicate submissions while a request is pending.
- Within a conversation, the New Chat action is a small plus icon to the right of the composer. Starting a new chat preserves existing conversations.
- Place the copy icon beside the corresponding assistant reply. Avoid a large “Copy Last Reply” button at the bottom.
- Separate assistant replies through content, spacing, and subtle surface differences when needed, rather than large opaque cards.

## Verification

Compare the changed screen with the main launcher: scale, spacing, surfaces, icons, and focus behavior should feel consistent. Check that open dropdowns cover underlying text, and test long text, diacritics, long replies, Enter/Escape behavior, and back navigation. If visual inspection is unavailable, state that limitation; do not present successful builds or tests as visual verification.
