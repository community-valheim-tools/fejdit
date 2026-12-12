use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use serde::Serialize;

use crate::commands::{human_bytes, unix_to_date, unix_to_datetime};
use crate::forge::{self, ChainStart};
use crate::format::fch::{CharacterFile, IntIntMap, stat_name};
use crate::hash::stable_hash;
use crate::names::NameTable;
use crate::paths::{OutputArgs, write_file};

#[derive(Subcommand)]
pub enum CharCmd {
    /// Summarize a character file
    Info(InfoArgs),
    /// Change the character's name
    Rename(RenameArgs),
    /// Remove the game's cheat markers from the character and its items
    Decheat(DecheatArgs),
}

#[derive(Args)]
pub struct DecheatArgs {
    /// Path to the .fch file
    pub file: PathBuf,
    /// Only clear markers the current game (1.0.20 onward) already ignores: item
    /// flags in inventories older than item version 110. The profile's
    /// used-cheats flag is always acted on, so this leaves it alone
    #[arg(long)]
    pub stale_only: bool,
    /// Report what would be cleared without writing anything
    #[arg(long)]
    pub dry_run: bool,
    /// Print the report as JSON
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub out: OutputArgs,
}

#[derive(Args)]
pub struct InfoArgs {
    /// Path to the .fch file
    pub file: PathBuf,
    /// Print as JSON
    #[arg(long)]
    pub json: bool,
    /// List every stored stat, not just the headline ones
    #[arg(long)]
    pub all_stats: bool,
}

#[derive(Args)]
pub struct RenameArgs {
    /// Path to the .fch file
    pub file: PathBuf,
    /// The new character name
    pub new_name: String,
    #[command(flatten)]
    pub out: OutputArgs,
}

pub fn run(cmd: CharCmd) -> Result<()> {
    match cmd {
        CharCmd::Info(args) => info(args),
        CharCmd::Rename(args) => rename(args),
        CharCmd::Decheat(args) => decheat(args),
    }
}

fn load(path: &PathBuf) -> Result<(CharacterFile, u64)> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let file =
        CharacterFile::parse(&bytes).with_context(|| format!("parsing {}", path.display()))?;
    Ok((file, bytes.len() as u64))
}

#[derive(Serialize)]
struct CharInfo {
    file: String,
    file_size: u64,
    hash_ok: bool,
    version: i32,
    name: String,
    player_id: i64,
    start_seed: String,
    /// The creation day, `YYYY-MM-DD` in UTC.
    date_created: Option<String>,
    /// The full creation time, `YYYY-MM-DDTHH:MM:SSZ`. Builds before 1.0.30
    /// cut it to a midnight every time they loaded the profile, so in a
    /// character last saved by one the time of day means nothing.
    created_at: Option<String>,
    created_unix: Option<i64>,
    used_cheats: Option<bool>,
    first_spawn: Option<bool>,
    stats: Vec<(String, f32)>,
    known_worlds: Vec<(String, f32)>,
    worlds: Vec<WorldEntry>,
    vitals: Option<Vitals>,
    foods: Vec<FoodEntry>,
    inventory: Vec<InventoryEntry>,
    /// Forge of Potential upgrade slots; `None` when the player data
    /// predates them (before game 1.0.20) or could not be read.
    forge_upgrade_slots: Option<Vec<UpgradeSlot>>,
}

/// One `Player.m_itemUpgradeSeeds` entry: the Forge of Potential keeps a
/// random seed per item and target quality the player has tried.
#[derive(Serialize)]
struct UpgradeSlot {
    /// The stored key: the stable hash of the item's prefab name plus
    /// `quality`.
    key: i32,
    /// The item's prefab name, when a known name and quality add up to `key`.
    item: Option<String>,
    /// The quality the attempt upgrades to.
    quality: Option<i32>,
    seed: i32,
    /// Attempts made at this item and quality since game 1.0.20, found by
    /// walking the slot's random chain from where the game started it;
    /// `None` when no start leads to `seed` (for one, after a rename).
    attempts: Option<u32>,
    /// Which start the chain was found from.
    chain_start: Option<ChainStart>,
    /// The roll the next attempt will make. Low rolls succeed: an upgrade
    /// works when the material's success chance is at least the roll, and
    /// breaks the item when its break chance is at least `1 - roll`.
    next_roll: f32,
}

/// Highest quality tried when splitting an upgrade-seed key back into item
/// and quality. The forge has no fixed cap, so this only bounds the search.
const MAX_UPGRADE_QUALITY: i32 = 100;

fn upgrade_slots(
    seeds: &IntIntMap,
    names: &NameTable,
    player_name: &str,
    created_unix: Option<i64>,
) -> Vec<UpgradeSlot> {
    let mut slots: Vec<UpgradeSlot> = seeds
        .entries
        .iter()
        .map(|&(key, seed)| {
            let found = (1..=MAX_UPGRADE_QUALITY).find_map(|q| {
                let name = names.resolve(key.wrapping_sub(q))?;
                // The table also holds non-prefab names; trust only an exact
                // round trip.
                (stable_hash(name).wrapping_add(q) == key).then(|| (name.to_owned(), q))
            });
            let chain = forge::find_chain(key, seed, player_name, created_unix);
            UpgradeSlot {
                key,
                item: found.as_ref().map(|(n, _)| n.clone()),
                quality: found.map(|(_, q)| q),
                seed,
                attempts: chain.map(|c| c.attempts),
                chain_start: chain.map(|c| c.start),
                next_roll: forge::next_roll(seed),
            }
        })
        .collect();
    slots.sort_by(|a, b| (&a.item, a.quality, a.key).cmp(&(&b.item, b.quality, b.key)));
    slots
}

#[derive(Serialize)]
struct WorldEntry {
    world_uid: i64,
    spawn_point: Option<[f32; 3]>,
    logout_point: Option<[f32; 3]>,
    death_point: Option<[f32; 3]>,
    home_point: [f32; 3],
    map_data_bytes: usize,
}

#[derive(Serialize)]
struct Vitals {
    data_version: i32,
    max_health: Option<f32>,
    health: f32,
    max_stamina: Option<f32>,
    guardian_power: Option<String>,
}

#[derive(Serialize)]
struct FoodEntry {
    name: String,
    /// Seconds of digestion left, in saves new enough to store it.
    time_left: Option<f32>,
    health: Option<f32>,
    stamina: Option<f32>,
}

#[derive(Serialize)]
struct InventoryEntry {
    name: String,
    stack: i32,
    quality: i32,
    equipped: bool,
    crafter: String,
}

const HEADLINE_STATS: &[&str] = &[
    "Deaths",
    "EnemyKills",
    "BossKills",
    "Crafts",
    "Builds",
    "CreatureTamed",
    "DistanceTraveled",
];

fn info(args: InfoArgs) -> Result<()> {
    let (file, size) = load(&args.file)?;
    let p = &file.profile;

    let stats: Vec<(String, f32)> = p
        .stat_values()
        .iter()
        .enumerate()
        .map(|(i, v)| (stat_name(i), *v))
        .filter(|(name, v)| {
            args.all_stats || (HEADLINE_STATS.contains(&name.as_str()) && *v != 0.0)
        })
        .collect();

    let head = match file.player_data_head() {
        Some(Ok(head)) => Some(head),
        Some(Err(err)) => {
            eprintln!("warning: {err:#}; health, food and inventory are not shown");
            None
        }
        None => None,
    };
    let vitals = head.as_ref().map(|h| Vitals {
        data_version: h.version,
        max_health: h.max_health,
        health: h.health,
        max_stamina: h.max_stamina,
        guardian_power: h.guardian_power.as_ref().map(|s| s.0.clone()),
    });
    let foods: Vec<FoodEntry> = head
        .as_ref()
        .and_then(|h| h.foods.as_ref())
        .map(|f| {
            f.items
                .iter()
                .map(|food| FoodEntry {
                    name: food.name.0.clone(),
                    time_left: food.time,
                    health: food.health,
                    stamina: food.stamina,
                })
                .collect()
        })
        .unwrap_or_default();
    // Since 1.0 the player's inventory names items by prefab hash.
    let names = NameTable::builtin();
    let inventory: Vec<InventoryEntry> = head
        .as_ref()
        .map(|h| {
            h.inventory
                .items
                .iter()
                .map(|it| InventoryEntry {
                    name: it.name(&names),
                    stack: it.stack(),
                    quality: it.quality(),
                    equipped: it.equipped(),
                    crafter: it.crafter_name().to_owned(),
                })
                .collect()
        })
        .unwrap_or_default();

    let tail = head.as_ref().and_then(|h| match file.player_data_tail(h) {
        Ok(tail) => Some(tail),
        Err(err) => {
            eprintln!("warning: {err:#}; Forge of Potential slots are not shown");
            None
        }
    });
    let forge_upgrade_slots = tail
        .as_ref()
        .and_then(|t| t.upgrade_seeds.as_ref())
        .map(|seeds| {
            upgrade_slots(
                seeds,
                &names,
                &p.name.0,
                p.extended.as_ref().map(|e| e.date_created),
            )
        });

    let point = |have: bool, v: &crate::format::primitives::Vec3| {
        if have { Some([v.x, v.y, v.z]) } else { None }
    };
    let worlds = p
        .worlds
        .worlds
        .iter()
        .map(|w| WorldEntry {
            world_uid: w.world_uid,
            spawn_point: point(w.have_custom_spawn_point.0, &w.spawn_point),
            logout_point: point(w.have_logout_point.0, &w.logout_point),
            death_point: w
                .death
                .as_ref()
                .and_then(|d| point(d.have_death_point.0, &d.death_point)),
            home_point: [w.home_point.x, w.home_point.y, w.home_point.z],
            map_data_bytes: w
                .map_data
                .as_ref()
                .and_then(|m| m.data.as_ref())
                .map_or(0, |d| d.data.len()),
        })
        .collect();

    let info = CharInfo {
        file: args.file.display().to_string(),
        file_size: size,
        hash_ok: file.hash_ok,
        version: p.version,
        name: p.name.0.clone(),
        player_id: p.player_id,
        start_seed: p.start_seed.0.clone(),
        date_created: p.extended.as_ref().map(|e| unix_to_date(e.date_created)),
        created_at: p
            .extended
            .as_ref()
            .map(|e| unix_to_datetime(e.date_created).replace(' ', "T") + "Z"),
        created_unix: p.extended.as_ref().map(|e| e.date_created),
        used_cheats: p.extended.as_ref().map(|e| e.used_cheats.0),
        first_spawn: p.first_spawn.map(|b| b.0),
        stats,
        known_worlds: p
            .known_worlds()
            .iter()
            .map(|k| (k.key.0.clone(), k.value))
            .collect(),
        worlds,
        vitals,
        foods,
        inventory,
        forge_upgrade_slots,
    };

    if args.json {
        println!("{}", serde_json::to_string_pretty(&info)?);
        return Ok(());
    }

    println!("Character: {}", info.name);
    println!(
        "  file:          {} ({})",
        info.file,
        human_bytes(info.file_size)
    );
    println!(
        "  version:       {}{}",
        info.version,
        if info.hash_ok {
            ""
        } else {
            "  (stored hash does NOT match payload)"
        }
    );
    println!("  player id:     {}", info.player_id);
    println!("  start seed:    {}", info.start_seed);
    if let Some(t) = info.created_unix {
        println!("  created:       {} UTC", unix_to_datetime(t));
    }
    if let Some(c) = info.used_cheats {
        println!("  used cheats:   {}", yes_no(c));
    }
    if let Some(v) = &info.vitals {
        let mh = v.max_health.map_or("?".into(), |x| format!("{x:.0}"));
        let ms = v.max_stamina.map_or("?".into(), |x| format!("{x:.0}"));
        println!(
            "  health:        {:.0} / {mh}   stamina: {ms}   (player data v{})",
            v.health, v.data_version
        );
        if let Some(gp) = &v.guardian_power
            && !gp.is_empty()
        {
            println!("  power:         {gp}");
        }
    }
    if let Some(slots) = &info.forge_upgrade_slots {
        let mut items: Vec<&str> = slots.iter().filter_map(|s| s.item.as_deref()).collect();
        items.dedup();
        println!(
            "  forge slots:   {} across {} item(s)  (item levels tried at the Forge of Potential)",
            slots.len(),
            items.len() + slots.iter().filter(|s| s.item.is_none()).count()
        );
    }
    if !info.foods.is_empty() {
        println!("Food ({} slots in use):", info.foods.len());
        for f in &info.foods {
            println!("  {:<22} {}", f.name, food_detail(f));
        }
    }
    if !info.stats.is_empty() {
        println!("Stats:");
        for (name, v) in &info.stats {
            println!("  {name:<22} {}", format_stat(*v));
        }
    }
    if !info.known_worlds.is_empty() {
        println!("Known worlds (time played):");
        for (name, secs) in &info.known_worlds {
            println!("  {name:<22} {}", format_duration(*secs));
        }
    }
    if !info.worlds.is_empty() {
        println!("World positions:");
        for w in &info.worlds {
            let fmt = |p: &Option<[f32; 3]>| {
                p.map_or("-".to_owned(), |p| {
                    format!("({:.0}, {:.0}, {:.0})", p[0], p[1], p[2])
                })
            };
            println!(
                "  uid {:<20} logout {:<20} spawn {:<20} death {:<20} map {}",
                w.world_uid,
                fmt(&w.logout_point),
                fmt(&w.spawn_point),
                fmt(&w.death_point),
                human_bytes(w.map_data_bytes as u64)
            );
        }
    }
    if let Some(slots) = info.forge_upgrade_slots.as_ref().filter(|s| !s.is_empty()) {
        println!(
            "Forge of Potential upgrade slots ({}; attempts since 1.0.20, low rolls succeed):",
            slots.len()
        );
        let mut previous: Option<&str> = None;
        for slot in slots {
            let name = match &slot.item {
                Some(item) if previous == Some(item.as_str()) => String::new(),
                Some(item) => item.clone(),
                None => format!("key {}", slot.key),
            };
            previous = slot.item.as_deref();
            let target = slot.quality.map_or("→q?".to_owned(), |q| format!("→q{q}"));
            let attempts = match slot.attempts {
                Some(1) => "1 attempt".to_owned(),
                Some(n) => format!("{n} attempts"),
                None => "attempts unknown".to_owned(),
            };
            println!(
                "  {name:<28} {target:<5} {attempts:<17} next {target} roll {:.4}",
                slot.next_roll
            );
        }
        if slots.iter().any(|s| s.attempts.is_none()) {
            println!(
                "  (attempts unknown: no chain from this name or creation time reaches the \
                 stored seed; the character may have been renamed since)"
            );
        }
    }
    if !info.inventory.is_empty() {
        println!("Inventory ({} items):", info.inventory.len());
        for it in &info.inventory {
            let q = if it.quality > 1 {
                format!(" q{}", it.quality)
            } else {
                String::new()
            };
            let eq = if it.equipped { " [equipped]" } else { "" };
            let by = if it.crafter.is_empty() {
                String::new()
            } else {
                format!("  by {}", it.crafter)
            };
            println!("  {:<28} x{}{q}{eq}{by}", it.name, it.stack);
        }
    }
    Ok(())
}

fn rename(args: RenameArgs) -> Result<()> {
    args.out.validate()?;
    let new_name = args.new_name.trim();
    if new_name.is_empty() {
        bail!("the new name must not be empty");
    }
    let (mut file, _) = load(&args.file)?;
    if !file.hash_ok {
        eprintln!(
            "warning: stored hash did not match the payload; the file may have been edited or damaged"
        );
    }
    let old_name = file.profile.name.0.clone();
    let old_version = file.profile.version;
    file.profile.name = new_name.into();
    file.profile.upgrade();
    let bytes = file.to_file_bytes()?;

    let target = args.out.output.clone().unwrap_or_else(|| args.file.clone());
    let backup = write_file(&target, &bytes, !args.out.no_backup)?;
    println!(
        "Renamed character \"{old_name}\" to \"{new_name}\" in {}",
        target.display()
    );
    if old_version != file.profile.version {
        println!(
            "  upgraded save format from version {old_version} to {}",
            file.profile.version
        );
    }
    if let Some(b) = backup {
        println!("  backup: {}", b.display());
    }
    println!("  note: the file name is unchanged; the game reads the name from inside the file");
    Ok(())
}

fn decheat(args: DecheatArgs) -> Result<()> {
    if !args.dry_run {
        args.out.validate()?;
    }
    let (mut file, _) = load(&args.file)?;
    if !file.hash_ok {
        eprintln!(
            "warning: stored hash did not match the payload; the file may have been edited or damaged"
        );
    }
    let report = crate::decheat::decheat_character(
        &mut file,
        crate::decheat::Options {
            stale_only: args.stale_only,
        },
    )?;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "{}: used cheats {}{}",
            file.profile.name.0,
            yes_no(report.used_cheats),
            if report.used_cheats_cleared {
                if args.dry_run {
                    " (would clear)"
                } else {
                    " (cleared)"
                }
            } else {
                ""
            }
        );
        let c = &report.cleared;
        println!(
            "  {} of {} inventory items marked cheated: {} {}{}",
            report.found.live_items + report.found.stale_items,
            report.inventory_items,
            c.live_items + c.stale_items,
            if args.dry_run {
                "would clear"
            } else {
                "cleared"
            },
            if report.found.live_items > c.live_items {
                " (live ones left in place, --stale-only)"
            } else {
                ""
            }
        );
        if report.found.stale_items > 0 {
            println!("  (flags in item blobs older than version 110 are ignored by 1.0.20)");
        }
    }
    if args.dry_run {
        if args.json {
            eprintln!("dry run: nothing written");
        } else {
            println!("dry run: nothing written");
        }
        return Ok(());
    }
    if !report.changed() {
        println!("nothing to clear; no file written");
        return Ok(());
    }
    let bytes = file.to_file_bytes()?;
    let target = args.out.output.clone().unwrap_or_else(|| args.file.clone());
    let backup = write_file(&target, &bytes, !args.out.no_backup)?;
    eprintln!("wrote {}", target.display());
    if let Some(b) = backup {
        eprintln!("  backup: {}", b.display());
    }
    Ok(())
}

fn yes_no(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

/// What is left of a serving: the remaining digestion time, or, in saves too
/// old to store it, the nutrition the item was still granting.
fn food_detail(f: &FoodEntry) -> String {
    if let Some(t) = f.time_left {
        return format!("{} left", format_duration(t));
    }
    match (f.health, f.stamina) {
        (Some(h), Some(s)) => format!("health {h:.0}, stamina {s:.0}"),
        (Some(h), None) => format!("health {h:.0}"),
        _ => "-".to_owned(),
    }
}

fn format_stat(v: f32) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v:.1}")
    }
}

fn format_duration(secs: f32) -> String {
    let total = secs.max(0.0) as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{total}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrade_seed_keys_split_into_item_and_quality() {
        let names = NameTable::builtin();
        let key = |name: &str, q: i32| stable_hash(name).wrapping_add(q);
        let seeds = IntIntMap {
            entries: vec![
                (key("SwordBlackmetal", 5), 7),
                (key("ArmorRootChest", 6), 8),
                (key("ArmorRootChest", 5), 9),
                (12345, 10),
            ],
        };
        let slots = upgrade_slots(&seeds, &names, "Nobody", None);
        let got: Vec<(Option<&str>, Option<i32>, i32)> = slots
            .iter()
            .map(|s| (s.item.as_deref(), s.quality, s.seed))
            .collect();
        assert_eq!(
            got,
            [
                (None, None, 10),
                (Some("ArmorRootChest"), Some(5), 9),
                (Some("ArmorRootChest"), Some(6), 8),
                (Some("SwordBlackmetal"), Some(5), 7),
            ]
        );
    }
}
