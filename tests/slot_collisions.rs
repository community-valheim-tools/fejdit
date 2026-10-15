//! `world fix-slot-collisions`: moving container items the game would trip
//! over (two in one slot) or drop (past the grid's width). A chest is staged
//! into the (git-ignored) `examples/IPv6Test` pair, as a base64 inventory in
//! the `.db` and as a compact one in a chunked copy; skips without it.

mod common;
use common::fejdit;

use std::path::{Path, PathBuf};

use fejdit::format::chunked::ChunkedDb;
use fejdit::format::db::WorldDb;
use fejdit::format::fwl::WorldMeta;
use fejdit::format::inventory::{Crafter, Inventory, Item, LegacyItem};
use fejdit::format::primitives::{Bool, CsString, StringStringMap, Vec2i, Vec3};
use fejdit::format::zdo::Zdo;
use fejdit::hash::stable_hash;

fn example_path(ext: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("examples/IPv6Test.{ext}"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fejdit-slots-{}-{tag}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A 5 x 2 `piece_chest_wood` holding wood at (0,0), stone saved onto the
/// same cell, and flint at (7,0), past the width.
fn chest() -> Zdo {
    let position = Vec3 {
        x: 3.5,
        y: 30.0,
        z: -8.25,
    };
    let item = |name: &str, x, y| {
        Item::Legacy(LegacyItem {
            name: CsString::from(name),
            stack: 10,
            durability: 100.0,
            grid_pos: Vec2i { x, y },
            equipped: Bool(false),
            quality: Some(1),
            variant: Some(0),
            crafter: Some(Crafter {
                id: 0,
                name: CsString::from(""),
            }),
            custom_data: Some(StringStringMap::default()),
            world_level: Some(0),
            picked_up: Some(Bool(false)),
            cheated: None,
        })
    };
    let inv = Inventory {
        version: 106,
        items: vec![item("Wood", 0, 0), item("Stone", 0, 0), item("Flint", 7, 0)],
    };
    let mut z = Zdo {
        persistent: true,
        sector: Some(position.zone()),
        position,
        prefab: stable_hash("piece_chest_wood"),
        ..Zdo::default()
    };
    z.strings.entries.push((
        stable_hash("items"),
        CsString::from(inv.to_base64().unwrap().as_str()),
    ));
    z
}

fn stage(dir: &Path) -> PathBuf {
    let mut db = WorldDb::parse(&std::fs::read(example_path("db")).unwrap()).unwrap();
    let meta = WorldMeta::parse(&std::fs::read(example_path("fwl")).unwrap()).unwrap();
    db.zdos.zdos.push(chest());
    std::fs::write(dir.join("Slots.db"), db.to_bytes().unwrap()).unwrap();
    std::fs::write(dir.join("Slots.fwl"), meta.to_file_bytes().unwrap()).unwrap();
    dir.join("Slots.fwl")
}

fn positions<'a>(zdos: impl Iterator<Item = &'a Zdo>) -> Vec<(String, (i32, i32))> {
    let z = zdos
        .filter(|z| z.prefab == stable_hash("piece_chest_wood"))
        .find(|z| z.position.x == 3.5)
        .unwrap();
    let items = stable_hash("items");
    let inv = match z.string(items) {
        Some(text) => Inventory::from_base64(text).unwrap(),
        None => Inventory::parse(z.bytes(items).unwrap()).unwrap(),
    };
    let names = fejdit::names::NameTable::builtin();
    inv.items
        .iter()
        .map(|i| (i.name(&names), i.grid_pos()))
        .collect()
}

fn expected() -> Vec<(String, (i32, i32))> {
    vec![
        ("Wood".into(), (0, 0)),
        ("Stone".into(), (1, 0)),
        ("Flint".into(), (2, 0)),
    ]
}

#[test]
fn moves_shared_and_outside_slots_in_a_legacy_world() {
    if !example_path("db").is_file() {
        return;
    }
    let dir = scratch("legacy");
    let fwl = stage(&dir);
    let db_path = dir.join("Slots.db");
    let before = std::fs::read(&db_path).unwrap();

    let (ok, stdout, stderr) = fejdit(&[
        "world".as_ref(),
        "fix-slot-collisions".as_ref(),
        fwl.as_os_str(),
        "--dry-run".as_ref(),
        "--detailed".as_ref(),
    ]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains("2 items moved in 1 container"), "{stdout}");
    assert!(stdout.contains("1  shared a slot"), "{stdout}");
    assert!(stdout.contains("1  sat outside"), "{stdout}");
    assert_eq!(
        std::fs::read(&db_path).unwrap(),
        before,
        "a dry run writes nothing"
    );

    let (ok, stdout, stderr) = fejdit(&[
        "world".as_ref(),
        "fix-slot-collisions".as_ref(),
        fwl.as_os_str(),
        "--in-place".as_ref(),
        "--no-backup".as_ref(),
    ]);
    assert!(ok, "{stderr}");
    assert!(stdout.contains("left at version"), "{stdout}");
    let db = WorldDb::parse(&std::fs::read(&db_path).unwrap()).unwrap();
    assert_eq!(positions(db.zdos.zdos.iter()), expected());

    let (ok, stdout, _) = fejdit(&[
        "world".as_ref(),
        "fix-slot-collisions".as_ref(),
        fwl.as_os_str(),
        "--in-place".as_ref(),
    ]);
    assert!(ok);
    assert!(stdout.contains("nothing to move"), "{stdout}");
}

#[test]
fn moves_shared_and_outside_slots_in_a_chunked_world() {
    if !example_path("db").is_file() {
        return;
    }
    let dir = scratch("chunked");
    let fwl = stage(&dir);
    let out = dir.join("out");
    let (ok, _, stderr) = fejdit(&[
        "world".as_ref(),
        "fix-slot-collisions".as_ref(),
        fwl.as_os_str(),
        "--upgrade".as_ref(),
        "--output".as_ref(),
        out.as_os_str(),
    ]);
    assert!(ok, "{stderr}");
    let world = ChunkedDb::read_dir(&out, 1).unwrap();
    assert_eq!(positions(world.zdos()), expected());
}
