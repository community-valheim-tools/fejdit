//! `world portals`: the text report, on synthetic portals and, when the
//! samples are checked out, on a real world.

mod common;

use fejdit::commands::world::portals_text;
use fejdit::format::primitives::{CsString, Vec3};
use fejdit::format::zdo::{Connection, Zdo};
use fejdit::hash::stable_hash;
use fejdit::names::NameTable;
use fejdit::portals::report;

fn portal(prefab: &str, x: f32, z: f32, tag: Option<&str>, conn: Option<(u8, i32)>) -> Zdo {
    let mut o = Zdo {
        persistent: true,
        position: Vec3 { x, y: 30.0, z },
        prefab: stable_hash(prefab),
        connection: conn.map(|(kind, hash)| Connection { kind, hash }),
        ..Zdo::default()
    };
    if let Some(t) = tag {
        o.strings
            .entries
            .push((stable_hash("tag"), CsString::from(t)));
    }
    o
}

#[test]
fn rows_show_pairs_leftovers_and_dropped_links() {
    let zdos = [
        // "Home": a saved wood-stone pair plus a third portal left over.
        portal("portal_wood", 10.0, 20.0, Some("Home"), Some((1, 5))),
        portal("portal_stone", 300.0, -40.0, Some("Home"), Some((0x11, 5))),
        portal("portal_wood", 7.0, 8.0, Some("Home"), None),
        // "Mine": three unconnected, so the game picks at random.
        portal("portal_wood", 1.0, 1.0, Some("Mine"), None),
        portal("portal_wood", 2.0, 2.0, Some("Mine"), None),
        portal("portal_wood", 3.0, 3.0, Some("Mine"), None),
        // A saved link whose ends were retagged apart.
        portal("portal_wood", 50.0, 50.0, Some("a"), Some((1, 9))),
        portal("portal_wood", 60.0, 60.0, Some("b"), Some((0x11, 9))),
        // Two never-named portals: the game connects them.
        portal("portal_wood", -5.0, -6.0, None, None),
        portal("portal_wood", -7.0, -8.0, Some(""), None),
    ];
    let refs: Vec<&Zdo> = zdos.iter().collect();
    let text = portals_text(&report(&refs, &NameTable::builtin()));
    let row = |tag: &str| {
        text.lines()
            .find(|l| l.starts_with(tag))
            .unwrap_or_else(|| panic!("no row for {tag} in\n{text}"))
            .to_owned()
    };

    assert!(text.starts_with("10 portal(s) (1 portal_stone, 9 portal_wood), 5 tag(s)"));
    assert!(row("\"Home\"").ends_with("3  wood (10, 20) ↔ stone (300, -40); wood (7, 8)"));
    assert!(row("\"Mine\"").contains(
        "wood (1, 1), wood (2, 2), wood (3, 3) (unconnected: the game pairs these at random)"
    ));
    assert!(row("(unnamed)").ends_with("2  wood (-7, -8) ↔ wood (-5, -6) (connects on load)"));
    assert!(row("\"a\"").ends_with("1  wood (50, 50)"));
    assert!(text.contains("1 saved connection(s) join portals with different tags"));
    // Unnamed portals come after every named tag.
    let at = |prefix: &str| text.lines().position(|l| l.starts_with(prefix)).unwrap();
    assert!(at("(unnamed)") > at("\"Mine\""));
}

#[test]
fn every_portal_of_a_real_world_is_listed_once() {
    let world = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/Seashine");
    if !world.is_dir() {
        return;
    }
    let (ok, out, err) = common::fejdit(&[
        "world".as_ref(),
        "portals".as_ref(),
        "--json".as_ref(),
        world.as_os_str(),
    ]);
    assert!(ok, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let labels = v["labels"].as_array().unwrap();
    let portals: usize = labels
        .iter()
        .map(|l| l["count"].as_u64().unwrap() as usize)
        .sum();
    assert_eq!(portals, v["portals"].as_u64().unwrap() as usize);
    for l in labels {
        let listed = l["connected"].as_array().unwrap().len() * 2
            + l["unconnected"].as_array().unwrap().len();
        assert_eq!(listed, l["endpoints"].as_array().unwrap().len());
    }
}
