# UI conventions (`app/`)

The main Collection screen (sidebar list, header bar, stage art, Focus panel, and Grid cards) keeps Heronite's classic desktop library look (originally modelled on Heroic's `LocalLibrary`). Everything floating over or replacing it (menus, dropdowns, context menus, dialogs, drawers, pages, and Settings) follows the **Glass design system** below.

## Stack

- GPUI via `gpui-kit = 0.7.1` (`use gpui_kit::*; use gpui_kit::prelude::*;`). When unsure of an API, inspect the pinned `gpui-pre`, `gpui-component`, and `gpui-base` sources in `~/.cargo/registry/src/`.
- Use `gpui-component` only for behaviour-heavy widgets: `input::{Input, InputState}` (text inputs) and `slider::{Slider, SliderState}`. Style all other controls using Heronite's own helpers.

## UI code layout

- `app/src/theme/`: all visual tokens (`color`, `font`, `layout`, `glass`, `scheme`, `component`, `pack`). Never hard-code a new colour twice; add a token here.
- `app/src/ui/`: shared primitives (`controls`, `fields`, `dialog` (`dialog`, `dialog_scrolled`, `drawer`), `dropdown` (`dropdown`, `menu_panel`, `menu_item`, `menu_separator`), `glass`, `scrollbar`, `colour_picker`, `window_area`, `hui` for extension UI rendering).
- `app/src/collection/`: main Collection screen (`CollectionView`), View/filter menu, Focus/Grid views, context menu, command palette.
- `app/src/dialogs/`: one dialog or drawer per file/directory (`Entity<V>` implementing `Render + EventEmitter<DialogEvent>`, built with `DialogCtx` and opened via `CollectionView::open_dialog`). Emit `DialogEvent::Changed` after data writes, `DialogEvent::Close` to dismiss.
- `app/src/pages/`: `☰` pages emitting `PageEvent`. Settings lives in one place (`pages/settings/`, `Ctrl ,`); Emulators and ROM folders live on the dedicated `☰ Emulators` page.
- `app/src/console/`, `app/src/overlay/`, `app/src/quick_launch/`: controller-first console mode, in-game overlay, and standalone quick launcher.

## Glass design system

### Backdrop and appearance
- GPUI has no CSS `backdrop-filter`. `CollectionView::glass_image` generates a single cached `Variant::Glass` texture of the selected art and publishes it via `ui::glass::set_backdrop`. **Never blur per frame or request a second blur.**
- Appearance settings live in `appearance.json` under `AppPaths` (not the data folder). Read them through `theme::*` (`glass_fill`, `glass_art_dim`, `page_backdrop`, `accent`, `accent_alpha`, `font_body`, `font_heading`, `panel_rgb`), never from the file or hard-coded RGBs. Sliders apply live and save on release off the UI thread.
- Always size layouts from `ui::window_area::content_size` / `content_bounds` (not `window.viewport_size()`), and inside Settings from `settings::room(window)`.

### Themes, contrast, and motion
Heronite supports Dark (default), Light, System, and Custom themes (`theme/scheme.rs`). Every UI surface must maintain at least **4.5:1** text contrast on both dark and light themes:
- Use `theme::ink_a(a)` for adaptive foreground ink, `recess_a` for wells, `shadow_a` for shadows, `text_bright()` / `text_primary()` / `text_muted()` / `text_dim()` for text, and `theme::contrast_a(a)` for faint text over art.
- Reserve `white()` / `white_a` / `black_a` for elements sitting directly over images (cover badges, art overlays) or permanently dark screens.
- Pass dynamic data colours (status, scores, category colours) used for text or icons through `theme::readable(c)` (dots and bars may use the raw colour).
- Permanently dark screens (Console mode, Statistics, screenshot viewer) are driven by the root view calling `theme::set_dark_only(cond)`; the in-game overlay calls `theme::set_dark_only(true)`. Previews of an alternate theme build inside `theme::drawn_as(light, ..)`.
- Items that change places slide there with `ui::flip` (a key each, one `epoch` for the list): it needs no fixed sizes and follows the Motion preference by itself.
- Respect the user's Motion preference through `theme::animations()` and `theme::fades()` (`HERONITE_NO_ANIMATIONS` forces animations off).

### Surfaces, menus, dialogs, and pages
- **Surfaces (`ui::glass`):** `glass_panel(radius)` (popovers 20, drawers 24, sheets/modals 26) and `glass_menu_surface(radius)` (menus/dropdowns 14). Children are not automatically clipped to rounded corners: give edge-to-edge children matching radii.
- **View options (`collection/view_options/`):** the menu of the Focus / Grid switch, one file per tab. What it changes shows on the Collection behind at once, so every row goes through `look_row`: while a slider or a section is held, the other rows and the menu's surface fade out. A new choice also goes in `state.rs` (`LookState`), which "Hold to compare", the resets and their Undo read.
- **Menus (`ui::dropdown`):** `menu_panel(min_w)`, `menu_item(id, active)`, `menu_separator()`, `dropdown(..)`. Context menu rows must use `collection/context_menu.rs::item` and fit into the grouped action layout (`menu_place`).
- **Dialogs & drawers (`ui::dialog`):** `dialog(DialogProps, body, footer, on_close)` (or `dialog_scrolled` for long content) for modals; `drawer(DrawerProps, header, body, footer, on_close)` for right-hand sheets with fixed header/footer slots (e.g. Mods); `drawer_with_menu` adds a menu column beside the body (Game settings).
- **Pages (`pages/mod.rs`):** build `☰` pages with `sheet(id, title, lead, actions, max_w, window, close, column)` so content stays centred up to `max_w`. Use `content_width(window)` to adapt columns for narrow (~640–780px), standard (~1000px), and ultrawide windows. Keep confirmations inside pages as inline card rows (text + Cancel + Danger button), not nested modals.
- **The ☰ menu (`collection/nav_menu.rs`):** the end of a row says one short thing (`Trailing`): a quiet fact (a count, the logos of the stores connected, a shortcut), which gives its place to the row's pin while the row is pointed at, or something that runs or needs the user, which stays beside the pin. Nothing is said when there is nothing to say; no explanations there. Console mode comes last, on its own, and is the one entry in bold (`Look::Special`): it changes the whole app and opens no page. The rows shrink to fit a short window.
- **Pages with a list (`pages/side_nav.rs`):** Stores, Software, Emulators and the Wine Manager are a list, a pinned `header` and one column of `BODY_MAX` (Settings' forms have the same width). The first card of a store or an emulator is `pages/shelf.rs::games_card`: how many games there are and what to do with them, over a `Shelf` of their covers. A count said there is not repeated in the header. An item with no state of its own (an overview, a store nothing was read of) has no dot. Items without a logo are told apart by two letters (`side_nav::Mark::Letters`). A page of one column (Downloads) is the same `side_nav::sheet` without a list.
- **Covers outside the Collection (`pages/shelf.rs`):** take them from `GameArt`, the one texture cache of these pages, freed when the page goes out of sight; `GameArt::library` and `GameArt::chains` are for a page that only has the games' keys; `cover_tile` draws one and `fit` sizes a row of them. A hidden game's cover shows veiled, and only on Settings → Library.

### Controls and forms
- **Controls (`ui::controls`):**
  - Switches: `toggle`, `toggle_row`, `mini_checkbox` (no square checkboxes).
  - Buttons: `button(id, kind, label)` / `button_sm` / `action_button`: pill-shaped, sentence case (`Glass`, `Primary`, `Ghost`, `Danger`; no outlined buttons).
  - Tabs: `tabs(id, items, active, on_select)`: segmented pills (no underlined tabs).
  - Header tabs (`collection/nav_tabs.rs`, a theme's `[interface] tabs` or an extension's `[[contributes.nav_tabs]]`): a strip after ☰ drawn like the Focus / Grid switch, the Collection's tab first and the page on screen marked; the tabs that do not fit are left out from the end. Every other page's top bar shows the same strip and no title: a page names itself in its own sheet (only an extension's page without a tab keeps its title there).
  - Structure: `card` / `card_box` + `row(label, desc, control)` + `with_sub_rows(parent, rows)`, `caption`, `page_heading`, `dialog_title`, `help_text`, `kicker` (the **only** uppercase text), `kbd`, `close_button`, `nav_pill`.
  - Avoid flat grey modals and hard-coded colours outside `app/src/theme/`.
- **Forms (`ui::fields`):** always import form elements from `crate::ui::fields` (never create custom local inputs/selects): `new_input`, `new_textarea`, `input_box`, `textarea_box`, `text_field`, `path_field` + `choose_path`, `search_box`, `on_commit`, `labeled`, `field_label`, `select_field`, `TagField`.

### Settings, command palette, and console mode
- **Settings (`pages/settings/`):** each section is a title, lead (`Section::blurb`), and captioned cards of rows. Start process/disk work in `SettingsPage::on_section_shown`, never at page creation. Related sections share an item of the list and are its header's tabs (`section.rs`, `FAMILIES`), like the topics of a long one (`TOPICS`). Register new settings in `pages/settings/search.rs` (`INDEX`, or `TOPICS` when the section has tabs) so `Ctrl F` finds and highlights them. Check layouts at 640px, ~780px, and 1000px.
- **Scrolling areas:** give each one a visible bar with `ui::with_scrollbar` (`ui::scroll_of` keeps the scroll when the view has no field for it); GPUI draws none by itself.
- **Per-game settings and Game defaults (`dialogs/settings_panel/`):** a new setting is a `Setting` in `layout.rs` (its block, name, search words, whether it folds under "More options"), says which games have it in `available.rs`, and is drawn in `desktop.rs` and `console/settings.rs`. The search, "Changed" and the counts follow.
- **Command palette (`collection/palette/`):** discovers actions automatically. Add game actions in `collection/game_actions.rs` (`GameAction`) and page actions in the page's `PaletteCommands`. Keep unavailable actions visible with `disabled(Some(reason))` instead of hiding them silently.
- **Console mode (`app/src/console/`):**
  - Keep desktop `render` unchanged: when `console::active()` is true, delegate to `render_console` and implement `console::PadTarget` (`on_pad` + `hints`).
  - Register console-capable dialogs in `console::registry::hook_for`, and page hooks in `nav.rs`.
  - Build console screens from `console::kit` (scale sizes through `u()`), `console::list` / `ListNav`, and `console::sheet`.
  - A screen with several sections has them in the column of `console::nav_column`.
  - Never place desktop text inputs or OS file pickers in console layouts: use `console::osk::Osk` and `console::browser::Browser` so everything works with a controller.

## Implementation rules

- **No I/O or heavy work in `render`:** compute library-scale aggregations (e.g. Statistics snapshots) off the UI thread and only read precomputed state in `render_*`. Paint dense charts/grids as single elements and cap long lists.
- **Data writes:** always write data-folder files through `heronite_data::json_store` or backend crates in `crates/`.
- **Images:** load covers and art through `CollectionView::cover` / `ImageStore` (LRU GPU texture cache). For one-off rasters, decode with `heronite_images` in `background_spawn`.
- **Icons:** store SVGs in `app/assets/icons` (prefer `@mui/icons-material` paths), register them in `app/src/icons.rs`, and record any new third-party icon source in [THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md).
- **Internationalization (`heronite_i18n`):**
  - Write source text in English via `tr!`, `trn!`, `trc!`, or `n_!` (for constant tables). Never concatenate sentence fragments (word order varies across languages) and never translate values that are saved or parsed.
  - Add translations to every `crates/i18n/locales/<lang>/<area>.json` (`pt-BR`, `es` neutral `tú`, `de` `du`, `fr` `vous`, `zh-CN`, `ru` `вы`, `tr`, `pl`). Run `cargo test -p heronite-i18n` to verify missing keys, unused keys, and placeholder parity.
  - When adding or changing a `trn!` pair, also add its four Polish forms (`one`, `few`, `many`, `other`, in that order) to `crates/i18n/plurals/pl.json`; the same coverage test reports missing, unused and malformed entries there.
  - Keep community/gaming terms in English across all locales (Wine, Proton, DXVK, shaders, frame generation, overlay, runner, launcher, preset, backlog, replay, sandbox, logs, store/tool names).
  - Budget for text expansion (~25% in Portuguese/Spanish, up to ~35% in German with long compound words): give buttons/pills breathing room and apply `min_w_0()` + `truncate()` on flexible labels.
- **Platform parity:** Linux uses Wayland layer-shell for overlay/quick-launch surfaces and Guide for controller chords; Windows uses topmost tool windows (suppressed over exclusive fullscreen) and `Back+Start` on XInput controllers. Gate OS-specific UI via `heronite_platform::Feature`.

## Verifying visually

UI changes must be verified visually before opening a PR:

1. Build `cargo build -p heronite` (defaults to `target/debug/heronite-rs`), or build with `--profile quick` and pass `target/quick/heronite-rs` as `scripts/shot.sh`'s third argument.
2. Capture off-screen on Hyprland with [`scripts/shot.sh`](../scripts/shot.sh):
   ```bash
   HERONITE_DATA_DIR=/tmp/heronite-fixture-copy \
     SHOT_ENV="HERONITE_DEBUG_PAGE=settings:appearance" \
     scripts/shot.sh /tmp/shot.png
   ```
   `scripts/shot.sh` launches Heronite silently on Hyprland workspace 7 with `HERONITE_NO_ANIMATIONS`, `HERONITE_NO_SINGLE_INSTANCE`, `HERONITE_NO_TRAY`, `HERONITE_NO_ONBOARDING`, and `HERONITE_NO_GAMEPAD`, captures it with `grim -T` (including a warm-up pass), prints PSS memory usage, and closes only the window it spawned.
3. Common `SHOT_ENV` hooks: `HERONITE_DEBUG_SELECT`, `HERONITE_DEBUG_PAGE`, `HERONITE_DEBUG_DIALOG`, `HERONITE_DEBUG_DROPDOWN`, `HERONITE_DEBUG_MENU`, `HERONITE_DEBUG_CONSOLE`, `HERONITE_DEBUG_OVERLAY`, `HERONITE_DEBUG_FAKE_DOWNLOAD=saved` (runs the queue of `download-manager.json` without downloading or saving anything). Check the relevant module's `debug.rs` for area-specific flags.
4. **Safety rules:**
   - Always test write paths against a copy (`HERONITE_DATA_DIR`), never your real library.
   - Never open test windows on active workspaces, switch workspaces, move the real mouse, or launch real games, emulators, Steam, or Ludusavi backups during automated checks.
   - If late-arriving textures (covers, icons) are missing in a capture, raise the wait argument (`scripts/shot.sh /tmp/shot.png <wait_s>`).
