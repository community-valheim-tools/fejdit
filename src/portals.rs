//! Which portals a world holds, grouped by tag, and which of them the game
//! will connect when it loads the save.
//!
//! The pairing is the game's, step by step:
//!
//! 1. A save keeps each connection as a hash shared by its two ends, one
//!    flagged `Portal` and the other `Portal|Target`
//!    (`ZDOExtraData.RegenerateConnectionHashData`). On load
//!    `ZDOMan.ConnectPortals` joins each `Portal` end to the first
//!    unclaimed `Portal|Target` end with the same hash, both ways.
//! 2. `Game.ConnectPortals` then drops any connection whose two ends no
//!    longer have the same `tag`.
//! 3. Every portal still unconnected is joined to a *random* unconnected
//!    portal with the same tag (`FindRandomUnconnectedPortal`, which uses
//!    `Random.Range`).
//!
//! So a saved connection between portals with the same tag stays put. Two
//! unconnected portals with the same tag always end up joined to each other,
//! and with three or more the game picks pairs at random. Nothing in any
//! step compares prefabs, so a wood and a stone portal with the same tag
//! connect like any other two portals. Untagged portals are the tag `""`:
//! the game reads a missing `tag` key as the empty string, so a portal
//! nobody has named connects to any other unnamed portal.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

use crate::format::chunked::PORTAL_PREFABS;
use crate::format::zdo::Zdo;
use crate::hash::stable_hash;
use crate::names::NameTable;

/// `ZDOExtraData.ConnectionType.Portal`.
const PORTAL_CONNECTION: u8 = 1;

/// One object in the report: a portal, or a non-portal object that a portal
/// stays connected to (only a corrupted or edited world has one).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Endpoint {
    /// Index of the object in the world's object order.
    #[serde(skip)]
    pub index: usize,
    pub prefab: String,
    /// Whether the prefab is one of the game's portals (`Game.m_portalPrefabs`).
    pub is_portal: bool,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Whether the object stores a `tag` key at all. A portal nobody has
    /// named has none, and one whose tag was cleared stores `""`. The game
    /// treats the two the same.
    pub tag_key: bool,
}

impl Endpoint {
    /// Short name for reports: `wood` for `portal_wood`, and so on.
    pub fn short_name(&self) -> &str {
        if self.is_portal {
            self.prefab.strip_prefix("portal_").unwrap_or(&self.prefab)
        } else {
            &self.prefab
        }
    }
}

/// What the game does with a tag's portals that have no connection after
/// load step 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pending {
    /// Every portal with this tag is connected.
    None,
    /// One portal is left, and it stays unconnected.
    Single,
    /// Exactly two: the game connects them to each other.
    Pair,
    /// Three or more: the game pairs them at random, and with an odd count
    /// one of them is left over.
    Random,
}

/// The portals sharing one tag.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Label {
    /// The tag, `""` for unnamed portals.
    pub label: String,
    /// Portal-prefab objects with this tag.
    pub count: usize,
    /// Connections that survive load, as indices into `endpoints`.
    pub connected: Vec<(usize, usize)>,
    /// Portals left unconnected after the saved connections are restored,
    /// as indices into `endpoints`.
    pub unconnected: Vec<usize>,
    pub pending: Pending,
    pub endpoints: Vec<Endpoint>,
}

/// A saved connection the game drops on load because its ends have
/// different tags.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Dropped {
    pub a: Endpoint,
    pub a_label: String,
    pub b: Endpoint,
    pub b_label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Report {
    /// Portal-prefab objects in the world.
    pub portals: usize,
    /// Count per portal prefab.
    pub by_prefab: BTreeMap<String, usize>,
    /// One entry per tag: named tags in case-insensitive order, then the
    /// unnamed portals.
    pub labels: Vec<Label>,
    pub dropped: Vec<Dropped>,
}

/// The connections `ZDOMan.ConnectPortals` restores from a save: for each
/// `Portal` end in object order, the first not yet claimed `Portal|Target`
/// end with the same hash. Returns each object's partner.
fn restore_saved(zdos: &[&Zdo]) -> HashMap<usize, usize> {
    let mut targets: HashMap<i32, Vec<usize>> = HashMap::new();
    let mut sources = Vec::new();
    for (i, z) in zdos.iter().enumerate() {
        let Some(c) = z.connection else { continue };
        if c.base_kind() != PORTAL_CONNECTION {
            continue;
        }
        if c.is_target() {
            targets.entry(c.hash).or_default().push(i);
        } else {
            sources.push((i, c.hash));
        }
    }
    let mut partner = HashMap::new();
    for (i, hash) in sources {
        let Some(candidates) = targets.get(&hash) else {
            continue;
        };
        // `GetConnectionType(item2) != 0` skips a target that this pass has
        // already connected.
        if let Some(&j) = candidates
            .iter()
            .find(|&&j| j != i && !partner.contains_key(&j))
        {
            partner.insert(i, j);
            partner.insert(j, i);
        }
    }
    partner
}

pub fn report(zdos: &[&Zdo], names: &NameTable) -> Report {
    let portal_hashes: Vec<i32> = PORTAL_PREFABS.iter().map(|p| stable_hash(p)).collect();
    let tag_key = stable_hash("tag");
    let is_portal = |i: usize| portal_hashes.contains(&zdos[i].prefab);
    let tag = |i: usize| zdos[i].string(tag_key).unwrap_or("").to_owned();
    let endpoint = |i: usize| {
        let z = zdos[i];
        Endpoint {
            index: i,
            prefab: names.display(z.prefab),
            is_portal: portal_hashes.contains(&z.prefab),
            x: z.position.x,
            y: z.position.y,
            z: z.position.z,
            tag_key: z.strings.contains(tag_key),
        }
    };

    let mut partner = restore_saved(zdos);

    // `Game.ConnectPortals`, first loop: only portals are visited, and a
    // portal whose partner's tag differs is disconnected. The partner, if a
    // portal, fails the same test on its own turn.
    let mut report = Report::default();
    let mut portals: Vec<usize> = (0..zdos.len()).filter(|&i| is_portal(i)).collect();
    portals.sort_by(|&a, &b| {
        let (p, q) = (&zdos[a].position, &zdos[b].position);
        p.x.total_cmp(&q.x).then(p.z.total_cmp(&q.z))
    });
    for &i in &portals {
        if let Some(&j) = partner.get(&i)
            && tag(i) != tag(j)
        {
            partner.remove(&i);
            if is_portal(j) {
                partner.remove(&j);
            }
            report.dropped.push(Dropped {
                a: endpoint(i),
                a_label: tag(i),
                b: endpoint(j),
                b_label: tag(j),
            });
        }
    }

    let mut by_tag: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for &i in &portals {
        by_tag.entry(tag(i)).or_default().push(i);
        *report
            .by_prefab
            .entry(names.display(zdos[i].prefab))
            .or_default() += 1;
    }
    report.portals = portals.len();

    for (label, members) in by_tag {
        let mut endpoints: Vec<Endpoint> = Vec::new();
        let mut connected = Vec::new();
        let mut unconnected = Vec::new();
        let mut listed = HashSet::new();
        for &i in &members {
            // A pair of portals is listed once, from its first member.
            if !listed.insert(i) {
                continue;
            }
            endpoints.push(endpoint(i));
            let a = endpoints.len() - 1;
            match partner.get(&i) {
                Some(&j) => {
                    listed.insert(j);
                    endpoints.push(endpoint(j));
                    connected.push((a, endpoints.len() - 1));
                }
                None => unconnected.push(a),
            }
        }
        let pending = match unconnected.len() {
            0 => Pending::None,
            1 => Pending::Single,
            2 => Pending::Pair,
            _ => Pending::Random,
        };
        report.labels.push(Label {
            label,
            count: members.len(),
            connected,
            unconnected,
            pending,
            endpoints,
        });
    }
    report.labels.sort_by(|a, b| {
        a.label
            .is_empty()
            .cmp(&b.label.is_empty())
            .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
            .then_with(|| a.label.cmp(&b.label))
    });
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::primitives::{CsString, Vec3};
    use crate::format::zdo::Connection;

    fn portal(prefab: &str, x: f32, tag: Option<&str>, conn: Option<(u8, i32)>) -> Zdo {
        let mut z = Zdo {
            persistent: true,
            position: Vec3 { x, y: 30.0, z: -x },
            prefab: stable_hash(prefab),
            connection: conn.map(|(kind, hash)| Connection { kind, hash }),
            ..Zdo::default()
        };
        if let Some(t) = tag {
            z.strings
                .entries
                .push((stable_hash("tag"), CsString::from(t)));
        }
        z
    }

    fn run(zdos: &[Zdo]) -> Report {
        let refs: Vec<&Zdo> = zdos.iter().collect();
        report(&refs, &NameTable::builtin())
    }

    fn label<'a>(r: &'a Report, name: &str) -> &'a Label {
        r.labels.iter().find(|l| l.label == name).unwrap()
    }

    #[test]
    fn saved_pair_with_matching_tags_is_kept_across_prefabs() {
        let r = run(&[
            portal("portal_wood", 1.0, Some("home"), Some((1, 7))),
            portal("portal_wood", 2.0, Some("home"), None),
            portal("portal_stone", 3.0, Some("home"), Some((0x11, 7))),
        ]);
        let l = label(&r, "home");
        assert_eq!(l.count, 3);
        assert_eq!(l.connected.len(), 1);
        let (a, b) = l.connected[0];
        let mut xs = [l.endpoints[a].x, l.endpoints[b].x];
        xs.sort_by(f32::total_cmp);
        assert_eq!(xs, [1.0, 3.0]);
        assert_eq!(l.pending, Pending::Single);
        assert_eq!(l.endpoints[l.unconnected[0]].x, 2.0);
        assert!(r.dropped.is_empty());
    }

    #[test]
    fn mismatched_tags_drop_the_saved_pair() {
        let r = run(&[
            portal("portal_wood", 1.0, Some("a"), Some((1, 7))),
            portal("portal_wood", 2.0, Some("b"), Some((0x11, 7))),
        ]);
        assert_eq!(r.dropped.len(), 1);
        assert_eq!(label(&r, "a").pending, Pending::Single);
        assert_eq!(label(&r, "b").pending, Pending::Single);
    }

    #[test]
    fn unconnected_counts_decide_whether_pairing_is_fixed() {
        let r = run(&[
            portal("portal_wood", 1.0, Some("two"), None),
            portal("portal_wood", 2.0, Some("two"), None),
            portal("portal_wood", 3.0, Some("three"), None),
            portal("portal_wood", 4.0, Some("three"), None),
            portal("portal_stone", 5.0, Some("three"), None),
        ]);
        assert_eq!(label(&r, "two").pending, Pending::Pair);
        assert_eq!(label(&r, "three").pending, Pending::Random);
    }

    #[test]
    fn missing_and_empty_tags_are_one_label_listed_last() {
        let r = run(&[
            portal("portal_wood", 1.0, None, None),
            portal("portal_wood", 2.0, Some(""), None),
            portal("portal_wood", 3.0, Some("Zed"), None),
        ]);
        let last = r.labels.last().unwrap();
        assert_eq!(last.label, "");
        assert_eq!(last.count, 2);
        assert_eq!(last.pending, Pending::Pair);
        let keys: Vec<bool> = last.endpoints.iter().map(|e| e.tag_key).collect();
        assert_eq!(keys, [false, true]);
    }

    #[test]
    fn non_portal_partner_with_the_same_tag_stays_connected() {
        let mut rock = portal("Rock_3", 9.0, None, Some((0x11, 4)));
        rock.persistent = false;
        let r = run(&[portal("portal_wood", 1.0, None, Some((1, 4))), rock]);
        let l = label(&r, "");
        assert_eq!(l.count, 1);
        assert_eq!(l.connected.len(), 1);
        assert!(!l.endpoints[l.connected[0].1].is_portal);
    }

    #[test]
    fn target_without_a_source_is_unconnected() {
        let r = run(&[
            portal("portal_wood", 1.0, Some("x"), Some((0x11, 4))),
            portal("portal_wood", 2.0, Some("x"), Some((0x11, 4))),
        ]);
        assert_eq!(label(&r, "x").pending, Pending::Pair);
    }
}
