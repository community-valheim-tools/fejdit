# fix-slot-collisions

Every item in a container's inventory is saved with its grid cell, and
loading puts each one back in its cell. The game never saves two items in
one cell itself, but mods and editors that write positions can, and so can
anything that copies an inventory from a larger grid into a smaller one.
The game copes badly with both results.

**Two items in one cell.** When game 1.0 loads a world saved by 0.221 or
earlier, `ZDOMan.ConvertContainers` loads every container's inventory into a
temporary `Inventory` to convert it. Items there are built by `AddTempItem`,
which never sets the item's shared data (`m_shared`). When a second item
lands on an occupied cell, `Inventory.AddItem` asks the first one
`IsSameType`, which reads `m_shared.m_name` and throws:

```
System.NullReferenceException: Object reference not set to an instance of an object
  at ItemDrop+ItemData.IsSameType (ItemDrop+ItemData other)
  at Inventory.AddItem (ItemDrop+ItemData item, ...)
  at Inventory.AddTempItem (...)
  ...
  at Inventory.LoadOld (ZPackage pkg, Version+Item version)
  at Inventory.Load (ZPackage pkg)
  at ZDOMan.ConvertContainers (...)
```

The load stops, saving is disabled, and the world cannot be upgraded at all.
A single item in the wrong place in a single chest is enough. In a world that
loads, the same collision costs an item instead: a normal load asks
`IsSameType` of a real item, gets "no" for anything different, and drops the
newcomer.

**An item outside the grid.** A normal load also drops any item past the
container's width, or at a negative position. `Inventory.AddItem` lets a row
past the bottom through when loading (and `Container.UpdateRows` grows the
grid to show it), but never a column past the right edge. This does not block
an upgrade, because the temporary inventory has no bounds, but the item is
gone the first time the container loads. A container's grid is not always
its prefab's: see below.

## What the command does

It keeps the first item in each cell in saved order, which is the order the
game loads them, so whatever the game shows in a cell today stays there. Every
later item in that cell, and every item outside the grid, moves to the first
free cell, scanning row by row from the top. Nothing is merged and nothing is
removed. Inventories keep their own version and encoding: a base64 string in
a `.db` stays one, and a compact byte array in a 1.0 world stays one.

Grid sizes come from `data/container_sizes.txt`, which `tools/gen_tables.py`
reads from each prefab's `Container` component, unless the object overrides
its own. `ZNetView.LoadFields` copies `Container.m_width` and
`Container.m_height` from the object's data onto the component before the
inventory is built, when the object also carries `HasFields` and
`HasFieldsContainer`. Vanilla writes those only through the `spawn` console
command, but mods use them to resize single containers: one world had nearly
every cargo crate sized to its contents, 1 x 1 for a single item, and the game
showed them that way. A crate given width 1 with a second item at column 1
loses that item on load, and a crate given width 3 legitimately holds items
at column 2. When a container is full,
moved items go into a new row below the last one. Game 1.0 loads and shows
those rows, but 0.221 and earlier drop them, and the report counts them. A
container this tool has no size for, from a mod or from a location prefab
with several containers, is judged for shared cells only, and its moved items
go down the first column, which every grid has.

`--dry-run` reports without writing, and `--detailed` lists every moved item
with its container's position. Without `--upgrade`, the world keeps its
version and layout, so the game can do its own conversion once the
collisions are gone. With `--upgrade`, the conversion is done here as well.
