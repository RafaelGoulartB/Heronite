# Relay

A two-scheme desktop theme. Resize the window to change the game banner and
library split. Open Tools to reveal game actions. The Downloads and Statistics
pages share a small navigation bar. Other pages keep the built-in layout.

Try `heronite-rs --theme-dev docs/extension/examples/relay` from the source
tree. Edit `layouts/focus.xml` to change all uses of the section component,
or `theme.toml` to change colours and translate its labels.

The optional [Shelves](../shelves) extension adds a footer and a shortcut.
The theme also works on its own. Check for `page`, `button` and `meter` in
`heronite-rs theme capabilities` before installing on an older build.
