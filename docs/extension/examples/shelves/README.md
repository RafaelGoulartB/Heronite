# Shelves

This desktop example puts three library presets and a shortcut to Statistics
in the footer. The presets keep search, favourites and installation filters.
Choose a preset to change the saved view, or edit the choices in `main.js`.

The extension only requests the desktop permission. It also offers a
Recently played command to the command palette and to the companion Relay
theme. Switch the footer off in Settings → Extensions → UI & Activity.

The host must support the footer target and `app.setView`. Run
`heronite-rs ext capabilities` to check.
