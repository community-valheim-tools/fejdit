//! The Forge of Potential's per-slot random chains (`Player.GetItemUpgradeChance`).
//!
//! A character keeps one seed per item and target quality
//! (`Player.m_itemUpgradeSeeds`, keyed by the item prefab's stable hash plus
//! that quality). Each attempt seeds Unity's RNG with the stored seed, draws
//! the roll with `Random.value`, then draws the next seed with
//! `Random.Range(0, 99999999)` and stores it. The stored seed is therefore the
//! end of a deterministic chain, and walking the chain forward from where the
//! game started it counts the attempts.
//!
//! Where a chain starts depends on the build that made the slot's first
//! attempt, and a chain keeps its start across updates:
//! - 1.0.20 and 1.0.21: the stable hash of the player's name, plus the key.
//! - 1.0.30 onward: `DateTime.GetHashCode` of the profile's creation time in
//!   the local time of the machine playing, plus the key. The timezone is not
//!   saved, so every UTC offset is tried.
//!
//! Builds before 1.0.20 kept no seeds, so attempts made then leave no trace.

use crate::hash::stable_hash;

/// `UnityEngine.Random`: Xorshift128, seeded by `InitState` the way
/// Mersenne Twister initializes its state.
pub struct UnityRandom {
    s: [u32; 4],
}

impl UnityRandom {
    /// `Random.InitState(seed)`.
    pub fn new(seed: i32) -> Self {
        let s0 = seed as u32;
        let s1 = s0.wrapping_mul(1_812_433_253).wrapping_add(1);
        let s2 = s1.wrapping_mul(1_812_433_253).wrapping_add(1);
        let s3 = s2.wrapping_mul(1_812_433_253).wrapping_add(1);
        UnityRandom {
            s: [s0, s1, s2, s3],
        }
    }

    fn next_u32(&mut self) -> u32 {
        let [x, y, z, w] = self.s;
        let t = x ^ (x << 11);
        let next = w ^ (w >> 19) ^ t ^ (t >> 8);
        self.s = [y, z, w, next];
        next
    }

    /// `Random.value`: a float in `[0, 1]` from the low 23 bits.
    pub fn value(&mut self) -> f32 {
        (self.next_u32() & 0x7F_FFFF) as f32 / 8_388_607.0
    }

    /// `Random.Range(int, int)`: `min` inclusive, `max` exclusive.
    pub fn range_int(&mut self, min: i32, max: i32) -> i32 {
        if max <= min {
            return min;
        }
        let span = max.wrapping_sub(min) as u32;
        min.wrapping_add((self.next_u32() % span) as i32)
    }
}

/// The exclusive upper bound of a stored seed.
pub const SEED_LIMIT: i32 = 99_999_999;

/// One attempt from `seed`: the roll it makes and the seed stored after it.
pub fn attempt(seed: i32) -> (f32, i32) {
    let mut r = UnityRandom::new(seed);
    let roll = r.value();
    (roll, r.range_int(0, SEED_LIMIT))
}

/// Where a slot's chain began.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ChainStart {
    /// 1.0.20 or 1.0.21: the player's name.
    PlayerName,
    /// 1.0.30 or later: the creation time, read in local time at this offset
    /// from UTC.
    CreationTime { utc_offset_minutes: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chain {
    pub start: ChainStart,
    /// Attempts since the chain began.
    pub attempts: u32,
}

/// The farthest a chain is walked from each candidate start. The upgrade
/// materials are rare enough that real counts stay far below this.
pub const MAX_ATTEMPTS: u32 = 10_000;

/// `.NET` ticks at the Unix epoch.
const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;

/// `DateTime.GetHashCode` of a Unix time read as local time `offset_secs`
/// ahead of UTC (`DateTimeOffset.FromUnixTimeSeconds(..).LocalDateTime`).
fn local_date_hash(unix: i64, offset_secs: i64) -> i32 {
    let ticks = (unix + offset_secs) * 10_000_000 + UNIX_EPOCH_TICKS;
    (ticks as i32) ^ ((ticks >> 32) as i32)
}

/// Walk from `start` until the seed equals `stored`.
fn steps_to(mut seed: i32, stored: i32) -> Option<u32> {
    for n in 1..=MAX_ATTEMPTS {
        seed = attempt(seed).1;
        if seed == stored {
            return Some(n);
        }
    }
    None
}

/// How many attempts lead to `stored` for slot `key`, given the character's
/// name and creation time (Unix seconds). `None` when no start reaches it
/// within [`MAX_ATTEMPTS`], for instance after a rename.
pub fn find_chain(key: i32, stored: i32, name: &str, created_unix: Option<i64>) -> Option<Chain> {
    if let Some(attempts) = steps_to(stable_hash(name).wrapping_add(key), stored) {
        return Some(Chain {
            start: ChainStart::PlayerName,
            attempts,
        });
    }
    let created = created_unix?;
    // Every real UTC offset is a multiple of 15 minutes within -12h..+14h;
    // nearest to UTC first.
    let mut offsets: Vec<i32> = (-12 * 4..=14 * 4).map(|q| q * 15).collect();
    offsets.sort_by_key(|m| m.abs());
    offsets.into_iter().find_map(|minutes| {
        let start = local_date_hash(created, i64::from(minutes) * 60).wrapping_add(key);
        steps_to(start, stored).map(|attempts| Chain {
            start: ChainStart::CreationTime {
                utc_offset_minutes: minutes,
            },
            attempts,
        })
    })
}

/// The roll the slot's next attempt will make.
pub fn next_roll(stored: i32) -> f32 {
    attempt(stored).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_real_1_0_21_slot_is_one_attempt_from_the_name() {
        // ArmorRootChest to quality 5 on a character named SeaBeard, as
        // 1.0.21 saved it after one attempt.
        let key = stable_hash("ArmorRootChest") + 5;
        assert_eq!(key, 973_754_419);
        assert_eq!(
            find_chain(key, 71_115_693, "SeaBeard", Some(1_789_707_600)),
            Some(Chain {
                start: ChainStart::PlayerName,
                attempts: 1
            })
        );
        assert_eq!(find_chain(key, 71_115_693, "Seabeard", None), None);
    }

    #[test]
    fn a_creation_time_chain_is_found_at_its_offset() {
        let key = stable_hash("SwordBlackmetal") + 6;
        let created = 1_789_707_600;
        let mut seed = local_date_hash(created, -5 * 3600).wrapping_add(key);
        for _ in 0..7 {
            seed = attempt(seed).1;
        }
        assert_eq!(
            find_chain(key, seed, "NotTheName", Some(created)),
            Some(Chain {
                start: ChainStart::CreationTime {
                    utc_offset_minutes: -300
                },
                attempts: 7
            })
        );
    }

    #[test]
    fn seeds_stay_in_range() {
        for seed in [i32::MIN, -1, 0, 1, 12_345, i32::MAX] {
            let (roll, next) = attempt(seed);
            assert!((0.0..=1.0).contains(&roll));
            assert!((0..SEED_LIMIT).contains(&next));
        }
    }
}
