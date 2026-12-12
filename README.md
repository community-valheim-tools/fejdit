# fejdit

Command line tool for querying and editing Valheim (Fejd) save files:
worlds, in both the `.fwl` + `.db` pair of builds up to 0.221 and the world
directory of game 1.0, and characters (`.fch`).

```
fejdit world info   <WORLD> [--json] [--meta-only]
fejdit world rename <WORLD> <NEW NAME> (--in-place | --output DIR) [--keep-file-name] [--upgrade]
fejdit world find   <WORLD> [--item GLOB]... [--crafter GLOB] [--json]
fejdit world clean-netobj-corruption <WORLD> (--in-place | --output FILE|DIR | --dry-run) [--detailed] [--upgrade]
fejdit world keys   <WORLD> [--prefab GLOB] [--key NAME]
fejdit world portals <WORLD> [--json]
fejdit world fix-armor-stands <OLD WORLD> <NEW WORLD> (--in-place | --output DIR | --dry-run) [--detailed]
fejdit world fix-slot-collisions <WORLD> (--in-place | --output FILE|DIR | --dry-run) [--detailed] [--upgrade]
fejdit world decheat <WORLD> (--in-place | --output FILE|DIR | --dry-run) [--stale-only] [--prefab GLOB] [--detailed] [--upgrade]
fejdit character info   <FILE.fch> [--json] [--all-stats]
fejdit character rename <FILE.fch> <NEW NAME> (--in-place | --output FILE)
fejdit character decheat <FILE.fch> (--in-place | --output FILE | --dry-run) [--stale-only]
```

`<WORLD>` is either file of the pair, the bare stem, or a 1.0 world directory
(or any `_main.<N>.*` or `.chunk` file inside one); the rest is found next to
it.

## Analysis

`character info` summarizes a character: health, stamina, guardian power,
food, the headline stats (`--all-stats` for all of them), time played and
positions in each known world, Forge of Potential slots with the next roll
for each, and the inventory.

`world info` summarizes a world: its name, seed, version and layout, the
players who have visited, the in-game day, object and chunk counts, global
keys, and the most common prefabs (`--top`). `--meta-only` reads only the
metadata, which is fast on a large world.

`world keys` lists what a prefab carries, connections as `conn:Portal` or
`conn:Portal|Target` beside the property keys; `--key` filters on property
keys only. `--names FILE` supplements the tables in `data/`.

## Writing

Mutating commands never overwrite anything unless told to. `--output` writes
elsewhere; `--in-place` replaces the input, keeping a timestamped
`.fejdit-bak` copy unless `--no-backup` is given. Nothing but a regular file
is ever replaced.

`clean-netobj-corruption` and `fix-slot-collisions` rewrite only what changed. For a file pair that is
the `.db` alone, so its `--output` takes a `.db` path or a directory to write
`<world>.db` into, and refuses a `.fwl`. For a world directory it is only the
`.chunk` files whose objects changed, and `--output` names a directory to
hold a complete copy of the world.

`world rename`, `clean-netobj-corruption` and `fix-slot-collisions` also leave the save's
format alone. A world is read, edited and written back at its own version and
layout, so editing it never changes which builds can open it
(`Version.IsWorldVersionCompatible` refuses anything newer than the build's
own). `--upgrade` opts into what the game does on its next save: a `.fwl` +
`.db` pair becomes the 1.0 world directory, objects migrated and dealt into
chunks, named after the world and written beside the pair when in place,
which retires the pair to `.fejdit-bak` files.

`character rename` always upgrades. An old `.fch` needs a real migration, the
legacy counters into the stat array and since 1.0 the stat array into the
first of ten difficulty tiers, and there is no version-preserving path for it
yet.

## Repairs

Three commands fix a game bug rather than editing anything you chose:

- `clean-netobj-corruption` removes properties and connections that do not
  belong on the object carrying them, left by a bug in builds before 0.218.21
  that merged one object's stored data into another. `--dry-run` reports
  without writing; `--detailed` breaks the count down by prefab and key.
- `fix-armor-stands` restores the armor-stand item data that game 1.0.0
  through 1.0.11 drops when it converts an older world, and converts the slots
  past the sixth that no build has ever converted. It takes the world as it
  was before the conversion and the converted one. A world converted with
  `--upgrade` here never needs it.
- `fix-slot-collisions` moves container items that share a grid slot, or sit
  outside the container's grid, to free slots. Two items in one slot make
  game 1.0 fail to load an old world it is upgrading; outside the grid, the
  game silently drops the item on every load.

## Cheat markers

`world decheat` and `character decheat` remove the markers the game uses to
tell that something was cheated: the `cheated` key on objects, the cheated
bit on stored items, and a character's used-cheats flag. By default they
remove all of them; `--stale-only` removes only the ones game 1.0.20 already
ignores, which changes nothing in-game. See [docs/decheat.md](docs/decheat.md)
for what counts as stale and what the game puts back.

## Portals

`world portals` lists portals by tag, with `x, z` coordinates and `↔`
between the pairs the game connects. Three or more unconnected portals on one
tag pair at random on load. Saved connections the game will drop because
their ends' tags no longer match are listed after the table.

## Building

```
cargo build --release
```

Requires Rust 1.88 or newer. The result is a single static binary in
`target/release/fejdit`.

## Documentation

- [The two world layouts](docs/world-formats.md): the `.fwl` + `.db` pair, the
  1.0 world directory and its chunk files, and the migrations between them.
- [clean-netobj-corruption](docs/clean-netobj-corruption.md): the game bug, the
  two rule sets, and the name tables the command judges keys against.
- [fix-armor-stands](docs/fix-armor-stands.md): both conversion gaps and how
  the command matches stands and slots.
- [fix-slot-collisions](docs/fix-slot-collisions.md): the crash, the dropped
  items, and where moved items go.
- [Internals](docs/internals.md): how the source is arranged.
