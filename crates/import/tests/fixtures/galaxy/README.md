# Trying the Galaxy import

The SQL files contain a small synthetic library with the tables Heronite reads from Galaxy 2. The Python generator adds game folders, an empty file for a manually registered game and numbered PNGs. It requires only the Python standard library. It creates a new folder and prints the path to use in a debug build.

From the repository root, try this in a shell on a development machine.

```sh
galaxy=$(python3 scripts/galaxy-library.py target/galaxy-demo)
HERONITE_DEBUG_GALAXY="$galaxy" \
HERONITE_DATA_DIR="$PWD/target/galaxy-demo/Heronite" \
HERONITE_NO_SINGLE_INSTANCE=1 HERONITE_NO_ONBOARDING=1 \
HERONITE_DEBUG_PAGE=settings:launchers cargo run -p heronite
```

In PowerShell the same check uses these commands.

```powershell
$env:HERONITE_DEBUG_GALAXY = python scripts/galaxy-library.py target/galaxy-demo
$env:HERONITE_DATA_DIR = Join-Path $PWD 'target/galaxy-demo/Heronite'
$env:HERONITE_NO_SINGLE_INSTANCE = '1'
$env:HERONITE_NO_ONBOARDING = '1'
$env:HERONITE_DEBUG_PAGE = 'settings:launchers'
cargo run -p heronite
```

Only debug builds accept the absolute fixture path. Windows releases read the Galaxy folder under ProgramData. Linux releases have no Galaxy importer in Settings. Keep test data outside any real Galaxy or Heronite library. The test games have no playable binaries.

1. In **Settings → Connected apps → Other launchers**, look for **GOG Galaxy** with eight games. Enable it. The Collection gains three GOG installations and one game added by hand.
2. Include uninstalled games for six, then linked platforms for eight. One is hidden. **Show hidden games** reveals *Ember Archive*. No DLC, expired license, excluded product or catalogue preview should appear.
3. *Amber Horizon* has 24 h 47 min, five stars and the categories *Exploration* and *Weekend*. Change the rating, use **Bring in now** and check that the rating stays changed and the hours stay the same.
4. For the account picker, run the generator with `--two-accounts` and a new directory. The account ending in 2 has one game, *Amber Horizon II*, with seven minutes, two stars and a different tag.

The Rust tests also exercise a live SQLite writer, missing or corrupt data, repeated sync, the same game owned directly through GOG and removal of the imported games.
