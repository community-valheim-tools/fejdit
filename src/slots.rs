//! Container items the game cannot put back where they were saved.
//!
//! An inventory stores each item's grid cell, and loading puts every item
//! back in its cell. Nothing stops a save from holding two items in the same
//! cell (a mod writing positions, or anything else that edits an inventory
//! without the game's free-slot search), and the game handles that badly in
//! two places:
//!
//! - Converting a pre-1.0 world (`ZDOMan.ConvertContainers`) loads each
//!   container into a temporary `Inventory`, whose `AddTempItem` builds the
//!   item without its shared data. When a second item lands on an occupied
//!   cell, `Inventory.AddItem` asks the first one `IsSameType`, which reads
//!   `m_shared.m_name` and throws. The load aborts and the world cannot be
//!   upgraded at all.
//! - Loading a container normally (any build) asks the same question of a
//!   real item, gets "no" for a different item, and drops the newcomer.
//!
//! An item past the container's width is dropped on every normal load too:
//! `Inventory.AddItem` lets a row past the height through (and
//! `Container.UpdateRows` grows the grid to show it) but never a column past
//! the width. The conversion's temporary inventory has no bounds, so this
//! one does not block an upgrade; it just loses the item afterwards.
//!
//! [`fix_slots`] keeps the first item in each cell, in saved order (the order
//! the game loads them, so whatever the game shows there today stays put), and
//! moves every later one, and every item outside the grid, to the first free
//! cell, row by row. Nothing is merged, so no stack size is needed and no item
//! is lost. Grid widths come from `container_sizes.txt`, overridden per
//! object by `ZNetView` fields (see [`grid_size`]); for a container this tool
//! has no size for, moved items go down the first column, which every grid
//! has.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::Serialize;

use crate::format::inventory::Inventory;
use crate::format::primitives::{ByteArray, CsString};
use crate::format::world::WorldData;
use crate::format::zdo::Zdo;
use crate::hash::stable_hash;
use crate::names::NameTable;

const CONTAINER_SIZES: &str = include_str!("../data/container_sizes.txt");

/// prefab hash -> (width, height) of its container grid.
fn container_sizes() -> &'static HashMap<i32, (i32, i32)> {
    static SIZES: OnceLock<HashMap<i32, (i32, i32)>> = OnceLock::new();
    SIZES.get_or_init(|| {
        CONTAINER_SIZES
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .filter_map(|l| {
                let mut f = l.split('\t');
                let (name, w, h) = (f.next()?, f.next()?, f.next()?);
                Some((stable_hash(name), (w.parse().ok()?, h.parse().ok()?)))
            })
            .collect()
    })
}

/// The grid size of a container prefab, when the game's assets give one.
pub fn container_size(prefab: i32) -> Option<(i32, i32)> {
    container_sizes().get(&prefab).copied()
}

/// The grid size one container object is built with. `ZNetView.LoadFields`
/// overwrites a component's public fields from the object's own ZDO when it
/// carries `HasFields` and `HasFields<Class>`, before `Container.Awake` builds
/// the inventory, so `Container.m_width` / `Container.m_height` there beat
/// the prefab. Vanilla writes them only through the `spawn` console command,
/// but mods use the mechanism to resize individual containers (a crate sized
/// to its contents: 1 x 1 for a single item).
pub fn grid_size(zdo: &Zdo) -> Option<(i32, i32)> {
    let base = container_size(zdo.prefab);
    let flag = |name: &str| zdo.int(stable_hash(name)).is_some_and(|v| v != 0);
    if !(flag("HasFields") && flag("HasFieldsContainer")) {
        return base;
    }
    let width = zdo.int(stable_hash("Container.m_width"));
    let height = zdo.int(stable_hash("Container.m_height"));
    match (base, width) {
        (Some((w, h)), _) => Some((width.unwrap_or(w), height.unwrap_or(h))),
        // No prefab size, but the object names its width. A height it does
        // not name stays unknown, so nothing is reported as past it.
        (None, Some(w)) => Some((w, height.unwrap_or(i32::MAX))),
        (None, None) => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Another item, earlier in the save, holds the cell.
    Collision,
    /// The cell is left of or above the grid, or past its width.
    OutsideGrid,
}

impl Reason {
    pub fn label(self) -> &'static str {
        match self {
            Reason::Collision => "slot already taken",
            Reason::OutsideGrid => "outside the grid",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Move {
    pub container: String,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub item: String,
    pub stack: i32,
    pub from: (i32, i32),
    pub to: (i32, i32),
    pub reason: Reason,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub containers_scanned: usize,
    pub containers_fixed: usize,
    pub collisions: usize,
    pub outside_grid: usize,
    /// Moved items that had to go below the container's last row because
    /// the grid was full. Game 1.0 loads and shows those rows; 0.221 and
    /// earlier drop them.
    pub past_height: usize,
    /// Fixed containers whose prefab has no known grid size, so their
    /// items went down the first column and only collisions were judged.
    pub unknown_size: usize,
    /// Moved items that could not be placed (a compact record holds each
    /// coordinate in a byte) and were left where they were.
    pub unplaced: usize,
    /// Inventories this tool could not decode, left untouched.
    pub undecodable: usize,
    /// One entry per moved item, when asked for.
    pub moves: Vec<Move>,
}

/// An item that cannot stay: its index, why, and the cell it goes to (`None`
/// when there is none).
type Relocation = (usize, Reason, Option<(i32, i32)>);

/// Where each item that cannot stay goes.
fn plan(inv: &Inventory, size: Option<(i32, i32)>) -> Vec<Relocation> {
    let mut taken = HashSet::new();
    let mut movers = Vec::new();
    for (i, item) in inv.items.iter().enumerate() {
        // The game skips an item with no prefab without placing it.
        if item.prefab_hash().is_none() {
            continue;
        }
        let (x, y) = item.grid_pos();
        if x < 0 || y < 0 || size.is_some_and(|(w, _)| x >= w) {
            movers.push((i, Reason::OutsideGrid));
        } else if !taken.insert((x, y)) {
            movers.push((i, Reason::Collision));
        }
    }
    let width = size.map_or(1, |(w, _)| w.max(1));
    movers
        .into_iter()
        .map(|(i, reason)| {
            // Row by row from the top; past the last row if the grid is full.
            // Bounded: there are fewer taken cells than items.
            let cell = (0..=u8::MAX as i32)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .find(|c| !taken.contains(c));
            if let Some(c) = cell {
                taken.insert(c);
            }
            (i, reason, cell)
        })
        .collect()
}

/// Move every container item the game would trip over or drop to a free
/// cell, in place. Inventories keep their own version and encoding.
pub fn fix_slots(world: &mut WorldData, names: &NameTable, detailed: bool) -> Report {
    let key = stable_hash("items");
    let mut report = Report::default();
    for zdo in world.zdos_mut() {
        let (as_string, decoded) = if let Some(text) = zdo.string(key) {
            if text.is_empty() {
                continue;
            }
            (true, Inventory::from_base64(text))
        } else if let Some(bytes) = zdo.bytes(key) {
            (false, Inventory::parse(bytes))
        } else {
            continue;
        };
        report.containers_scanned += 1;
        let Ok(mut inv) = decoded else {
            report.undecodable += 1;
            continue;
        };
        let size = grid_size(zdo);
        let moves = plan(&inv, size);
        let mut changed = false;
        for (i, reason, cell) in moves {
            let item = &mut inv.items[i];
            let from = item.grid_pos();
            let Some((x, y)) = cell.filter(|&(x, y)| item.set_grid_pos(x, y)) else {
                report.unplaced += 1;
                continue;
            };
            changed = true;
            match reason {
                Reason::Collision => report.collisions += 1,
                Reason::OutsideGrid => report.outside_grid += 1,
            }
            if size.is_some_and(|(_, h)| y >= h) {
                report.past_height += 1;
            }
            if detailed {
                report.moves.push(Move {
                    container: names.display(zdo.prefab),
                    x: zdo.position.x,
                    y: zdo.position.y,
                    z: zdo.position.z,
                    item: item.name(names),
                    stack: item.stack(),
                    from,
                    to: (x, y),
                    reason,
                });
            }
        }
        if !changed {
            continue;
        }
        report.containers_fixed += 1;
        if size.is_none() {
            report.unknown_size += 1;
        }
        store(zdo, key, &inv, as_string);
    }
    report
}

fn store(zdo: &mut Zdo, key: i32, inv: &Inventory, as_string: bool) {
    // Re-encoding a decoded inventory cannot fail: every item matches the
    // inventory's own version because that is how it was read.
    if as_string {
        let text = inv.to_base64().expect("a decoded inventory re-encodes");
        if let Some((_, v)) = zdo.strings.entries.iter_mut().find(|(k, _)| *k == key) {
            *v = CsString(text);
        }
    } else if let Some((_, v)) = zdo.byte_arrays.entries.iter_mut().find(|(k, _)| *k == key) {
        *v = ByteArray {
            data: inv.to_bytes().expect("a decoded inventory re-encodes"),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::inventory::{Item, LegacyItem};
    use crate::format::primitives::Vec2i;

    fn legacy(name: &str, x: i32, y: i32) -> Item {
        Item::Legacy(LegacyItem {
            name: CsString::from(name),
            stack: 1,
            grid_pos: Vec2i { x, y },
            ..LegacyItem::default()
        })
    }

    fn inv(items: Vec<Item>) -> Inventory {
        Inventory {
            version: 106,
            items,
        }
    }

    #[test]
    fn first_in_save_order_keeps_the_cell() {
        // The CargoCrate from examples/ModsBlockingUpgrade: 2 x 2, with a
        // Dandelion saved onto the hide's cell and the meat past the width.
        let i = inv(vec![
            legacy("BjornHide", 0, 0),
            legacy("BjornPaw", 1, 0),
            legacy("BjornMeat", 2, 0),
            legacy("Resin", 0, 1),
            legacy("Pukeberries", 1, 1),
            legacy("Dandelion", 0, 0),
        ]);
        let moves = plan(&i, Some((2, 2)));
        assert_eq!(
            moves,
            vec![
                (2, Reason::OutsideGrid, Some((0, 2))),
                (5, Reason::Collision, Some((1, 2))),
            ]
        );
    }

    #[test]
    fn free_cells_inside_the_grid_come_first() {
        let i = inv(vec![legacy("Wood", 0, 0), legacy("Stone", 0, 0)]);
        assert_eq!(
            plan(&i, Some((5, 2))),
            vec![(1, Reason::Collision, Some((1, 0)))]
        );
    }

    #[test]
    fn unknown_size_judges_only_collisions_and_uses_the_first_column() {
        let i = inv(vec![
            legacy("Wood", 0, 0),
            legacy("Stone", 9, 0),
            legacy("Flint", 0, 0),
        ]);
        assert_eq!(plan(&i, None), vec![(2, Reason::Collision, Some((0, 1)))]);
    }

    #[test]
    fn items_without_a_prefab_take_no_cell() {
        let i = inv(vec![legacy("", 0, 0), legacy("Wood", 0, 0)]);
        assert!(plan(&i, Some((2, 2))).is_empty());
    }

    #[test]
    fn per_object_fields_override_the_prefab_size() {
        let mut z = Zdo {
            prefab: stable_hash("CargoCrate"),
            ..Zdo::default()
        };
        z.ints.entries.push((stable_hash("Container.m_width"), 3));
        assert_eq!(grid_size(&z), Some((2, 2)), "ignored without the flags");
        z.ints.entries.push((stable_hash("HasFields"), 1));
        z.ints.entries.push((stable_hash("HasFieldsContainer"), 1));
        assert_eq!(grid_size(&z), Some((3, 2)));
        z.ints.entries.push((stable_hash("Container.m_height"), 1));
        assert_eq!(grid_size(&z), Some((3, 1)));
    }

    #[test]
    fn sizes_table_loads() {
        assert_eq!(container_size(stable_hash("CargoCrate")), Some((2, 2)));
        assert_eq!(
            container_size(stable_hash("piece_chest_wood")),
            Some((5, 2))
        );
    }
}
