# Publishing for more than one Heronite version

A player who stays on an older Heronite should still be able to install a
compatible release after removing it. Keep the add-on id and list URL
stable. A newer client can then offer an upgrade from that same list.

## Publishing to the Heronite catalog

Keep your newest pins in the entry. When a release raises its requirements,
copy the older package and preview pins (or both metadata files) to
`previous`, newest first. Each set must point to immutable files in the
same repository. See the [catalog instructions](https://github.com/RafaelGoulartB/heronite-addons/blob/main/CONTRIBUTING.md)
for an example. The catalog builds each release independently.

| Kind | Compatibility declared by the package |
| --- | --- |
| Desktop theme | `api` in `theme.toml` and the desktop kind |
| Console theme | `format` in `console-theme.json` |
| Extension | `api` and optional `platforms.os` in `extension.toml` |
| Metadata source | `api` in `source.toml` |

When a feature requires a newer host **within the same API**, put
`"minHeronite": "2.6.0"` on that release's **catalog entry**. Use the
first version that actually supports the required feature. For instance,
an API 1 extension using a footer widget or requiring the HUI `layout` or
`disclosure` node needs the newer host. The catalog cannot infer which
nodes a script will create at runtime. An optional feature can instead use [capability discovery](desktop-api.md#discover-what-a-build-supports)
and keep its older behavior when the feature is absent.

A minimum in a list governs offers from that list. Someone installing
a file or folder directly only gets the package's own compatibility
checks. Test with the oldest host you support.

## Hosting an index

Keep the existing index header and array, including the array when it is
empty. In addition to `themes` or `extensions`, an index can have a
top-level `releases` array of **complete entries of the same kind**.
Include the version, contract, identity, file hashes and sizes, and the
same metadata as for any other entry. No field is inherited.

For example, to publish two releases of a desktop theme alongside a new
one, the rows can be arranged as follows.

| Array | Id | Version | API | Visible to 2.5.0 |
| --- | --- | --- | --- | --- |
| `themes` | `bento-grid` | 1.0.1 | 1 | Yes |
| `releases` | `bento-grid` | 1.1.0 | 2 | No |
| `releases` | `folio` | 1.0.0 | 2 | No |

Heronite 2.5.0 reads only the original array and cannot enforce
`minHeronite`. Put at most one release per id there. Use `releases` for
items requiring newer clients, including ids with no older release.
Keep the combined list within the existing entry and byte limits.

Readers that support `releases` choose the highest compatible semantic
version of each id, regardless of array order. A prerelease sorts before
its final version. Build metadata does not increase precedence. Use a
distinct version for every release. `minHeronite` is inclusive. A newer
API or format can be skipped before decoding its future fields.

Extension withdrawals apply across the active lists. A fallback comes
from the same list as the selected extension. The selected row supplies
the entire gallery card, the permissions summary and the files to verify.
A failed download or checksum check fails the installation. It never
triggers an unapproved switch to another archive.

The offline cache keeps the original index. A newer build can select a
different release from that same copy. Updates require a strictly higher
version and remain subject to the usual confirmation and permission checks.
