# UI conventions (`app/`)

The main Collection screen (sidebar list, header bar, stage art, Focus panel, Grid cards and List table) keeps Heronite's classic desktop library look (originally modelled on Heroic's `LocalLibrary`). Everything floating over or replacing it (menus, dropdowns, context menus, dialogs, drawers, pages, and Settings) follows the **Glass design system** below.

## Stack

- GPUI via `gpui-kit = 0.7.1` (`default-features = false`; `use gpui_kit::*; use gpui_kit::prelude::*;`). When unsure of an API, inspect the pinned `gpui-pre` and `gpui-base` sources in `~/.cargo/registry/src/`.
- Use Heronite's thin `gpui-base` wrappers for behaviour-heavy widgets: `ui::input_widget::{Input, Textarea}` (backed by `gpui_kit::base::input::{InputState, TextareaState}`) and `ui::slider::{Slider, SliderState}`. Style all other controls using Heronite's own helpers.

## UI code layout

- `app/src/theme/`: all visual tokens (`color`, `font`, `layout`, `glass`, `scheme`, `component`, `pack`). Never hard-code a new colour twice; add a token here.
- `app/src/ui/`: shared primitives (`heading` for heads, group labels and empty states, `controls`, `fields`, `dialog` (`dialog`, `dialog_scrolled`, `drawer`), `dropdown` (`dropdown`, `menu_panel`, `menu_item`, `menu_separator`), `glass`, `scrollbar`, `colour_picker`, `window_area`, `hui` for extension UI rendering).
- `app/src/collection/`: main Collection screen (`CollectionView`), View/filter menu, Focus/Grid/List views, context menu, command palette.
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

### The shape of every screen
Pages, dialogs, drawers and popovers say the same things in the same places. Start from the helpers below: a new screen that draws its own title, tabs, error or empty list is a bug. The rows in List and the items of the Focus list and the Grid, the overlay and Console mode have looks of their own.

| Part | How it looks | Helper |
| --- | --- | --- |
| Head | Icon in the accent, title (20px), one muted sentence under it, tabs or steps under that, then a line | `heading::header` (pages), `DialogProps` (dialogs), `drawer_header` + `drawer_bar` (drawers) |
| Body | Groups of cards; it scrolls between the head and the footer, with a visible bar | `caption` + `card` / `card_box` |
| Footer | After a line: what is going on or secondary actions on the left, the buttons on the right | the `footer` of `dialog` / `drawer` |
| Group in a list or a menu | Small capitals and a thin line | `heading::group_label` |
| Popover | Title (16px), one muted line, content | `heading::popover_panel` + `popover_title` + `help_text` |
| Something went wrong | Red tile with the warning icon, as wide as its place | `error_box`, `error_box_with` (what the program said, quieter) |
| Nothing to list | Icon in a round tile, a short title or none, one sentence that says what would fill it | `heading::empty_state` |
| A row of a menu with nothing in it yet | The buttons that add the first one, as quiet pills (`quiet_pill`: no fill, muted), and no paragraph: the explanation is their tooltip | |

- **The sentence of the head (`lead`)** says what the screen is for, once. A question ("Remove X?") or what happened is not a lead: the body says it. Do not repeat the lead in the body, and do not put a second title there.
- **Titles** are in sentence case. A dialog about one game says what it is, then the game: "Links · Celeste" (`title_of`). A drawer about one game has the game as its title, and says what it is in the lead ("Game settings · Epic · Installed").
- **One icon for one thing:** the same in the menu that opens a screen, in its head and in its tab (Mods is always `AutoAwesome`, Extensions always `Extension`).
- **Buttons of a footer:** at most one `Primary`, the action the dialog is for, and it comes last. `Cancel` (or `Close` next to an action) is `Ghost`, right before it. A dialog that applies its changes as they are made has nothing to confirm: it ends in a single `Glass` "Done" ("Close" when it only shows something). Removing for good is `Danger`. Inline confirmations follow the same rule. A footer with several actions wraps (`flex_wrap` + `justify_end`): it must fit a window of 640px in German.
- **Names of controls** are in sentence case: `caption` above a card, `field_label` above a field, `menu_line` in a menu. Capitals are for `group_label` (what divides a list) and for the `kicker` of the welcome screens, nothing else.
- **Fields go on a card**, not loose on the dialog; related switches are the rows of one card.
- **Rows with a picture** have it in `heading::mark_box` (32px) on the left; moving is `ArrowUpward` / `ArrowDownward` and removing `DeleteOutline`, both round icon buttons with a tooltip.

### Surfaces, menus, dialogs, and pages
- **Surfaces (`ui::glass`):** `glass_panel(radius)` (popovers 20, drawers 24, sheets/modals 26) and `glass_menu_surface(radius)` (menus/dropdowns 14). Children are not automatically clipped to rounded corners: give edge-to-edge children matching radii.
- **Menus that hold controls (the filters in `collection/view_menu/`, View options)** read like the ☰ menu: names in `text_primary`, a muted icon before them in the filters, thin `menu_separator`s between groups and no headings in capitals. The control is beside its name (`menu_line`, `option_row`) and goes under it only when there is no room; no line is left with a single switch and nothing else. The controls themselves are the ones of the rest of the app: Glass pills, and `seg_track` + `seg_item` with the lifted grey for the choice in use. Leave about 10px between lines, and make the menu as wide as its controls need, not more.
- **Collection views** share a segmented switch with Focus, Grid and List. Click a segment to switch views or the active segment to open its options. The chevron follows the active segment. `Ctrl L` focuses the switch. Use the arrow keys and Enter to choose a view. In List, Tab moves from the switch to the column picker.
- **List** keeps its table independent of the rows in the Focus sidebar. The table header and virtual rows use one layout in `collection/table/`. Row height follows Density until the user sets it in Appearance or List options. Use the same height for rendered rows and scroll estimates. The picker (`dialogs/list_columns.rs`) edits an ordered draft, including custom fields by permanent ID. Apply saves it. Column order and widths belong to the user, while a saved View includes the sort and filters.
- **View options (`collection/view_options/`):** the menu under the active view in the header, one file per tab. What it changes shows on the Collection behind at once, so every row goes through `look_row`: while a slider or a section is held, the other rows and the menu's surface fade out. A new choice also goes in `state.rs` (`LookState`), which "Hold to compare", the resets and their Undo read.
- **Menus (`ui::dropdown`):** `menu_panel(min_w)`, `menu_item(id, active)`, `menu_separator()`, `dropdown(..)`. A list opened from inside a menu, a dialog or a page has a `press_catcher` under it: a click anywhere else closes that list and nothing more (the fields of `ui::fields` have it). Context menu rows must use `collection/context_menu.rs::item` and fit into the grouped action layout (`menu_place`).
- **Dialogs (`ui::dialog`):** `dialog(DialogProps::new(id, icon, title, width), body, footer, on_close)`, with `.lead(text)`, `.bar(tabs)`, `.height(h)` for a dialog that keeps its size while its content changes, and `.side(column, h)` for one that lists on its left what it can show (What's new). The head, the lines, the scroll of the body and its bar come with it, and it never gets wider than the window; `dialog_scrolled` is for a dialog that needs the scroll handle itself. Size a list inside one from `CHROME_H` (+ `LEAD_H`), not from a number of your own.
- **Drawers (`ui::dialog`):** `drawer(DrawerProps, header, body, footer, on_close)` for right-hand sheets (e.g. Mods); `drawer_with_menu` adds a menu column beside the body, drawn like the lists of the pages (Game settings). The mark of `drawer_header` is the game's cover, or `drawer_icon`. A drawer is for what is edited while the Collection stays in view; anything else is a dialog.
- **Popovers of the header (update, Steam, ffmpeg, metadata):** `popover_panel`, as wide as its text needs, with small buttons (`button_sm`).
- **Pages (`pages/mod.rs`):** build `☰` pages with `sheet(id, title, lead, actions, max_w, window, close, column)` so content stays centred up to `max_w`. Use `content_width(window)` to adapt columns for narrow (~640–780px), standard (~1000px), and ultrawide windows. Keep confirmations inside pages as inline card rows (text + Cancel + Danger button), not nested modals.
- **The ☰ menu (`collection/nav_menu.rs`):** the end of a row says one short thing (`Trailing`): a quiet fact (a count, the logos of the stores connected, a shortcut), which gives its place to the row's pin while the row is pointed at, or something that runs or needs the user, which stays beside the pin. Nothing is said when there is nothing to say; no explanations there. Console mode comes last, on its own, and is the one entry in bold (`Look::Special`): it changes the whole app and opens no page. The rows shrink to fit a short window.
- **Pages with a list (`pages/side_nav.rs`):** Stores, Software, Emulators and the Wine Manager are a list, a pinned `header` and one column of `BODY_MAX` (Settings' forms have the same width). The first card of a store or an emulator is `pages/shelf.rs::games_card`: how many games there are and what to do with them, over a `Shelf` of their covers. A count said there is not repeated in the header. An item with no state of its own (an overview, a store nothing was read of) has no dot. Items without a logo are told apart by two letters (`side_nav::Mark::Letters`). A page of one column (Downloads) is the same `side_nav::sheet` without a list.
- **Covers outside the Collection (`pages/shelf.rs`):** take them from `GameArt`, the one texture cache of these pages, freed when the page goes out of sight; `GameArt::library` and `GameArt::chains` are for a page that only has the games' keys; `cover_tile` draws one and `fit` sizes a row of them. A hidden game's cover shows veiled, and only on Settings → Library.

### Controls and forms
- **Controls (`ui::controls`):**
  - Switches: `toggle`, `toggle_row`, `toggle_row_info`, `inline_switch` (a small one with its name, in a line), `mini_checkbox`. No square checkboxes: what is picked among many has the round `tick`.
  - Buttons: `button(id, kind, label)` / `button_sm` / `action_button`: pill-shaped, sentence case (`Glass`, `Primary`, `Ghost`, `Danger`; no outlined buttons).
  - Tabs: `tabs(id, items, active, on_select)` or `icon_tabs` (with icons, for the views of a dialog or a page): segmented pills (no underlined tabs). In a menu, `seg_track` + `seg_item` make the same control in its smaller size.
  - Header tabs (`collection/nav_tabs.rs`, a theme's `[interface] tabs` or an extension's `[[contributes.nav_tabs]]`): a strip of tabs after ☰, the Collection's tab first and the page on screen marked; the tabs that do not fit are left out from the end. Every other page's top bar shows the same strip and no title: a page names itself in its own sheet (only an extension's page without a tab keeps its title there).
  - Structure: `card` / `card_box` + `row(label, desc, control)` + `with_sub_rows(parent, rows)`, `caption`, `help_text`, `kbd`, `close_button`, `nav_pill` (the rows of a list of pages, with the accent bar on the open one).
  - Corners: cards, fields and rows take `r_card()`, `r_input()` and `r_item()`, which follow the desktop theme, never the constants.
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
  - Add translations to every `crates/i18n/locales/<lang>/<area>.json` (`pt-BR`, `es` neutral `tú`, `de` `du`, `fr` `vous`, `zh-CN`, `ru` `вы`, `tr`, `ja`, `pl`, `uk` `ви`, `it` `tu`). Run `cargo test -p heronite-i18n` to verify missing keys, unused keys, and placeholder parity.
  - When adding or changing a `trn!` pair, also add its four forms (`one`, `few`, `many`, `other`, in that order) to both `crates/i18n/plurals/pl.json` and `crates/i18n/plurals/uk.json`. The same coverage test reports missing, unused and malformed entries there.
  - Keep community/gaming terms in English across all locales (Wine, Proton, DXVK, shaders, frame generation, overlay, runner, launcher, preset, backlog, replay, sandbox, logs, store/tool names).
  - Budget for text expansion (~25% in Portuguese/Spanish, up to ~35% in German with long compound words): give buttons/pills breathing room and apply `min_w_0()` + `truncate()` on flexible labels.
- **Platform parity:** Linux uses Wayland layer-shell for overlay/quick-launch surfaces and Guide for controller chords; Windows uses topmost tool windows (suppressed over exclusive fullscreen) and `Back+Start` on XInput controllers. Gate OS-specific UI via `heronite_platform::Feature`.

## Verifying visually

Before opening a PR, verify UI changes in German on the dark and light themes at 1280×900, 900×700 and 640×480.

For a long navigation label, try [Stores and apps in Russian](../assets/screenshots/stores-navigation-ru.webp) or Turkish with more than four stores connected. The menu should leave room for the logos and the extra store count. The panel title should wrap inside the sidebar.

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
