# Security policy

## Reporting a vulnerability

Please **do not open a public issue** for a security problem. Report it privately instead:

1. Go to the [Security tab](https://github.com/RafaelGoulartB/Heronite/security) of this repository.
2. Click **Report a vulnerability** and fill in the form.

Only the maintainers can see the report. If you cannot use GitHub, email [security@heronite.app](mailto:security@heronite.app) instead. Include what an attacker could do, the steps to reproduce it, and the Heronite version (**Settings → About**).

You will get an answer within 7 days. Once the problem is fixed and a release is out, the advisory is published with credit to you, unless you prefer to stay anonymous.

## Supported versions

Security fixes go into the latest release. Please update to it before reporting.

## What counts

Heronite handles credentials, runs untrusted community add-ons, and starts programs on your machine. Reports about these are especially welcome:

- **Credentials:** store sessions (including Epic's `user.json` from legendary in the data folder, GOG, Amazon, itch.io), API keys (IGDB, Nexus Mods, RetroAchievements), cloud sync accounts, extension secrets, and other tokens Heronite stores or sends.
- **Sandboxes, add-ons, and themes:** QuickJS or process-sandbox escapes (`heronite-ext-host`, `heronite-metadata-ext`, and the bubblewrap game sandbox in `heronite_launch::sandbox`), permission or host-allowlist bypasses, and unsafe archive extraction or path traversal when installing packages (`heronite-package`, `heronite-themes`).
- **Running programs:** anything that makes Heronite run a command or executable the user did not choose, for example through launch options, game metadata, `heronite://` links (and the older `heronite-rs://`), or downloaded tools/Wine/Proton builds.
- **Files:** writing or deleting files outside the folders Heronite is meant to touch.
- **Network:** sending data to a server the user did not expect.

Problems in external tools (Wine, Proton, legendary, and the others listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)) or a game itself should go to those projects.
