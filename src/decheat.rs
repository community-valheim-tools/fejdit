//! Removing the game's cheat markers from a save.
//!
//! The game tracks cheating in three places this tool can reach:
//!
//! - **The `cheated` key** on a world object (a piece placed with cheats, a
//!   spawned creature, a chest filled by one). Up to game 1.0.17 it was a
//!   bool; from 1.0.20 it is a revision and only the value
//!   [`CHEAT_REVISION_VALUE`] counts (`CheatUtils.IsCheated`), so every older
//!   `1` is dead weight that reads as "not cheated". `cheatedQueued` on
//!   smelters, fermenters and cooking stations is still a plain bool.
//! - **The cheated bit of an item** in a stored inventory (`items`),
//!   a loose item (`itemData`) or an armor stand slot (`<n>_itemData`). Only
//!   item version 110 and later honours the bit (`ItemDrop.ItemData.Load`);
//!   older blobs still carry it but load as clean.
//! - **`m_usedCheats`** in a character profile, which marks the whole
//!   character.
//!
//! Each marker is classed *stale* when the running game ignores it and *live*
//! when it takes effect. [`Options::stale_only`] clears only the stale ones: a
//! hygiene pass that changes nothing in-game. Without it every marker goes.
//!
//! Not undone here: the game sets an item's flag again on load when its
//! damage totals above 10000 (`ItemDrop.EnsureValid`, `HasCheatedProperties`),
//! so such items come back marked whatever the file says; and a world's
//! starting global keys may name cheat modifiers (`.fwl`), which this does not
//! touch.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use binrw::BinRead;
use binrw::io::Cursor;
use serde::Serialize;

use crate::format::fch::{CharacterFile, PlayerDataHead};
use crate::format::inventory::{CompactItem, Inventory, Item, SingleItem};
use crate::format::primitives::{Bool, ByteArray, CsString};
use crate::format::versions::{inventory, world};
use crate::format::world::WorldData;
use crate::format::zdo::Zdo;
use crate::hash::stable_hash;
use crate::names::NameTable;

/// Armor stand slots (`<n>_itemData`); the same bound as the migration's.
const STAND_SLOTS: i32 = 14;

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// Clear only the markers the 1.0.20 game ignores.
    pub stale_only: bool,
}

/// How many markers were found, and how many of those the current game would
/// act on.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Counts {
    /// Object keys: `cheated` not holding the revision, or `cheatedQueued`
    /// unset.
    pub stale_keys: usize,
    /// Object keys the game acts on.
    pub live_keys: usize,
    /// Item bits in blobs older than item version 110.
    pub stale_items: usize,
    /// Item bits in version 110 blobs.
    pub live_items: usize,
}

impl Counts {
    pub fn total(&self) -> usize {
        self.stale_keys + self.live_keys + self.stale_items + self.live_items
    }

    fn add(&mut self, other: Counts) {
        self.stale_keys += other.stale_keys;
        self.live_keys += other.live_keys;
        self.stale_items += other.stale_items;
        self.live_items += other.live_items;
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct WorldReport {
    pub objects_scanned: usize,
    pub objects_changed: usize,
    /// Markers found.
    pub found: Counts,
    /// Markers actually cleared, which is all of them unless `stale_only`.
    pub cleared: Counts,
    /// Inventories or items this tool could not decode, left untouched.
    pub undecodable: usize,
    /// Cleared markers per prefab, when asked for.
    pub by_prefab: BTreeMap<String, usize>,
}

/// Clear the markers on every object `include` accepts (by prefab hash).
pub fn decheat_world(
    world: &mut WorldData,
    names: &NameTable,
    opts: Options,
    include: &dyn Fn(i32) -> bool,
    detailed: bool,
) -> WorldReport {
    let mut report = WorldReport::default();
    for zdo in world.zdos_mut() {
        if !include(zdo.prefab) {
            continue;
        }
        report.objects_scanned += 1;
        let (found, cleared, undecodable) = decheat_zdo(zdo, opts);
        report.found.add(found);
        report.cleared.add(cleared);
        report.undecodable += undecodable;
        if cleared.total() > 0 {
            report.objects_changed += 1;
            if detailed {
                *report
                    .by_prefab
                    .entry(names.display(zdo.prefab))
                    .or_default() += cleared.total();
            }
        }
    }
    report
}

/// One object: (found, cleared, undecodable blobs).
fn decheat_zdo(zdo: &mut Zdo, opts: Options) -> (Counts, Counts, usize) {
    let mut found = Counts::default();
    let mut cleared = Counts::default();
    let mut undecodable = 0;

    // Keys. `cheated` is live only at the revision value; the queued flag is
    // a bool, so any non-zero value is live.
    let cheated = stable_hash("cheated");
    let queued = stable_hash("cheatedQueued");
    zdo.ints.entries.retain(|&(k, v)| {
        let live = if k == cheated {
            v == world::CHEAT_REVISION_VALUE
        } else if k == queued {
            v != 0
        } else {
            return true;
        };
        if live {
            found.live_keys += 1;
        } else {
            found.stale_keys += 1;
        }
        if live && opts.stale_only {
            return true;
        }
        if live {
            cleared.live_keys += 1;
        } else {
            cleared.stale_keys += 1;
        }
        false
    });

    // Item blobs.
    let items = stable_hash("items");
    let mut single_keys = vec![stable_hash("itemData")];
    single_keys.extend((0..STAND_SLOTS).map(|i| stable_hash(&format!("{i}_itemData"))));

    let mut text_inventory = None;
    if let Some((_, text)) = zdo.strings.entries.iter().find(|(k, _)| *k == items) {
        if !text.as_str().is_empty() {
            text_inventory = Some(text.as_str().to_owned());
        }
    }
    if let Some(text) = text_inventory {
        match Inventory::from_base64(&text) {
            Ok(mut inv) => {
                let (f, c) = clear_inventory(&mut inv, opts);
                found.add(f);
                if c.total() > 0 {
                    cleared.add(c);
                    let encoded = inv.to_base64().expect("a decoded inventory re-encodes");
                    if let Some((_, v)) = zdo.strings.entries.iter_mut().find(|(k, _)| *k == items)
                    {
                        *v = CsString(encoded);
                    }
                }
            }
            Err(_) => undecodable += 1,
        }
    }
    for (key, data) in zdo.byte_arrays.entries.iter_mut() {
        if *key == items {
            match Inventory::parse(&data.data) {
                Ok(mut inv) => {
                    let (f, c) = clear_inventory(&mut inv, opts);
                    found.add(f);
                    if c.total() > 0 {
                        cleared.add(c);
                        *data = ByteArray {
                            data: inv.to_bytes().expect("a decoded inventory re-encodes"),
                        };
                    }
                }
                Err(_) => undecodable += 1,
            }
        } else if single_keys.contains(key) {
            match SingleItem::parse(&data.data) {
                Ok(mut single) => {
                    let honoured = inventory::honours_cheated(i32::from(single.version));
                    let (f, c) = clear_compact(&mut single.item, honoured, opts);
                    found.add(f);
                    if c.total() > 0 {
                        cleared.add(c);
                        *data = ByteArray {
                            data: single.to_bytes().expect("a decoded item re-encodes"),
                        };
                    }
                }
                Err(_) => undecodable += 1,
            }
        }
    }
    (found, cleared, undecodable)
}

/// Clear the bit on one compact record. `honoured` is whether the blob's item
/// version makes the game act on it.
fn clear_compact(item: &mut CompactItem, honoured: bool, opts: Options) -> (Counts, Counts) {
    let mut found = Counts::default();
    let mut cleared = Counts::default();
    let Some(flags) = item.cheated_flags.filter(|f| f & 1 != 0) else {
        return (found, cleared);
    };
    if honoured {
        found.live_items += 1;
        if !opts.stale_only {
            cleared.live_items += 1;
            item.cheated_flags = Some(flags & !1);
        }
    } else {
        found.stale_items += 1;
        cleared.stale_items += 1;
        item.cheated_flags = Some(flags & !1);
    }
    (found, cleared)
}

/// Clear every marked item of one inventory: (found, cleared).
pub fn clear_inventory(inv: &mut Inventory, opts: Options) -> (Counts, Counts) {
    let honoured = inventory::honours_cheated(inv.version);
    let mut found = Counts::default();
    let mut cleared = Counts::default();
    for item in &mut inv.items {
        match item {
            Item::Compact(c) => {
                let (f, c) = clear_compact(c, honoured, opts);
                found.add(f);
                cleared.add(c);
            }
            Item::Legacy(l) => {
                // Version 107 stored the flag and the game reads it past.
                if l.cheated.is_some_and(|b| b.0) {
                    found.stale_items += 1;
                    cleared.stale_items += 1;
                    l.cheated = Some(Bool(false));
                }
            }
        }
    }
    (found, cleared)
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct CharacterReport {
    /// Whether the profile's used-cheats flag was set.
    pub used_cheats: bool,
    /// Whether it was cleared.
    pub used_cheats_cleared: bool,
    pub inventory_items: usize,
    pub found: Counts,
    pub cleared: Counts,
}

impl CharacterReport {
    pub fn changed(&self) -> bool {
        self.used_cheats_cleared || self.cleared.total() > 0
    }
}

/// Clear the markers of a character: the profile flag and the cheated bits
/// of the carried inventory. Everything else in the player blob, including
/// what a newer game appended to it, is left byte for byte.
pub fn decheat_character(file: &mut CharacterFile, opts: Options) -> Result<CharacterReport> {
    let mut report = CharacterReport::default();

    if let Some(ext) = file.profile.extended.as_mut() {
        report.used_cheats = ext.used_cheats.0;
        // The profile flag is always acted on, so it is never "stale".
        if report.used_cheats && !opts.stale_only {
            ext.used_cheats = Bool(false);
            report.used_cheats_cleared = true;
        }
    }

    let Some(blob) = file.profile.player_data.as_mut() else {
        return Ok(report);
    };
    let head = PlayerDataHead::read_le(&mut Cursor::new(&blob.data))
        .context("parsing the in-world player data")?;
    let (start, end) = (head.inventory_start as usize, head.inventory_end as usize);
    if end > blob.data.len() || start > end {
        bail!("the player data's inventory span is out of range");
    }
    let mut inv = head.inventory;
    report.inventory_items = inv.items.len();
    let (found, cleared) = clear_inventory(&mut inv, opts);
    report.found = found;
    report.cleared = cleared;
    if cleared.total() > 0 {
        let encoded = inv.to_bytes()?;
        let mut data = Vec::with_capacity(blob.data.len() + encoded.len());
        data.extend_from_slice(&blob.data[..start]);
        data.extend_from_slice(&encoded);
        data.extend_from_slice(&blob.data[end..]);
        blob.data = data;
    }
    Ok(report)
}
