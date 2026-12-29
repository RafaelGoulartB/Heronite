# Synthetic Legendary save

The manifest and chunk in this directory are the output of [Legendary 0.21.1's SaveGameHelper](https://github.com/legendary-gl/legendary/blob/0.21.1/legendary/utils/savegame_helper.py) for a fictional account and game. The tests load both objects in memory. No Epic connection or user data is involved.

With Legendary 0.21.1 available in a disposable Python environment, run this from an empty temporary directory to produce an equivalent set. Chunk IDs are random, so the file name and the references in the manifest change on every run.

```python
from datetime import datetime
from pathlib import Path
from legendary.utils.savegame_helper import SaveGameHelper

root = Path("input")
(root / "slot").mkdir(parents=True)
(root / "progress.dat").write_bytes(b"cloud from Legendary")
(root / "slot" / "save.bin").write_bytes(bytes([1, 2, 3]))
objects = SaveGameHelper().package_savegame(
    str(root.resolve()), "Synthetic", "test", "{AppData}/Game",
    manifest_dt=datetime(2026, 11, 22, 22, 22, 22),
)
for name, obj in objects.items():
    print(name)
    Path(Path(name).name).write_bytes(obj.read())
```

If replacing these files, update the chunk key and the corresponding `include_bytes!` in [the Epic storage tests](../../../src/saves/storage/tests.rs).
