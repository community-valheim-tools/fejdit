# decheat

The game tracks cheating in three places. `world decheat` and
`character decheat` clear them on request.

| Marker | Where | Acted on by 1.0.20 when |
|---|---|---|
| `cheated` key | any world object | the int is exactly `2` |
| `cheatedQueued` key | smelters, fermenters, cooking stations | non-zero |
| item cheated bit | `items`, `itemData`, `<n>_itemData` blobs, and the character's inventory | the blob's item version is 110 or later |
| used-cheats flag | character profile | always |

**Stale and live.** Game builds up to 1.0.17 stored `cheated` as a bool
(`1`). 1.0.20 made it a revision, so a leftover `1` reads as not cheated;
that is how the "reset the cheated flag" of its patch notes works, and
nothing is rewritten on load. Item blobs below version 110 likewise still
carry the bit and load as clean. Those are *stale*; the rest are *live*.

Without options everything is removed. `--stale-only` removes only the
stale markers: the file gets smaller and no build behaves differently. Note
that "stale" is judged against 1.0.20; a 1.0.14 client opening the same
world would read some of those `1`s as cheated.

## world decheat

```
fejdit world decheat <WORLD> (--in-place | --output PATH | --dry-run)
                     [--stale-only] [--prefab GLOB] [--detailed] [--json] [--upgrade]
```

`--prefab` limits the walk to objects whose prefab matches the glob, for
the case of one chest or one piece marked wrongly. `--detailed` breaks the
cleared markers down by prefab. Inventories keep their own version and
encoding, as with `fix-slot-collisions`.

## character decheat

```
fejdit character decheat <FILE.fch> (--in-place | --output FILE | --dry-run) [--stale-only]
```

Clears the cheated bit of every carried item and the profile's used-cheats
flag. The in-world player blob is otherwise left byte for byte, including
anything a newer game appended to it, and the profile version is not
changed (unlike `rename`). The used-cheats flag is always live, so
`--stale-only` leaves it.

## What the game puts back

- An item whose damage totals more than 10000 is flagged again whenever it
  loads (`ItemDrop.EnsureValid`), whatever the file says.
- Starting global keys in the `.fwl` can name cheat modifiers; those are not
  touched.
- The cheated state is also derived at run time from a modded client
  (`Game.isModded`), which is never saved.
