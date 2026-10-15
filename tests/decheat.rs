//! `world decheat` and `char decheat`: clearing the game's cheat markers.
//! The world is staged into the (git-ignored) `examples/IPv6Test` pair with
//! hand-built objects, since no sample save carries a `cheated` key; skips
//! without it. The character test uses `examples/jtatest-steam.fch`, whose
//! inventory holds items flagged in item version 109 blobs.

mod common;
use common::fejdit;

use std::path::{Path, PathBuf};

use fejdit::decheat::{Options, clear_inventory};
use fejdit::format::db::WorldDb;
use fejdit::format::fch::CharacterFile;
use fejdit::format::fwl::WorldMeta;
use fejdit::format::inventory::{CompactItem, Inventory, Item, SingleItem};
use fejdit::format::primitives::{ByteArray, Vec3};
use fejdit::format::zdo::Zdo;
use fejdit::hash::stable_hash;

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join(name)
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fejdit-decheat-{}-{tag}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn marked_item(prefab: &str) -> CompactItem {
    CompactItem {
        durability_hundredths: 100,
        prefab_hash: Some(stable_hash(prefab)),
        cheated_flags: Some(1),
        ..CompactItem::default()
    }
}

fn object(prefab: &str, x: f32) -> Zdo {
    let position = Vec3 { x, y: 30.0, z: 0.5 };
    Zdo {
        persistent: true,
        sector: Some(position.zone()),
        position,
        prefab: stable_hash(prefab),
        ..Zdo::default()
    }
}

fn int(z: &mut Zdo, key: &str, v: i32) {
    z.ints.entries.push((stable_hash(key), v));
}

fn bytes(z: &mut Zdo, key: &str, data: Vec<u8>) {
    z.byte_arrays
        .entries
        .push((stable_hash(key), ByteArray { data }));
}

/// x = 1: a piece with a stale bool; 2: a piece with the live revision;
/// 3: a smelter queued by a cheated item; 4: a chest of a v109 and a v110
/// inventory; 5: a dropped item, v109 blob; 6: the same at v110.
fn staged_objects() -> Vec<Zdo> {
    let mut stale = object("wood_floor", 1.0);
    int(&mut stale, "cheated", 1);
    let mut live = object("wood_floor", 2.0);
    int(&mut live, "cheated", 2);
    let mut smelter = object("smelter", 3.0);
    int(&mut smelter, "cheatedQueued", 1);
    let chest = |x, version| {
        let mut z = object("piece_chest_wood", x);
        let inv = Inventory {
            version,
            items: vec![Item::Compact(marked_item("Wood"))],
        };
        bytes(&mut z, "items", inv.to_bytes().unwrap());
        z
    };
    let drop = |x, version: u8| {
        let mut z = object("Wood", x);
        let single = SingleItem {
            version,
            item: marked_item("Wood"),
        };
        bytes(&mut z, "itemData", single.to_bytes().unwrap());
        z
    };
    vec![
        stale,
        live,
        smelter,
        chest(4.0, 109),
        drop(5.0, 109),
        chest(7.0, 110),
        drop(6.0, 110),
    ]
}

fn stage(dir: &Path) -> PathBuf {
    let mut db = WorldDb::parse(&std::fs::read(example("IPv6Test.db")).unwrap()).unwrap();
    let meta = WorldMeta::parse(&std::fs::read(example("IPv6Test.fwl")).unwrap()).unwrap();
    db.zdos.zdos.extend(staged_objects());
    std::fs::write(dir.join("Marks.db"), db.to_bytes().unwrap()).unwrap();
    std::fs::write(dir.join("Marks.fwl"), meta.to_file_bytes().unwrap()).unwrap();
    dir.join("Marks.fwl")
}

fn staged(db: &WorldDb) -> Vec<&Zdo> {
    db.zdos
        .zdos
        .iter()
        .filter(|z| (z.position.z - 0.5).abs() < 1e-6 && z.position.y == 30.0)
        .collect()
}

fn flag_of_blob(z: &Zdo) -> Option<u8> {
    if let Some(b) = z.bytes(stable_hash("items")) {
        match &Inventory::parse(b).unwrap().items[0] {
            Item::Compact(c) => c.cheated_flags,
            Item::Legacy(_) => unreachable!(),
        }
    } else {
        SingleItem::parse(z.bytes(stable_hash("itemData")).unwrap())
            .unwrap()
            .item
            .cheated_flags
    }
}

fn run(args: &[&str], path: &Path) -> (bool, String, String) {
    let mut all: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
    all.push(path.as_os_str().to_owned());
    fejdit(&all)
}

#[test]
fn world_decheat_clears_everything_by_default() {
    if !example("IPv6Test.db").is_file() {
        return;
    }
    let dir = scratch("all");
    let fwl = stage(&dir);
    let db_path = dir.join("Marks.db");
    let before = std::fs::read(&db_path).unwrap();

    let (ok, stdout, stderr) = run(&["world", "decheat", "--dry-run"], &fwl);
    assert!(ok, "{stderr}");
    assert!(
        stdout.contains("7 markers cleared on 7 objects"),
        "{stdout}"
    );
    assert_eq!(
        std::fs::read(&db_path).unwrap(),
        before,
        "a dry run writes nothing"
    );
    // Live: the revision and the queued flag, the v110 chest and item. Stale:
    // the bool and the two v109 blobs.
    for line in [
        "2  `cheated` / `cheatedQueued` keys the game acts on",
        "1  `cheated` keys left by earlier builds",
        "2  item flags in version 110",
        "2  item flags in older blobs",
    ] {
        assert!(stdout.contains(line), "{line}\n{stdout}");
    }

    let (ok, _, stderr) = run(&["world", "decheat", "--in-place", "--no-backup"], &fwl);
    assert!(ok, "{stderr}");
    let db = WorldDb::parse(&std::fs::read(&db_path).unwrap()).unwrap();
    for z in staged(&db) {
        assert_eq!(z.int(stable_hash("cheated")), None);
        assert_eq!(z.int(stable_hash("cheatedQueued")), None);
        if z.bytes(stable_hash("items")).is_some() || z.bytes(stable_hash("itemData")).is_some() {
            assert_eq!(flag_of_blob(z), Some(0));
        }
    }

    let (ok, stdout, _) = run(&["world", "decheat", "--in-place"], &fwl);
    assert!(ok);
    assert!(stdout.contains("no markers to clear"), "{stdout}");
}

#[test]
fn world_decheat_stale_only_leaves_what_the_game_acts_on() {
    if !example("IPv6Test.db").is_file() {
        return;
    }
    let dir = scratch("stale");
    let fwl = stage(&dir);
    let (ok, stdout, stderr) = run(
        &[
            "world",
            "decheat",
            "--stale-only",
            "--in-place",
            "--no-backup",
        ],
        &fwl,
    );
    assert!(ok, "{stderr}");
    assert!(stdout.contains("live markers left in place"), "{stdout}");

    let db = WorldDb::parse(&std::fs::read(dir.join("Marks.db")).unwrap()).unwrap();
    let by_x = |x: f32| staged(&db).into_iter().find(|z| z.position.x == x).unwrap();
    assert_eq!(
        by_x(1.0).int(stable_hash("cheated")),
        None,
        "bool 1 is stale"
    );
    assert_eq!(
        by_x(2.0).int(stable_hash("cheated")),
        Some(2),
        "the revision is live"
    );
    assert_eq!(by_x(3.0).int(stable_hash("cheatedQueued")), Some(1));
    assert_eq!(
        flag_of_blob(by_x(4.0)),
        Some(0),
        "a v109 blob's bit is ignored"
    );
    assert_eq!(flag_of_blob(by_x(5.0)), Some(0));
    assert_eq!(
        flag_of_blob(by_x(7.0)),
        Some(1),
        "a v110 blob's bit is live"
    );
    assert_eq!(flag_of_blob(by_x(6.0)), Some(1));
}

#[test]
fn world_decheat_can_be_limited_to_a_prefab() {
    if !example("IPv6Test.db").is_file() {
        return;
    }
    let dir = scratch("prefab");
    let fwl = stage(&dir);
    let (ok, _, stderr) = run(
        &[
            "world",
            "decheat",
            "--prefab",
            "smelter",
            "--in-place",
            "--no-backup",
        ],
        &fwl,
    );
    assert!(ok, "{stderr}");
    let db = WorldDb::parse(&std::fs::read(dir.join("Marks.db")).unwrap()).unwrap();
    let by_x = |x: f32| staged(&db).into_iter().find(|z| z.position.x == x).unwrap();
    assert_eq!(by_x(3.0).int(stable_hash("cheatedQueued")), None);
    assert_eq!(by_x(1.0).int(stable_hash("cheated")), Some(1));
    assert_eq!(by_x(2.0).int(stable_hash("cheated")), Some(2));
}

#[test]
fn clear_inventory_follows_the_item_version() {
    let inv = |version| Inventory {
        version,
        items: vec![Item::Compact(marked_item("Wood"))],
    };
    for (version, stale) in [(109, true), (110, false)] {
        let mut a = inv(version);
        let (found, cleared) = clear_inventory(&mut a, Options { stale_only: true });
        assert_eq!(found.stale_items, usize::from(stale));
        assert_eq!(found.live_items, usize::from(!stale));
        assert_eq!(cleared.total(), usize::from(stale));
        let mut b = inv(version);
        let (_, cleared) = clear_inventory(&mut b, Options::default());
        assert_eq!(cleared.total(), 1);
        assert_eq!(clear_inventory(&mut b, Options::default()).0.total(), 0);
    }
}

#[test]
fn char_decheat_clears_flags_and_leaves_the_rest_of_the_blob() {
    let src = example("jtatest-steam.fch");
    if !src.is_file() {
        return;
    }
    let dir = scratch("char");
    let out = dir.join("clean.fch");
    let (ok, stdout, stderr) = run(
        &["char", "decheat", "--output", out.to_str().unwrap()],
        &src,
    );
    assert!(ok, "{stderr}");
    assert!(stdout.contains("used cheats yes (cleared)"), "{stdout}");

    let before = CharacterFile::parse(&std::fs::read(&src).unwrap()).unwrap();
    let after = CharacterFile::parse(&std::fs::read(&out).unwrap()).unwrap();
    assert!(after.hash_ok);
    assert_eq!(after.profile.version, before.profile.version, "no upgrade");
    assert!(!after.profile.extended.as_ref().unwrap().used_cheats.0);

    let (a, b) = (
        &before.profile.player_data.as_ref().unwrap().data,
        &after.profile.player_data.as_ref().unwrap().data,
    );
    assert_eq!(a.len(), b.len(), "clearing a bit keeps the record size");
    let differing = a.iter().zip(b).filter(|(x, y)| x != y).count();
    assert!(
        differing > 0 && differing <= 27,
        "only flag bytes change: {differing}"
    );
    assert!(
        a.iter()
            .zip(b)
            .filter(|(x, y)| x != y)
            .all(|(x, y)| x & !1 == y & !1)
    );

    let (ok, stdout, _) = run(&["char", "decheat", "--dry-run"], &out);
    assert!(ok);
    assert!(stdout.contains("0 of"), "{stdout}");
    // The profile flag stays under --stale-only; the stale items go.
    let out2 = dir.join("stale.fch");
    let (ok, stdout, _) = run(
        &[
            "char",
            "decheat",
            "--stale-only",
            "--output",
            out2.to_str().unwrap(),
        ],
        &src,
    );
    assert!(ok);
    assert!(stdout.contains("used cheats yes\n"), "{stdout}");
    let c = CharacterFile::parse(&std::fs::read(&out2).unwrap()).unwrap();
    assert!(c.profile.extended.unwrap().used_cheats.0);
}
