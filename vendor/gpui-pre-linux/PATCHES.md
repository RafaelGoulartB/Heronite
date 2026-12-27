# gpui-pre-linux 0.3.8, patched

The crates.io release of `gpui-pre-linux` 0.3.8 (Zed's `gpui_linux`), used
through `[patch.crates-io]` in the workspace `Cargo.toml`. Changes, in
`src/linux/wayland/client.rs` and `src/linux/x11/client.rs`:

- `drop_window` releases the shared `GpuContext` (wgpu instance, adapter,
  device and queue) when the last window is gone. Upstream keeps it for the
  life of the process, so an app closed to the tray kept the Vulkan device,
  its driver threads (the NVIDIA driver wakes about a hundred times a second)
  and its memory. The next window creates a new context.
- `open_window` copies `compositor_gpu` instead of taking it, so that new
  context picks the GPU the compositor runs on, like the first one.
- `prime_vulkan_context` (`src/linux/platform.rs`, called by the Wayland and
  X11 windows before `WgpuRenderer::new`) creates the context from Vulkan
  alone. Upstream's renderer brings up Vulkan and OpenGL together at every
  start (EGL and every driver's GL stack: ~45 ms and their libraries) even
  though a Vulkan adapter wins whenever one works. Software Vulkan is
  rejected there, and when no hardware Vulkan adapter works the context is
  left empty, so the renderer builds it with both backends as upstream does.

- `LinuxPlatform`'s `open_window`, `displays` and `primary_display`
  (`src/linux/platform.rs`) go through `gpui-zoom` (`vendor/gpui-zoom`,
  Heronite's own crate, a dependency added to `Cargo.toml` with its
  `wayland` feature): every window opens at the interface scale the app
  picked (Settings → Appearance → Zoom) and GPUI sees the displays at it.
  `get_ime_area` (`src/linux/wayland/window.rs`, `src/linux/x11/window.rs`)
  multiplies the text field's box by `gpui_zoom::factor`.

- `hide_cursor_until_mouse_moves` and `show_cursor` (`src/linux.rs`, exported from the
  crate root): GPUI only hides the cursor while typing and shows it again when the mouse
  moves. Heronite's console mode hides it while a controller is in use and shows it again
  on a key press. They reach the platform made last through a thread-local `Weak`, and
  the connection's (`display_connection.rs`) and each client's `show_cursor` call the
  existing `restore_cursor_after_hide`.

- `set_layer_keyboard_interactivity` (`src/linux.rs`, exported from the crate root,
  through the same `Weak`, `LinuxPlatform` and the Wayland connection) changes the
  keyboard mode of a live layer surface. The controller-opened overlay takes
  the keyboard only while editing a note. If the closing key is down, the
  handoff waits for its release so XWayland cannot repeat it in the game.
  GPUI sets the mode only at creation.

- `replace_activation_token` (`src/linux.rs`, exported from the crate root (`src/gpui_linux.rs`),
  through the same `Weak`, `LinuxPlatform::replace_activation_token_now` and the connection's
  and each client's `replace_activation_token`): swaps the Wayland client's
  `startup_activation_token`, which the next toplevel `open_window` hands to xdg-activation as
  upstream does with `XDG_ACTIVATION_TOKEN` for the first window, and returns the one it
  replaced so the caller puts it back. The quick launcher opens on a request another process
  forwards through the socket, with that process's token; without it GNOME leaves the window
  behind the focused one. Returns `None` and does nothing on X11.

- `pressed_chord` (`src/linux.rs`, exported from the crate root, through the same `Weak`,
  `LinuxPlatform::pressed_chord_now` and the connection's and each client's
  `pressed_chord`): the XKB names of the key held down and its modifiers, which `HeldKeys`
  (`src/linux/platform.rs`) keeps from each client's key events and drops when the window
  loses the keyboard. MangoHud tells the left and right Shift apart and GPUI's `Keystroke`
  does not, so Settings → MangoHud records its keys with this.

- Wayland frame pacing (`src/linux/wayland/client.rs`, `src/linux/wayland/window.rs`):
  Zed's open PR #65013 (https://github.com/zed-industries/zed/pull/65013), applied
  unchanged. Compositors that apply a commit only once its buffer is rendered (KWin,
  Mutter, and Smithay-based ones like COSMIC's cosmic-comp, through `add_blocker`)
  hold the frame callback back too, so a frame that missed a repaint delayed the next
  one by a whole refresh and the window ran at half the frame rate (a likely cause of
  issue #374, choppy scrolling on COSMIC). When the compositor reports its refresh
  rate through `wp_presentation`, the next frame now also starts about one refresh
  after the last one began if no callback has come yet. Drop this change when a
  release includes that PR.

- GPU logging: the Wayland client logs the GPU the compositor reported, and
  `prime_vulkan_context` logs why it fell back, under the target `gpui_linux::gpu`,
  which the app's logger keeps at info (`app/src/main.rs`, `log_enabled`).

- Binary size: drops the unused `wayland-protocols-plasma` (KDE window blur,
  which Heronite never requests) and `ashpd/trash` portal feature (Heronite
  uses the `trash` crate directly), removing ~453 KB of generated protocol
  tables from `.rodata`.

To update: copy the new release from `~/.cargo/registry/src/*/` over this
folder (without its `Cargo.lock`) and apply these changes again.
