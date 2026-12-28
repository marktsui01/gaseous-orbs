use crate::rules::{compute_design_stats_for_race, same_team_map};
use crate::state::{
    BattleEvent, BattlePlan, BattleReplay, BattleTactic, ComputedShipStats, DesignId, EmpireId,
    FleetId, Lrt, Minerals, PlanetId, RaceConfig, ShipDesign, StackSnapshot, TargetPriority,
    TeamId, TechLevels,
};
use rand::Rng;
use rand_chacha::ChaCha8Rng;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub struct BattleParticipant {
    pub fleet_id: Option<FleetId>,
    pub planet_id: Option<PlanetId>,
    pub empire_id: EmpireId,
    pub tech: TechLevels,
    pub battle_plan: BattlePlan,
    pub ships: Vec<(ShipDesign, u32)>,
    pub armor_damage: BTreeMap<DesignId, u32>,
}

#[derive(Debug, Clone, Default)]
pub struct CombatSurvivors {
    pub fleet_ships: BTreeMap<FleetId, BTreeMap<DesignId, u32>>,
    pub fleet_armor_damage: BTreeMap<FleetId, BTreeMap<DesignId, u32>>,
    pub surviving_starbases: BTreeSet<PlanetId>,
}

#[derive(Debug, Clone)]
pub struct TokenStack {
    pub stack_id: u32,
    pub empire_id: EmpireId,
    pub source_fleets: Vec<(FleetId, u32)>,
    pub source_planet_id: Option<PlanetId>,
    pub design: ShipDesign,
    pub stats: ComputedShipStats,
    pub battle_plan: BattlePlan,
    pub x: u8,
    pub y: u8,
    pub count: u32,
    pub total_shields: u32,
    pub total_armor: u32,
    pub armor_per_ship: u32,
    pub initial_cost: Minerals,
    pub initial_count: u32,
    pub disengage_moves: u8,
    pub prev_pos: Option<(u8, u8)>,
    pub disengaged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamageOutcome {
    pub shield_dmg: u32,
    pub armor_dmg: u32,
    pub kills: u32,
}

/// Computes effective torpedo hit probability using classic Stars! diminishing-returns math.
///
/// Rules:
/// - `net = computer_bonus - enemy_jammer`
/// - If `net >= 0.0`, Computers close the remaining miss gap (up to 100% net):
///   `effective = base_acc + (1.0 - base_acc) * net.min(1.0)`
/// - If `net < 0.0`, Jammers reduce accuracy proportionally:
///   `effective = base_acc * (1.0 + net).max(0.0)`
/// - Clamp the final hit chance into `[0.01, 1.00]`.
pub fn compute_torpedo_hit_chance(base_acc: f32, computer_bonus: f32, enemy_jammer: f32) -> f32 {
    let net = computer_bonus - enemy_jammer;
    let effective = if net >= 0.0 {
        base_acc + (1.0 - base_acc) * net.min(1.0)
    } else {
        base_acc * (1.0 + net).max(0.0)
    };
    effective.clamp(0.01, 1.00)
}

fn apply_stack_damage_inner(
    stack: &mut TokenStack,
    incoming_dmg: u32,
    is_torpedo: bool,
) -> (DamageOutcome, u32) {
    if stack.count == 0 || incoming_dmg == 0 {
        return (
            DamageOutcome {
                shield_dmg: 0,
                armor_dmg: 0,
                kills: 0,
            },
            incoming_dmg,
        );
    }

    let shield_dmg = if is_torpedo {
        stack.total_shields.min(incoming_dmg / 2)
    } else {
        stack.total_shields.min(incoming_dmg)
    };
    let armor_incoming = incoming_dmg - shield_dmg;
    let armor_dmg = stack.total_armor.min(armor_incoming);
    let overkill = armor_incoming - armor_dmg;

    stack.total_shields -= shield_dmg;

    if armor_incoming >= stack.total_armor {
        let kills = stack.count;
        stack.total_armor = 0;
        stack.count = 0;
        stack.total_shields = 0;
        return (
            DamageOutcome {
                shield_dmg,
                armor_dmg,
                kills,
            },
            overkill,
        );
    }

    // Classic Stars! per-ship uniform armor kill/spread:
    // Kills = floor(armor_incoming / ship_hp); unkilled remainder reduces all survivors evenly.
    let ship_hp = stack.total_armor.div_ceil(stack.count).max(1);
    let kills = (armor_incoming / ship_hp).min(stack.count.saturating_sub(1));
    stack.total_armor -= armor_incoming;
    stack.count -= kills;

    (
        DamageOutcome {
            shield_dmg,
            armor_dmg,
            kills,
        },
        0,
    )
}

/// Applies `incoming_dmg` from a firing volley to a `TokenStack` and removes destroyed ships.
///
/// Rules:
/// 1. Beams (`!is_torpedo`):
///    - Damage hits `stack.total_shields` first (`shield_dmg = incoming_dmg.min(stack.total_shields)`).
///    - Only any remaining overflow hits `stack.total_armor`.
/// 2. Torpedoes (`is_torpedo`):
///    - If `stack.total_shields > 0`:
///      split `incoming_dmg` so `half_to_shield = incoming_dmg / 2` targets shields and
///      `half_to_armor = incoming_dmg - half_to_shield` bleeds straight into armor!
///      Any overflow past `stack.total_shields` ALSO spills into armor.
/// 3. Classic per-ship kills & uniform damage spread:
///    - `kills = floor(armor_incoming / ship_hp)` with the un-killed remainder reducing all
///      surviving ships' armor evenly (`stack.total_armor -= armor_incoming`).
pub fn apply_stack_damage(
    stack: &mut TokenStack,
    incoming_dmg: u32,
    is_torpedo: bool,
) -> DamageOutcome {
    apply_stack_damage_inner(stack, incoming_dmg, is_torpedo).0
}

/// Returns total squares moved in `round` (1-indexed) for Classic `speed_quarters` (`0..=10`).
pub fn moves_in_round(speed_quarters: u8, round: u8) -> u8 {
    const SPEED_MOVES: [[u8; 4]; 11] = [
        [0, 0, 0, 0], // 0: 0.00
        [1, 0, 0, 0], // 1: 0.25
        [1, 0, 1, 0], // 2: 0.50
        [1, 1, 1, 0], // 3: 0.75
        [1, 1, 1, 1], // 4: 1.00
        [2, 1, 1, 1], // 5: 1.25
        [2, 1, 2, 1], // 6: 1.50
        [2, 2, 2, 1], // 7: 1.75
        [2, 2, 2, 2], // 8: 2.00
        [3, 2, 2, 2], // 9: 2.25
        [3, 2, 3, 2], // 10: 2.50
    ];
    let r_idx = (round.saturating_sub(1) % 4) as usize;
    if (speed_quarters as usize) < SPEED_MOVES.len() {
        SPEED_MOVES[speed_quarters as usize][r_idx]
    } else {
        let base = speed_quarters / 4;
        let rem = (speed_quarters % 4) as usize;
        base + SPEED_MOVES[rem][r_idx]
    }
}

/// Returns `1` or `0` squares moved during Classic 3-impulse `subphase` (`0` = impulse 3, `1` = impulse 2, `2` = impulse 1).
pub fn moves_in_subphase(speed_quarters: u8, round: u8, subphase: u8) -> u8 {
    if speed_quarters == 0 || subphase >= 3 {
        return 0;
    }
    let threshold = 3 - subphase;
    u8::from(moves_in_round(speed_quarters, round) >= threshold)
}

fn chebyshev_dist(ax: u8, ay: u8, bx: u8, by: u8) -> u8 {
    ax.abs_diff(bx).max(ay.abs_diff(by))
}

fn apply_single_torpedo_hit(
    stack: &mut TokenStack,
    dmg: u32,
    is_capital_missile: bool,
) -> DamageOutcome {
    if stack.count == 0 {
        return DamageOutcome {
            shield_dmg: 0,
            armor_dmg: 0,
            kills: 0,
        };
    }

    // Capital missiles (e.g. Jihad) deal 2x damage directly against armor when shields are already down.
    let (shield_dmg, raw_armor_in) = if stack.total_shields == 0 {
        let mult = if is_capital_missile { 2 } else { 1 };
        (0, dmg * mult)
    } else {
        let half_shield = dmg / 2;
        let shd = stack.total_shields.min(half_shield);
        let overflow = half_shield - shd;
        let half_armor = dmg - half_shield;
        (shd, half_armor + overflow)
    };

    // Classic Stars!: each hitting missile can destroy at most 1 ship (chaff screens absorb overkill),
    // and sub-kill damage spreads evenly across surviving ships via current per-ship armor HP.
    let ship_hp = stack.total_armor.div_ceil(stack.count).max(1);
    let max_armor_for_one_kill = if stack.count > 1 {
        ship_hp
    } else {
        stack.total_armor
    };
    let armor_dmg = raw_armor_in
        .min(max_armor_for_one_kill)
        .min(stack.total_armor);

    stack.total_shields -= shield_dmg;
    stack.total_armor -= armor_dmg;

    let kills = if stack.total_armor == 0 || armor_dmg >= ship_hp {
        1.min(stack.count)
    } else {
        0
    };
    stack.count -= kills;
    if stack.count == 0 {
        stack.total_shields = 0;
    }

    DamageOutcome {
        shield_dmg,
        armor_dmg,
        kills,
    }
}

fn target_matches_priority(stack: &TokenStack, prio: TargetPriority) -> bool {
    match prio {
        TargetPriority::ArmedShips => stack.stats.is_armed(),
        TargetPriority::Starbases => stack.stats.is_starbase,
        TargetPriority::BombersFreighters => {
            !stack.stats.is_armed() || stack.stats.bomb_power > 0 || stack.stats.bomb_smart_pop > 0
        }
        TargetPriority::CapitalShips => !stack.stats.is_starbase && stack.stats.mass >= 140,
        TargetPriority::Any => true,
    }
}

fn combat_is_hostile(a: EmpireId, b: EmpireId, teams: &BTreeMap<EmpireId, TeamId>) -> bool {
    !same_team_map(teams, a, b)
}

fn combat_team_of(empire_id: EmpireId, teams: &BTreeMap<EmpireId, TeamId>) -> TeamId {
    teams
        .get(&empire_id)
        .copied()
        .unwrap_or(empire_id as TeamId)
}

fn pick_target_index_with_filter<F>(
    attacker_idx: usize,
    stacks: &[TokenStack],
    empire_teams: &BTreeMap<EmpireId, TeamId>,
    extra_filter: F,
) -> Option<usize>
where
    F: Fn(usize, &TokenStack) -> bool,
{
    let atk = &stacks[attacker_idx];
    let enemies: Vec<usize> = stacks
        .iter()
        .enumerate()
        .filter(|&(i, s)| {
            i != attacker_idx
                && s.count > 0
                && !s.disengaged
                && combat_is_hostile(s.empire_id, atk.empire_id, empire_teams)
                && extra_filter(i, s)
        })
        .map(|(i, _)| i)
        .collect();
    if enemies.is_empty() {
        return None;
    }

    let select_best = |pool: &[usize]| -> Option<usize> {
        pool.iter().copied().min_by_key(|&idx| {
            let s = &stacks[idx];
            let dist = chebyshev_dist(atk.x, atk.y, s.x, s.y) as u32;
            (dist, s.total_shields + s.total_armor)
        })
    };

    let prio1: Vec<usize> = enemies
        .iter()
        .copied()
        .filter(|&i| target_matches_priority(&stacks[i], atk.battle_plan.primary))
        .collect();
    if let Some(id) = select_best(&prio1) {
        return Some(id);
    }
    let prio2: Vec<usize> = enemies
        .iter()
        .copied()
        .filter(|&i| target_matches_priority(&stacks[i], atk.battle_plan.secondary))
        .collect();
    select_best(&prio2)
}

fn pick_target_index(
    attacker_idx: usize,
    stacks: &[TokenStack],
    empire_teams: &BTreeMap<EmpireId, TeamId>,
) -> Option<usize> {
    pick_target_index_with_filter(attacker_idx, stacks, empire_teams, |_, _| true)
}

fn pick_in_range_target_index(
    attacker_idx: usize,
    max_range: u8,
    stacks: &[TokenStack],
    empire_teams: &BTreeMap<EmpireId, TeamId>,
    exclude: &BTreeSet<usize>,
) -> Option<usize> {
    let atk = &stacks[attacker_idx];
    pick_target_index_with_filter(attacker_idx, stacks, empire_teams, |i, s| {
        !exclude.contains(&i) && chebyshev_dist(atk.x, atk.y, s.x, s.y) <= max_range
    })
}

fn step_toward(x: u8, y: u8, tx: u8, ty: u8) -> (u8, u8) {
    let nx = if tx > x {
        (x + 1).min(9)
    } else if tx < x {
        x.saturating_sub(1)
    } else {
        x
    };
    let ny = if ty > y {
        (y + 1).min(9)
    } else if ty < y {
        y.saturating_sub(1)
    } else {
        y
    };
    (nx, ny)
}

fn step_away_on_board(x: u8, y: u8, tx: u8, ty: u8, prev: Option<(u8, u8)>) -> (u8, u8) {
    let mut best = (x, y);
    let mut best_score = (0u8, 0u16, false);
    for dx in -1i8..=1 {
        for dy in -1i8..=1 {
            if dx == 0 && dy == 0 {
                continue;
            }
            let nx_i = x as i8 + dx;
            let ny_i = y as i8 + dy;
            if !(0..=9).contains(&nx_i) || !(0..=9).contains(&ny_i) {
                continue;
            }
            let (nx, ny) = (nx_i as u8, ny_i as u8);
            let cheb = chebyshev_dist(nx, ny, tx, ty);
            let dx_t = nx.abs_diff(tx) as u16;
            let dy_t = ny.abs_diff(ty) as u16;
            let sq = dx_t * dx_t + dy_t * dy_t;
            let not_backtrack = prev != Some((nx, ny));
            let score = (cheb, sq, not_backtrack);
            if score > best_score {
                best_score = score;
                best = (nx, ny);
            }
        }
    }
    best
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnemyMotion {
    Static,
    Fleeing,
    Advancing { stop_range: u8 },
}

#[derive(Debug, Clone, Copy)]
struct SimEnemy {
    x: u8,
    y: u8,
    speed_q: u8,
    rem_in_sub: u8,
    weapon_range: u8,
    motion: EnemyMotion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct KiteScore {
    sweet_rounds: u8,    // end-of-round in_my_range && safe_from_threat
    fire_rounds: u8,     // end-of-round target_dist <= my_range
    safe_rounds: u8,     // end-of-round threat_dist > threat_range (or no armed threat)
    min_threat_dist: u8, // min end-of-round threat_dist across horizon (99 if no armed threat)
    sum_capped_dist: u8, // sum of dist_to_ref.min(my_range) across horizon
    not_corner: i8,      // 0 if not in {(0,0),(9,0),(0,9),(9,9)}, else -1
    board_clearance: u8, // kx.min(9 - kx) + ky.min(9 - ky)
}

fn advance_sim_enemy(enemy: &mut SimEnemy, kx: u8, ky: u8, steps: u8) {
    for _ in 0..steps {
        match enemy.motion {
            EnemyMotion::Static => break,
            EnemyMotion::Advancing { stop_range } => {
                if chebyshev_dist(kx, ky, enemy.x, enemy.y) > stop_range {
                    let (nx, ny) = step_toward(enemy.x, enemy.y, kx, ky);
                    enemy.x = nx;
                    enemy.y = ny;
                }
            }
            EnemyMotion::Fleeing => {
                let (nx, ny) = step_away_on_board(enemy.x, enemy.y, kx, ky, None);
                enemy.x = nx;
                enemy.y = ny;
            }
        }
    }
}

fn kite_leaf_metrics(pos: (u8, u8), tgt: &SimEnemy, thr: &Option<SimEnemy>) -> (u8, i8, u8) {
    let ref_d = thr
        .map(|h| chebyshev_dist(pos.0, pos.1, h.x, h.y))
        .unwrap_or_else(|| chebyshev_dist(pos.0, pos.1, tgt.x, tgt.y));
    let not_corner = if (pos.0 == 0 || pos.0 == 9) && (pos.1 == 0 || pos.1 == 9) {
        -1
    } else {
        0
    };
    let clearance = pos.0.min(9 - pos.0) + pos.1.min(9 - pos.1);
    (ref_d, not_corner, clearance)
}

/// Evaluates a candidate kiting square across remaining sub-phases so heavy ships account for
/// enemies moving later in the same round and steer along the perimeter out of board corners.
#[allow(clippy::too_many_arguments)]
fn eval_kite_lookahead(
    k: (u8, u8),
    mut target: SimEnemy,
    mut threat: Option<SimEnemy>,
    same_target_and_threat: bool,
    my_q: u8,
    mut r: u8,
    mut sub: u8,
    mut rem_k: u8,
    my_range: u8,
    depth: u8,
) -> KiteScore {
    let mut sweet_r = 0u8;
    let mut fire_r = 0u8;
    let mut safe_r = 0u8;
    let mut min_d = 99u8;
    let mut sum_d = 0u8;

    while r <= 16 {
        if rem_k > 0 {
            if depth == 0 {
                let (ref_d, not_corner, board_clearance) = kite_leaf_metrics(k, &target, &threat);
                return KiteScore {
                    sweet_rounds: sweet_r,
                    fire_rounds: fire_r,
                    safe_rounds: safe_r,
                    min_threat_dist: if threat.is_some() {
                        min_d.min(ref_d)
                    } else {
                        99
                    },
                    sum_capped_dist: sum_d.saturating_add(ref_d.min(my_range)),
                    not_corner,
                    board_clearance,
                };
            }
            let mut best_v: Option<KiteScore> = None;
            for dx in -1i8..=1 {
                for dy in -1i8..=1 {
                    let nx_i = k.0 as i8 + dx;
                    let ny_i = k.1 as i8 + dy;
                    if !(0..=9).contains(&nx_i) || !(0..=9).contains(&ny_i) {
                        continue;
                    }
                    let sv = eval_kite_lookahead(
                        (nx_i as u8, ny_i as u8),
                        target,
                        threat,
                        same_target_and_threat,
                        my_q,
                        r,
                        sub,
                        rem_k - 1,
                        my_range,
                        depth - 1,
                    );
                    let comb = KiteScore {
                        sweet_rounds: sweet_r + sv.sweet_rounds,
                        fire_rounds: fire_r + sv.fire_rounds,
                        safe_rounds: safe_r + sv.safe_rounds,
                        min_threat_dist: min_d.min(sv.min_threat_dist),
                        sum_capped_dist: sum_d.saturating_add(sv.sum_capped_dist),
                        not_corner: sv.not_corner,
                        board_clearance: sv.board_clearance,
                    };
                    if best_v.is_none_or(|b| comb > b) {
                        best_v = Some(comb);
                    }
                }
            }
            return best_v.unwrap();
        }

        if target.rem_in_sub > 0 {
            let s = target.rem_in_sub;
            target.rem_in_sub = 0;
            advance_sim_enemy(&mut target, k.0, k.1, s);
        }
        if same_target_and_threat {
            if let Some(ref mut h) = threat {
                h.x = target.x;
                h.y = target.y;
                h.rem_in_sub = 0;
            }
        } else if let Some(ref mut h) = threat {
            if h.rem_in_sub > 0 {
                let s = h.rem_in_sub;
                h.rem_in_sub = 0;
                advance_sim_enemy(h, k.0, k.1, s);
            }
        }

        sub += 1;
        if sub == 3 {
            let d_tgt = chebyshev_dist(k.0, k.1, target.x, target.y);
            let is_fire = d_tgt <= my_range;
            let (is_safe, ref_d) = if let Some(ref h) = threat {
                let dh = chebyshev_dist(k.0, k.1, h.x, h.y);
                min_d = min_d.min(dh);
                (dh > h.weapon_range, dh)
            } else {
                (true, d_tgt)
            };
            if is_safe && is_fire {
                sweet_r += 1;
            }
            if is_fire {
                fire_r += 1;
            }
            if is_safe {
                safe_r += 1;
            }
            sum_d = sum_d.saturating_add(ref_d.min(my_range));

            if depth == 0 {
                let (_, not_corner, board_clearance) = kite_leaf_metrics(k, &target, &threat);
                return KiteScore {
                    sweet_rounds: sweet_r,
                    fire_rounds: fire_r,
                    safe_rounds: safe_r,
                    min_threat_dist: min_d,
                    sum_capped_dist: sum_d,
                    not_corner,
                    board_clearance,
                };
            }
            r += 1;
            sub = 0;
            if r > 16 {
                break;
            }
        }

        rem_k = moves_in_subphase(my_q, r, sub);
        target.rem_in_sub = moves_in_subphase(target.speed_q, r, sub);
        if let Some(ref mut h) = threat {
            h.rem_in_sub = if same_target_and_threat {
                target.rem_in_sub
            } else {
                moves_in_subphase(h.speed_q, r, sub)
            };
        }
    }

    let (ref_d, not_corner, board_clearance) = kite_leaf_metrics(k, &target, &threat);
    KiteScore {
        sweet_rounds: sweet_r,
        fire_rounds: fire_r,
        safe_rounds: safe_r,
        min_threat_dist: if threat.is_some() {
            min_d.min(ref_d)
        } else {
            99
        },
        sum_capped_dist: sum_d,
        not_corner,
        board_clearance,
    }
}

/// Picks the next square (including holding position) for `BattleTactic::Kite`.
#[allow(clippy::too_many_arguments)]
fn choose_kite_step(
    idx: usize,
    tidx: usize,
    stacks: &[TokenStack],
    empire_teams: &BTreeMap<EmpireId, TeamId>,
    move_order: &[(i32, usize)],
    order_pos: usize,
    round: u8,
    subphase: u8,
    rem_my_steps_in_sub: u8,
) -> (u8, u8) {
    let cur_x = stacks[idx].x;
    let cur_y = stacks[idx].y;
    let my_range = stacks[idx].stats.max_weapon_range();
    let my_q = stacks[idx].stats.battle_speed_quarters;
    let prev_pos = stacks[idx].prev_pos;

    if my_range == 0 {
        return step_away_on_board(cur_x, cur_y, stacks[tidx].x, stacks[tidx].y, prev_pos);
    }

    let enemy_rem_in_cur_sub = |e_idx: usize| -> u8 {
        if move_order[order_pos + 1..].iter().any(|&(_, j)| j == e_idx) {
            moves_in_subphase(stacks[e_idx].stats.battle_speed_quarters, round, subphase)
        } else {
            0
        }
    };

    let build_sim_enemy = |e_idx: usize, for_threat: bool| -> SimEnemy {
        let e = &stacks[e_idx];
        let weapon_range = e.stats.max_weapon_range();
        let speed_q = e.stats.battle_speed_quarters;
        let motion = if e.stats.is_starbase || speed_q == 0 {
            EnemyMotion::Static
        } else if e.battle_plan.tactic == BattleTactic::Disengage
            || !e.stats.is_armed()
            || e.battle_plan.tactic == BattleTactic::MinimizeSelfDamage
        {
            EnemyMotion::Fleeing
        } else {
            let ideal = if e.battle_plan.tactic == BattleTactic::Kite {
                weapon_range.max(1)
            } else {
                e.stats.weapons.iter().map(|w| w.range).min().unwrap_or(1)
            };
            if for_threat || pick_target_index(e_idx, stacks, empire_teams) == Some(idx) {
                EnemyMotion::Advancing { stop_range: ideal }
            } else {
                EnemyMotion::Static
            }
        };
        SimEnemy {
            x: e.x,
            y: e.y,
            speed_q,
            rem_in_sub: enemy_rem_in_cur_sub(e_idx),
            weapon_range,
            motion,
        }
    };

    let threat_idx = stacks
        .iter()
        .enumerate()
        .filter(|&(i, s)| {
            i != idx
                && s.count > 0
                && !s.disengaged
                && combat_is_hostile(s.empire_id, stacks[idx].empire_id, empire_teams)
                && s.stats.is_armed()
        })
        .min_by_key(|&(i, s)| {
            (
                chebyshev_dist(cur_x, cur_y, s.x, s.y) as i16 - s.stats.max_weapon_range() as i16,
                i != tidx,
                -(s.stats.battle_speed_quarters as i16),
                i,
            )
        })
        .map(|(i, _)| i);

    let sim_target = build_sim_enemy(tidx, false);
    let same_target_and_threat = threat_idx == Some(tidx)
        && (!matches!(sim_target.motion, EnemyMotion::Static)
            || stacks[tidx].stats.is_starbase
            || stacks[tidx].stats.battle_speed_quarters == 0
            || pick_target_index(tidx, stacks, empire_teams) == Some(idx));
    let sim_threat = if same_target_and_threat {
        Some(sim_target)
    } else {
        threat_idx.map(|hi| build_sim_enemy(hi, true))
    };

    let dist = chebyshev_dist(cur_x, cur_y, sim_target.x, sim_target.y);
    let t_rem_round = sim_target.rem_in_sub
        + ((subphase + 1)..3)
            .map(|sp| moves_in_subphase(sim_target.speed_q, round, sp))
            .sum::<u8>();
    let my_rem_round_after = rem_my_steps_in_sub
        + ((subphase + 1)..3)
            .map(|sp| moves_in_subphase(my_q, round, sp))
            .sum::<u8>();
    let t_closes = matches!(sim_target.motion, EnemyMotion::Advancing { .. }) && t_rem_round > 0;
    let max_engage_dist = my_range
        .saturating_add(u8::from(t_closes))
        .saturating_add(my_rem_round_after);
    if dist > max_engage_dist {
        return step_toward(cur_x, cur_y, sim_target.x, sim_target.y);
    }

    let ref_pos = sim_threat
        .map(|h| (h.x, h.y))
        .unwrap_or((sim_target.x, sim_target.y));
    let mut best_cell = (cur_x, cur_y);
    let mut best_key: Option<(KiteScore, i16, u16, bool)> = None;

    for dx in -1i8..=1 {
        for dy in -1i8..=1 {
            let nx_i = cur_x as i8 + dx;
            let ny_i = cur_y as i8 + dy;
            if !(0..=9).contains(&nx_i) || !(0..=9).contains(&ny_i) {
                continue;
            }
            let (nx, ny) = (nx_i as u8, ny_i as u8);
            let score = eval_kite_lookahead(
                (nx, ny),
                sim_target,
                sim_threat,
                same_target_and_threat,
                my_q,
                round,
                subphase,
                rem_my_steps_in_sub,
                my_range,
                2,
            );
            let close_tie: i16 = if dist > my_range {
                -(chebyshev_dist(nx, ny, sim_target.x, sim_target.y) as i16)
            } else {
                0
            };
            let sq_tie: u16 = if dist <= my_range {
                let dx_r = nx.abs_diff(ref_pos.0) as u16;
                let dy_r = ny.abs_diff(ref_pos.1) as u16;
                dx_r * dx_r + dy_r * dy_r
            } else {
                0
            };
            let not_backtrack = prev_pos != Some((nx, ny));
            let cand_key = (score, close_tie, sq_tie, not_backtrack);
            if best_key.is_none_or(|b| cand_key > b) {
                best_key = Some(cand_key);
                best_cell = (nx, ny);
            }
        }
    }

    best_cell
}

pub fn resolve_battle(
    year: u32,
    location_x: f32,
    location_y: f32,
    planet_name: Option<String>,
    participants: &[BattleParticipant],
    rng: &mut ChaCha8Rng,
) -> (BattleReplay, CombatSurvivors) {
    resolve_battle_with_races(
        year,
        location_x,
        location_y,
        planet_name,
        participants,
        &BTreeMap::new(),
        rng,
    )
}

pub fn resolve_battle_with_races(
    year: u32,
    location_x: f32,
    location_y: f32,
    planet_name: Option<String>,
    participants: &[BattleParticipant],
    empire_races: &BTreeMap<EmpireId, RaceConfig>,
    rng: &mut ChaCha8Rng,
) -> (BattleReplay, CombatSurvivors) {
    resolve_battle_with_teams(
        year,
        location_x,
        location_y,
        planet_name,
        participants,
        empire_races,
        &BTreeMap::new(),
        rng,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_battle_with_teams(
    year: u32,
    location_x: f32,
    location_y: f32,
    planet_name: Option<String>,
    participants: &[BattleParticipant],
    empire_races: &BTreeMap<EmpireId, RaceConfig>,
    empire_teams: &BTreeMap<EmpireId, TeamId>,
    rng: &mut ChaCha8Rng,
) -> (BattleReplay, CombatSurvivors) {
    let mut stacks: Vec<TokenStack> = Vec::new();
    let mut emp_order: Vec<EmpireId> = Vec::new();
    let mut team_order: Vec<TeamId> = Vec::new();
    for p in participants {
        if !emp_order.contains(&p.empire_id) {
            emp_order.push(p.empire_id);
        }
        let tid = combat_team_of(p.empire_id, empire_teams);
        if !team_order.contains(&tid) {
            team_order.push(tid);
        }
    }

    let default_race = RaceConfig::default();
    let mut next_stack_id = 1u32;
    for part in participants {
        let part_team = combat_team_of(part.empire_id, empire_teams);
        let side_idx = team_order.iter().position(|&t| t == part_team).unwrap_or(0);
        let emp_race = empire_races.get(&part.empire_id).unwrap_or(&default_race);
        for (design, cnt) in &part.ships {
            if *cnt == 0 {
                continue;
            }
            let stats = compute_design_stats_for_race(design, &part.tech, emp_race);
            let armor_per_ship = stats.armor.max(1);
            let carried_dmg = part.armor_damage.get(&design.id).copied().unwrap_or(0);
            let max_arm = armor_per_ship * *cnt;
            let start_armor = max_arm.saturating_sub(carried_dmg).max(*cnt);

            // Merge identical (empire_id, design_id) mobile stacks across friendly fleets!
            let existing = stacks.iter().position(|s| {
                s.empire_id == part.empire_id && s.design.id == design.id && !stats.is_starbase
            });
            if let Some(idx) = existing {
                stacks[idx].count += *cnt;
                stacks[idx].initial_count += *cnt;
                stacks[idx].total_shields += stats.shields * *cnt;
                stacks[idx].total_armor += start_armor;
                if let Some(fid) = part.fleet_id {
                    if let Some(entry) = stacks[idx]
                        .source_fleets
                        .iter_mut()
                        .find(|(efid, _)| *efid == fid)
                    {
                        entry.1 += *cnt;
                    } else {
                        stacks[idx].source_fleets.push((fid, *cnt));
                    }
                }
                continue;
            }
            let same_emp_count = stacks
                .iter()
                .filter(|s| {
                    combat_team_of(s.empire_id, empire_teams) == part_team && !s.stats.is_starbase
                })
                .count() as u8;
            let (sx, sy) = if stats.is_starbase {
                match side_idx {
                    0 => (1u8, 4u8),
                    1 => (8u8, 4u8),
                    2 => (4u8, 1u8),
                    3 => (4u8, 8u8),
                    _ => (4u8, 4u8),
                }
            } else {
                const SIDE_YS: [u8; 6] = [1, 2, 3, 5, 6, 7];
                const EDGE_COORDS: [u8; 6] = [2, 3, 5, 6, 7, 1];
                let slot = (same_emp_count % 6) as usize;
                match side_idx {
                    0 => (1u8, SIDE_YS[slot]),
                    1 => (8u8, SIDE_YS[slot]),
                    2 => (EDGE_COORDS[slot], 1u8),
                    3 => (EDGE_COORDS[slot], 8u8),
                    _ => {
                        let cx = EDGE_COORDS[(side_idx + slot) % 6];
                        let cy = EDGE_COORDS[(side_idx * 2 + slot) % 6];
                        (cx, cy)
                    }
                }
            };

            let source_fleets = part
                .fleet_id
                .map(|fid| vec![(fid, *cnt)])
                .unwrap_or_default();
            stacks.push(TokenStack {
                stack_id: next_stack_id,
                empire_id: part.empire_id,
                source_fleets,
                source_planet_id: part.planet_id,
                design: design.clone(),
                armor_per_ship,
                total_shields: stats.shields * *cnt,
                total_armor: start_armor,
                initial_cost: stats.cost.minerals,
                initial_count: *cnt,
                stats,
                battle_plan: part.battle_plan,
                x: sx,
                y: sy,
                count: *cnt,
                disengage_moves: 0,
                prev_pos: None,
                disengaged: false,
            });
            next_stack_id += 1;
        }
    }

    let initial_stacks: Vec<StackSnapshot> = stacks
        .iter()
        .map(|s| StackSnapshot {
            stack_id: s.stack_id,
            empire_id: s.empire_id,
            design: s.design.clone(),
            count: s.count,
            start_x: s.x,
            start_y: s.y,
            max_shields: s.total_shields,
            max_armor: s.total_armor,
            battle_speed: s.stats.battle_speed(),
            shields_per_ship: s.stats.shields,
            has_shield_regen: empire_races
                .get(&s.empire_id)
                .is_some_and(|r| r.has_lrt(Lrt::Rs)),
        })
        .collect();

    let mut events = Vec::new();
    for round in 1..=16u8 {
        let active_teams: BTreeSet<TeamId> = stacks
            .iter()
            .filter(|s| s.count > 0 && !s.disengaged)
            .map(|s| combat_team_of(s.empire_id, empire_teams))
            .collect();
        if active_teams.len() < 2 {
            break;
        }
        events.push(BattleEvent::RoundStart { round });

        // Classic Stars! 3 movement impulses per round (3, 2, 1) with once-per-round +/-14% mass jitter.
        let mut round_order: Vec<(i32, usize)> = stacks
            .iter()
            .enumerate()
            .filter(|(_, s)| s.count > 0 && !s.disengaged && s.stats.battle_speed_quarters > 0)
            .map(|(i, s)| {
                let pct = 100i32 + 2i32 * rng.gen_range(-7..=7);
                let eff_weight = s.stats.mass.max(1) as i32 * pct;
                (eff_weight, i)
            })
            .collect();
        round_order.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));

        for subphase in 0..3u8 {
            let move_order: Vec<(i32, usize)> = round_order
                .iter()
                .copied()
                .filter(|&(_, i)| {
                    stacks[i].count > 0
                        && !stacks[i].disengaged
                        && moves_in_subphase(stacks[i].stats.battle_speed_quarters, round, subphase)
                            > 0
                })
                .collect();

            for (order_pos, &(_, idx)) in move_order.iter().enumerate() {
                let steps =
                    moves_in_subphase(stacks[idx].stats.battle_speed_quarters, round, subphase);
                for step_idx in 0..steps {
                    if stacks[idx].count == 0 || stacks[idx].disengaged {
                        break;
                    }
                    let is_fleeing = !stacks[idx].stats.is_starbase
                        && (stacks[idx].battle_plan.tactic == BattleTactic::Disengage
                            || !stacks[idx].stats.is_armed());

                    let tidx_opt = if is_fleeing {
                        stacks
                            .iter()
                            .enumerate()
                            .filter(|(i, s)| {
                                *i != idx
                                    && s.count > 0
                                    && !s.disengaged
                                    && combat_is_hostile(
                                        s.empire_id,
                                        stacks[idx].empire_id,
                                        empire_teams,
                                    )
                                    && s.stats.is_armed()
                            })
                            .min_by_key(|(_, s)| {
                                chebyshev_dist(stacks[idx].x, stacks[idx].y, s.x, s.y)
                            })
                            .map(|(i, _)| i)
                            .or_else(|| pick_target_index(idx, &stacks, empire_teams))
                    } else {
                        pick_target_index(idx, &stacks, empire_teams)
                    };
                    let Some(tidx) = tidx_opt else {
                        break;
                    };

                    let cur_x = stacks[idx].x;
                    let cur_y = stacks[idx].y;
                    let (tx, ty) = (stacks[tidx].x, stacks[tidx].y);
                    let dist = chebyshev_dist(cur_x, cur_y, tx, ty);
                    let next = if is_fleeing {
                        step_away_on_board(cur_x, cur_y, tx, ty, stacks[idx].prev_pos)
                    } else {
                        match stacks[idx].battle_plan.tactic {
                            BattleTactic::MaximizeDamage => {
                                let ideal = stacks[idx]
                                    .stats
                                    .weapons
                                    .iter()
                                    .map(|w| w.range)
                                    .min()
                                    .unwrap_or(1);
                                if dist > ideal {
                                    step_toward(cur_x, cur_y, tx, ty)
                                } else {
                                    (cur_x, cur_y)
                                }
                            }
                            BattleTactic::Kite => choose_kite_step(
                                idx,
                                tidx,
                                &stacks,
                                empire_teams,
                                &move_order,
                                order_pos,
                                round,
                                subphase,
                                steps - 1 - step_idx,
                            ),
                            BattleTactic::MinimizeSelfDamage | BattleTactic::Disengage => {
                                step_away_on_board(cur_x, cur_y, tx, ty, stacks[idx].prev_pos)
                            }
                        }
                    };
                    if next != (cur_x, cur_y) {
                        stacks[idx].prev_pos = Some((cur_x, cur_y));
                        stacks[idx].x = next.0;
                        stacks[idx].y = next.1;
                        events.push(BattleEvent::Move {
                            stack_id: stacks[idx].stack_id,
                            to_x: next.0,
                            to_y: next.1,
                        });
                    }
                    if is_fleeing {
                        // Classic Stars!: must spend 7 actual movement steps to disengage from the board.
                        stacks[idx].disengage_moves = stacks[idx].disengage_moves.saturating_add(1);
                        if stacks[idx].disengage_moves >= 7 {
                            stacks[idx].disengaged = true;
                            events.push(BattleEvent::Disengage {
                                stack_id: stacks[idx].stack_id,
                            });
                            break;
                        }
                    }
                }
            }
        }

        // Gather all weapon mount volleys and sort by descending Initiative.
        let mut fire_queue: Vec<(u8, u32, usize, usize)> = Vec::new();
        for (s_idx, s) in stacks.iter().enumerate() {
            if s.count == 0 || s.disengaged {
                continue;
            }
            for (w_idx, w) in s.stats.weapons.iter().enumerate() {
                let init = s.stats.base_initiative.saturating_add(w.initiative);
                let tie = rng.gen::<u32>();
                fire_queue.push((init, tie, s_idx, w_idx));
            }
        }
        fire_queue.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));

        for &(_init, _tie, s_idx, w_idx) in &fire_queue {
            if stacks[s_idx].count == 0 || stacks[s_idx].disengaged {
                continue;
            }
            let weapon = stacks[s_idx].stats.weapons[w_idx].clone();
            let attacker_count = stacks[s_idx].count;
            let comp_bonus = stacks[s_idx].stats.computer_bonus;
            let cap_mult = stacks[s_idx].stats.capacitor_mult;
            let attacker_id = stacks[s_idx].stack_id;
            let ax = stacks[s_idx].x;
            let ay = stacks[s_idx].y;
            let emp_id = stacks[s_idx].empire_id;

            if weapon.is_gatling {
                let prio1 = stacks[s_idx].battle_plan.primary;
                let prio2 = stacks[s_idx].battle_plan.secondary;
                let targets: Vec<usize> = stacks
                    .iter()
                    .enumerate()
                    .filter(|(i, s)| {
                        *i != s_idx
                            && s.count > 0
                            && !s.disengaged
                            && combat_is_hostile(s.empire_id, emp_id, empire_teams)
                            && (target_matches_priority(s, prio1)
                                || target_matches_priority(s, prio2))
                            && chebyshev_dist(ax, ay, s.x, s.y) <= weapon.range
                    })
                    .map(|(i, _)| i)
                    .collect();
                for tidx in targets {
                    let raw = (weapon.damage_per_shot as f32
                        * weapon.count as f32
                        * attacker_count as f32
                        * cap_mult)
                        * stacks[tidx].stats.beam_deflector_mult;
                    let dmg = (raw.round() as u32).max(1);
                    let out = apply_stack_damage(&mut stacks[tidx], dmg, false);
                    events.push(BattleEvent::FireBeam {
                        attacker: attacker_id,
                        target: stacks[tidx].stack_id,
                        weapon_name: weapon.name.clone(),
                        shield_dmg: out.shield_dmg,
                        armor_dmg: out.armor_dmg,
                        kills: out.kills,
                    });
                }
                continue;
            }

            let shots = weapon.count * attacker_count;
            if !weapon.is_torpedo {
                let base_raw = weapon.damage_per_shot as f32 * shots as f32 * cap_mult;
                let falloff_denom = if stacks[s_idx].stats.is_starbase {
                    weapon.range.saturating_sub(1).max(1)
                } else {
                    weapon.range.max(1)
                } as f32;
                let mut rem_frac = 1.0f32;
                let mut hit_targets = BTreeSet::new();

                for _ in 0..stacks.len() {
                    let Some(tidx) = pick_in_range_target_index(
                        s_idx,
                        weapon.range,
                        &stacks,
                        empire_teams,
                        &hit_targets,
                    ) else {
                        break;
                    };
                    if weapon.is_sapper
                        && !hit_targets.is_empty()
                        && stacks[tidx].total_shields == 0
                    {
                        hit_targets.insert(tidx);
                        continue;
                    }
                    let dist = chebyshev_dist(ax, ay, stacks[tidx].x, stacks[tidx].y);
                    let range_falloff = if dist == 0 {
                        1.0
                    } else {
                        (1.0 - 0.10 * (dist as f32 / falloff_denom)).max(0.0)
                    };
                    let raw = base_raw
                        * rem_frac
                        * range_falloff
                        * stacks[tidx].stats.beam_deflector_mult;
                    let dmg = (raw.round() as u32).max(1);
                    if weapon.is_sapper {
                        let shd = stacks[tidx].total_shields.min(dmg);
                        let leftover = dmg - shd;
                        let had_shields = stacks[tidx].total_shields > 0;
                        stacks[tidx].total_shields -= shd;
                        events.push(BattleEvent::FireBeam {
                            attacker: attacker_id,
                            target: stacks[tidx].stack_id,
                            weapon_name: weapon.name.clone(),
                            shield_dmg: shd,
                            armor_dmg: 0,
                            kills: 0,
                        });
                        if had_shields && leftover > 0 && stacks[tidx].total_shields == 0 {
                            hit_targets.insert(tidx);
                            rem_frac *= leftover as f32 / dmg as f32;
                            if rem_frac > 1e-4 {
                                continue;
                            }
                        }
                        break;
                    } else {
                        let (out, leftover) =
                            apply_stack_damage_inner(&mut stacks[tidx], dmg, false);
                        events.push(BattleEvent::FireBeam {
                            attacker: attacker_id,
                            target: stacks[tidx].stack_id,
                            weapon_name: weapon.name.clone(),
                            shield_dmg: out.shield_dmg,
                            armor_dmg: out.armor_dmg,
                            kills: out.kills,
                        });
                        if stacks[tidx].count == 0 && leftover > 0 {
                            rem_frac *= leftover as f32 / dmg as f32;
                            if rem_frac > 1e-4 {
                                continue;
                            }
                        }
                        break;
                    }
                }
            } else {
                let Some(tidx) = pick_in_range_target_index(
                    s_idx,
                    weapon.range,
                    &stacks,
                    empire_teams,
                    &BTreeSet::new(),
                ) else {
                    continue;
                };
                let p_hit = compute_torpedo_hit_chance(
                    weapon.base_accuracy,
                    comp_bonus,
                    stacks[tidx].stats.jammer,
                );
                let mut hits = 0u32;
                for _ in 0..shots {
                    if rng.gen::<f32>() < p_hit {
                        hits += 1;
                    }
                }
                let misses = shots - hits;
                let mut total_shd = 0u32;
                let mut total_arm = 0u32;
                let mut total_kills = 0u32;

                // Missed torpedoes still splash 1/8th damage against shields ONLY.
                let miss_splash = (misses * weapon.damage_per_shot) / 8;
                if miss_splash > 0 && stacks[tidx].total_shields > 0 {
                    let shd = stacks[tidx].total_shields.min(miss_splash);
                    stacks[tidx].total_shields -= shd;
                    total_shd += shd;
                }

                // Resolve each hitting missile individually (1-hit-1-kill cap + 2x capital unshielded armor).
                for _ in 0..hits {
                    if stacks[tidx].count == 0 {
                        break;
                    }
                    let out = apply_single_torpedo_hit(
                        &mut stacks[tidx],
                        weapon.damage_per_shot,
                        weapon.is_capital_missile,
                    );
                    total_shd += out.shield_dmg;
                    total_arm += out.armor_dmg;
                    total_kills += out.kills;
                }

                events.push(BattleEvent::FireTorpedo {
                    attacker: attacker_id,
                    target: stacks[tidx].stack_id,
                    weapon_name: weapon.name.clone(),
                    shots,
                    hits,
                    shield_dmg: total_shd,
                    armor_dmg: total_arm,
                    kills: total_kills,
                });
            }
        }

        // RS (Regenerating Shields): +10% of surviving ships' max shields at end of each round.
        for s in &mut stacks {
            if s.count == 0 || s.disengaged {
                continue;
            }
            if empire_races
                .get(&s.empire_id)
                .is_some_and(|r| r.has_lrt(Lrt::Rs))
            {
                let max_shd = s.stats.shields * s.count;
                if max_shd > s.total_shields {
                    let regen = (max_shd / 10).max(1);
                    s.total_shields = (s.total_shields + regen).min(max_shd);
                }
            }
        }
    }

    // Salvage = 1/3 mineral cost of all destroyed ships.
    let mut salvage = Minerals::zero();
    let mut survivors = CombatSurvivors::default();
    let mut remaining_empires = BTreeSet::new();

    for s in &stacks {
        let dead = s.initial_count.saturating_sub(s.count);
        if dead > 0 {
            salvage = salvage.add(Minerals::new(
                (s.initial_cost.ironium * dead) / 3,
                (s.initial_cost.boranium * dead) / 3,
                (s.initial_cost.germanium * dead) / 3,
            ));
        }
        if s.count > 0 {
            if !s.disengaged {
                remaining_empires.insert(s.empire_id);
            }
            if !s.source_fleets.is_empty() {
                let total_init: u32 = s.source_fleets.iter().map(|(_, c)| *c).sum();
                let rem_dmg_total = (s.count * s.armor_per_ship).saturating_sub(s.total_armor);
                let mut allocs: Vec<(FleetId, u32, u32)> = s
                    .source_fleets
                    .iter()
                    .map(|&(fid, orig_cnt)| {
                        (fid, orig_cnt, (s.count * orig_cnt) / total_init.max(1))
                    })
                    .collect();
                let allocated: u32 = allocs.iter().map(|(_, _, a)| *a).sum();
                let mut rem_ships = s.count.saturating_sub(allocated);
                for (_, orig_cnt, alloc) in allocs.iter_mut().rev() {
                    if rem_ships == 0 {
                        break;
                    }
                    let cap = orig_cnt.saturating_sub(*alloc);
                    let add = cap.min(rem_ships);
                    *alloc += add;
                    rem_ships -= add;
                }

                let mut remaining_dmg = rem_dmg_total;
                let last_surv_idx = allocs.iter().rposition(|(_, _, a)| *a > 0);
                for (idx_f, &(fid, _, fleet_surv)) in allocs.iter().enumerate() {
                    if fleet_surv > 0 {
                        *survivors
                            .fleet_ships
                            .entry(fid)
                            .or_default()
                            .entry(s.design.id)
                            .or_insert(0) += fleet_surv;

                        let fleet_dmg = if Some(idx_f) == last_surv_idx {
                            remaining_dmg
                        } else {
                            ((rem_dmg_total * fleet_surv) / s.count.max(1)).min(remaining_dmg)
                        };
                        remaining_dmg -= fleet_dmg;
                        if fleet_dmg > 0 {
                            *survivors
                                .fleet_armor_damage
                                .entry(fid)
                                .or_default()
                                .entry(s.design.id)
                                .or_insert(0) += fleet_dmg;
                        }
                    }
                }
            }
            if let Some(pid) = s.source_planet_id {
                survivors.surviving_starbases.insert(pid);
            }
        }
    }

    let remaining_teams: BTreeSet<TeamId> = remaining_empires
        .iter()
        .map(|&e| combat_team_of(e, empire_teams))
        .collect();
    let winner_empire = if remaining_teams.len() == 1 {
        remaining_empires.into_iter().next()
    } else {
        None
    };

    events.push(BattleEvent::BattleEnd {
        winner_empire,
        salvage,
    });

    (
        BattleReplay {
            year,
            location_x,
            location_y,
            planet_name,
            participants: emp_order,
            initial_stacks,
            events,
            winner_empire,
            salvage,
        },
        survivors,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::compute_design_stats;
    use crate::state::{ComponentId, HullId, SlotAssignment};
    use rand::SeedableRng;

    fn dummy_stack(shields: u32, armor_per_ship: u32, count: u32) -> TokenStack {
        let design = ShipDesign {
            id: 1,
            name: "Test Hull".into(),
            hull: HullId::Destroyer,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 1,
            }],
        };
        let stats = compute_design_stats(&design, &TechLevels::default());
        TokenStack {
            stack_id: 1,
            empire_id: 1,
            source_fleets: vec![(1, count)],
            source_planet_id: None,
            design,
            stats,
            battle_plan: BattlePlan::default(),
            x: 5,
            y: 5,
            count,
            total_shields: shields,
            total_armor: armor_per_ship * count,
            armor_per_ship,
            initial_cost: Minerals::zero(),
            initial_count: count,
            disengage_moves: 0,
            prev_pos: None,
            disengaged: false,
        }
    }

    #[test]
    fn fractional_quarter_speed_movement_is_evenly_distributed() {
        let mut total_125 = 0u8;
        for sub in 0..3 {
            total_125 += moves_in_subphase(5, 1, sub); // 5 quarters = 1.25/round (2,1,1,1)
        }
        assert_eq!(total_125, 2);
        let over_4_rounds: u8 = (1..=4)
            .flat_map(|r| (0..3).map(move |s| moves_in_subphase(5, r, s)))
            .sum();
        assert_eq!(over_4_rounds, 5); // 4 rounds * 1.25 = exact 5 squares
    }

    // ------------------------------------------------------------------------
    // USER HAND-CODING TESTS: These 5 tests validate your implementation!
    // Run: `cargo test -p sim_core user_task`
    // ------------------------------------------------------------------------

    #[test]
    fn user_task_torpedo_accuracy_computer_and_jammer() {
        // Base 0.35 + Computer 0.20 => closes 20% of remaining 0.65 miss gap => 0.48
        let boosted = compute_torpedo_hit_chance(0.35, 0.20, 0.0);
        assert!((boosted - 0.48).abs() < 1e-5, "got {boosted}");

        // Equal computer & jammer cancel out => exact base accuracy 0.45
        let cancelled = compute_torpedo_hit_chance(0.45, 0.20, 0.20);
        assert!((cancelled - 0.45).abs() < 1e-5, "got {cancelled}");

        // Net jammer -0.20 => 0.50 * (1.0 - 0.20) = 0.40
        let jammed = compute_torpedo_hit_chance(0.50, 0.10, 0.30);
        assert!((jammed - 0.40).abs() < 1e-5, "got {jammed}");

        // Extreme jammer clamps at 0.01 minimum, 1.00 computer reaches 1.00
        let floor = compute_torpedo_hit_chance(0.25, 0.0, 0.99);
        assert!((floor - 0.01).abs() < 1e-5, "got {floor}");
        let ceiling = compute_torpedo_hit_chance(0.20, 1.00, 0.0);
        assert!((ceiling - 1.00).abs() < 1e-5, "got {ceiling}");
    }

    #[test]
    fn user_task_beam_hits_shields_before_armor() {
        let mut stack = dummy_stack(100, 80, 2); // 100 shields, 160 armor (2x80)
        let out = apply_stack_damage(&mut stack, 120, false);
        assert_eq!(
            out,
            DamageOutcome {
                shield_dmg: 100,
                armor_dmg: 20,
                kills: 0
            }
        );
        assert_eq!(stack.total_shields, 0);
        assert_eq!(stack.total_armor, 140);
        assert_eq!(stack.count, 2);
    }

    #[test]
    fn user_task_torpedo_bleeds_half_through_shields() {
        let mut stack = dummy_stack(100, 100, 2); // 100 shields, 200 armor
        let out = apply_stack_damage(&mut stack, 80, true);
        assert_eq!(
            out,
            DamageOutcome {
                shield_dmg: 40,
                armor_dmg: 40,
                kills: 0
            }
        );
        assert_eq!(stack.total_shields, 60);
        assert_eq!(stack.total_armor, 160);
        assert_eq!(stack.count, 2);
    }

    #[test]
    fn user_task_torpedo_overflows_broken_shields_and_kills_ships() {
        // Shields: 20, Armor: 150 (3 ships x 50 armor)
        // 100 torpedo dmg -> half_shield=50 (takes 20 shields, 30 spills) + half_armor=50 => 80 armor dmg
        // Remaining armor = 70 -> ceil(70/50) = 2 ships left => 1 kill!
        let mut stack = dummy_stack(20, 50, 3);
        let out = apply_stack_damage(&mut stack, 100, true);
        assert_eq!(
            out,
            DamageOutcome {
                shield_dmg: 20,
                armor_dmg: 80,
                kills: 1
            }
        );
        assert_eq!(stack.total_shields, 0);
        assert_eq!(stack.total_armor, 70);
        assert_eq!(stack.count, 2);
    }

    #[test]
    fn user_task_zero_shields_torpedo_full_armor_damage() {
        let mut stack = dummy_stack(0, 50, 2); // 0 shields, 100 armor
        let out = apply_stack_damage(&mut stack, 120, true);
        assert_eq!(
            out,
            DamageOutcome {
                shield_dmg: 0,
                armor_dmg: 100,
                kills: 2
            }
        );
        assert_eq!(stack.total_armor, 0);
        assert_eq!(stack.total_shields, 0);
        assert_eq!(stack.count, 0);
    }

    #[test]
    fn multi_hit_kills_ships_across_volleys() {
        let mut stack = dummy_stack(0, 100, 2); // 0 shields, 200 armor (2 x 100)

        let hit1 = apply_stack_damage(&mut stack, 60, false);
        assert_eq!(hit1.kills, 0);
        assert_eq!(stack.total_armor, 140); // 70 per ship
        assert_eq!(stack.count, 2);

        let hit2 = apply_stack_damage(&mut stack, 60, false);
        assert_eq!(hit2.kills, 0); // 60 < 70: spreads evenly -> 40 per ship
        assert_eq!(stack.total_armor, 80);
        assert_eq!(stack.count, 2);

        let hit3 = apply_stack_damage(&mut stack, 80, false);
        assert_eq!(hit3.kills, 2);
        assert_eq!(stack.total_armor, 0);
        assert_eq!(stack.count, 0);
        assert_eq!(stack.total_shields, 0);
    }

    #[test]
    fn weight_based_movement_moves_heaviest_first_lightest_last() {
        let tech = TechLevels::new(10, 10, 10, 10, 10, 10);
        let light = ShipDesign {
            id: 1,
            name: "Light Scout".into(),
            hull: HullId::Scout,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::Laser,
                    count: 1,
                },
            ],
        };
        let heavy = ShipDesign {
            id: 2,
            name: "Heavy Cruiser".into(),
            hull: HullId::Cruiser,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::LongHump6,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Laser,
                    count: 1,
                },
            ],
        };
        let parts = vec![
            BattleParticipant {
                fleet_id: Some(1),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(light, 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(2),
                planet_id: None,
                empire_id: 2,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(heavy, 1)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng = ChaCha8Rng::seed_from_u64(9);
        let (replay, _) = resolve_battle(2400, 100.0, 100.0, None, &parts, &mut rng);
        let first_move_stack = replay
            .events
            .iter()
            .find_map(|e| match e {
                BattleEvent::Move { stack_id, .. } => Some(*stack_id),
                _ => None,
            })
            .expect("at least one move event");
        assert_eq!(
            first_move_stack, 2,
            "Heavy cruiser should move before light scout"
        );
    }

    #[test]
    fn torpedo_miss_splash_one_hit_one_kill_jihad_2x_and_sapper() {
        // 1. 1-hit-1-kill cap: 1 massive Jihad hit on 5x 20-armor chaff scouts kills ONLY 1 scout!
        let mut chaff = dummy_stack(0, 20, 5);
        let o1 = apply_single_torpedo_hit(&mut chaff, 110, true);
        assert_eq!(o1.kills, 1);
        assert_eq!(chaff.count, 4);
        assert_eq!(chaff.total_armor, 80);

        // 2. Jihad 2x unshielded armor damage: 110 dmg becomes 220 when shields == 0 (vs single heavy ship)
        let mut heavy = dummy_stack(0, 500, 1);
        let o2 = apply_single_torpedo_hit(&mut heavy, 110, true);
        assert_eq!(o2.armor_dmg, 220);
        assert_eq!(heavy.total_armor, 280);

        // 3. Shield Sapper & 1/8 miss splash in full battle
        let tech = TechLevels::new(6, 6, 9, 4, 4, 0);
        let sapper_ship = ShipDesign {
            id: 10,
            name: "Sapper".into(),
            hull: HullId::Frigate,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticDrive,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::PulsedSapper,
                    count: 2,
                },
            ],
        };
        let shielded_target = ShipDesign {
            id: 11,
            name: "Shielded Frigate".into(),
            hull: HullId::Frigate,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Laser,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::WolverineShield,
                    count: 1,
                },
            ],
        };
        let parts = vec![
            BattleParticipant {
                fleet_id: Some(1),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(sapper_ship, 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(2),
                planet_id: None,
                empire_id: 2,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(shielded_target, 1)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng = ChaCha8Rng::seed_from_u64(3);
        let (replay, _) = resolve_battle(2401, 10.0, 10.0, None, &parts, &mut rng);
        let sap_events: Vec<_> = replay
            .events
            .iter()
            .filter_map(|e| match e {
                BattleEvent::FireBeam {
                    attacker,
                    shield_dmg,
                    armor_dmg,
                    kills,
                    ..
                } if *attacker == 1 => Some((*shield_dmg, *armor_dmg, *kills)),
                _ => None,
            })
            .collect();
        assert!(!sap_events.is_empty());
        assert!(sap_events.iter().any(|(shd, _, _)| *shd > 0));
        assert!(sap_events
            .iter()
            .all(|(_, arm, kills)| *arm == 0 && *kills == 0));
    }

    #[test]
    fn lab_bare_fort_against_one_small_ship() {
        let tech = TechLevels::default();
        for hull in [HullId::Scout, HullId::Frigate, HullId::Destroyer] {
            for n in [1, 2, 3, 5, 10] {
                let spec = crate::rules::hull_spec(hull);
                let mut slots = vec![];
                let mut guns = 0;
                for (i, s) in spec.slots.iter().enumerate() {
                    if s.slot_type == crate::state::SlotType::Engine {
                        slots.push(SlotAssignment { slot_index: i, component: ComponentId::QuickJump5, count: s.max_count });
                    } else if guns == 0 && matches!(s.slot_type, crate::state::SlotType::Weapon | crate::state::SlotType::General) || (hull != HullId::Scout && s.slot_type == crate::state::SlotType::Weapon) {
                        guns += s.max_count;
                        slots.push(SlotAssignment { slot_index: i, component: ComponentId::Laser, count: s.max_count });
                    }
                }
                let ship = ShipDesign { id: 1, name: "S".into(), hull, slots };
                let fort = ShipDesign { id: 2, name: "F".into(), hull: HullId::OrbitalFort, slots: vec![] };
                let mk = |e: u32, f, p, d: ShipDesign, c| BattleParticipant { fleet_id: f, planet_id: p, empire_id: e, tech, battle_plan: BattlePlan::default(), ships: vec![(d, c)], armor_damage: BTreeMap::new() };
                let parts = vec![mk(1, Some(1), None, ship, n), mk(2, None, Some(9), fort, 1)];
                let won = (0..20).filter(|&s| {
                    let mut rng = ChaCha8Rng::seed_from_u64(s);
                    let (_, sv) = resolve_battle(2400, 0.0, 0.0, None, &parts, &mut rng);
                    !sv.surviving_starbases.contains(&9)
                }).count();
                println!("FORTTEST {hull:?} x{n} lasers/ship {guns}: fort destroyed {won}/20");
            }
        }
    }

    #[test]
    fn cross_fleet_stack_merge_combines_identical_designs() {
        let tech = TechLevels::default();
        let scout = ShipDesign {
            id: 5,
            name: "Scout".into(),
            hull: HullId::Scout,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::Laser,
                    count: 1,
                },
            ],
        };
        let parts = vec![
            BattleParticipant {
                fleet_id: Some(10),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(scout.clone(), 2)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(11),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(scout, 3)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng = ChaCha8Rng::seed_from_u64(1);
        let (replay, _) = resolve_battle(2400, 0.0, 0.0, None, &parts, &mut rng);
        assert_eq!(replay.initial_stacks.len(), 1);
        assert_eq!(replay.initial_stacks[0].count, 5);
    }

    #[test]
    fn unarmed_warp5_scout_flees_visibly_and_warp7_laser_scout_catches_and_kills_it() {
        let tech = TechLevels::new(2, 0, 5, 3, 1, 0);
        let hunter = ShipDesign {
            id: 1,
            name: "Warp 7 Overthruster Hunter".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Laser,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::Laser,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::Overthruster,
                    count: 1,
                },
            ],
        };
        let prey = ShipDesign {
            id: 2,
            name: "Unarmed W5 Scout".into(),
            hull: HullId::Scout,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::BatScanner,
                    count: 1,
                },
            ],
        };
        let parts = vec![
            BattleParticipant {
                fleet_id: Some(1),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(hunter, 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(2),
                planet_id: None,
                empire_id: 2,
                tech,
                battle_plan: BattlePlan::default(), // even without Disengage tactic, unarmed flees!
                ships: vec![(prey, 1)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng = ChaCha8Rng::seed_from_u64(42);
        let (replay, survivors) = resolve_battle(2410, 100.0, 100.0, None, &parts, &mut rng);
        let prey_sid = replay
            .initial_stacks
            .iter()
            .find(|s| s.empire_id == 2)
            .unwrap()
            .stack_id;
        // Verify the unarmed scout visibly stepped away (first move x=8 -> x=9) instead of walking toward attacker
        let first_prey_move = replay
            .events
            .iter()
            .find_map(|ev| match ev {
                BattleEvent::Move { stack_id, to_x, .. } if *stack_id == prey_sid => Some(*to_x),
                _ => None,
            })
            .expect("unarmed scout should visibly move away");
        assert_eq!(first_prey_move, 9);
        assert!(
            !replay.events.iter().any(|ev| matches!(
                ev,
                BattleEvent::Disengage { stack_id } if *stack_id == prey_sid
            )),
            "Warp 7 hunter should catch and destroy Warp 5 scout before it finishes 7 escape moves"
        );
        assert!(!survivors.fleet_ships.contains_key(&2));
    }

    #[test]
    fn fast_scout_with_jets_moves_7_squares_and_disengages_from_slow_warship() {
        let tech = TechLevels::new(0, 0, 10, 0, 2, 0);
        let slow_dd = ShipDesign {
            id: 1,
            name: "Slow Laser DD".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Laser,
                    count: 2,
                },
            ],
        };
        let fast_frigate = ShipDesign {
            id: 2,
            name: "Fast Unarmed Runner".into(),
            hull: HullId::Frigate,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticDrive,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::ManeuveringJet,
                    count: 1,
                },
            ],
        };
        let parts = vec![
            BattleParticipant {
                fleet_id: Some(10),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(slow_dd, 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(20),
                planet_id: None,
                empire_id: 2,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(fast_frigate, 1)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng = ChaCha8Rng::seed_from_u64(7);
        let (replay, survivors) = resolve_battle(2420, 100.0, 100.0, None, &parts, &mut rng);
        let runner_sid = replay
            .initial_stacks
            .iter()
            .find(|s| s.empire_id == 2)
            .unwrap()
            .stack_id;
        let runner_moves = replay
            .events
            .iter()
            .filter(
                |ev| matches!(ev, BattleEvent::Move { stack_id, .. } if *stack_id == runner_sid),
            )
            .count();
        assert_eq!(runner_moves, 7);
        assert!(replay.events.iter().any(|ev| matches!(
            ev,
            BattleEvent::Disengage { stack_id } if *stack_id == runner_sid
        )));
        assert_eq!(
            survivors.fleet_ships.get(&20).and_then(|m| m.get(&2)),
            Some(&1)
        );
    }

    #[test]
    fn rs_regenerates_ten_percent_shields_per_round() {
        let tech = TechLevels::new(10, 10, 10, 10, 10, 10);
        let rs_ship = ShipDesign {
            id: 1,
            name: "Regen Tank".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Laser,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::WolverineShield,
                    count: 2,
                },
            ],
        };
        let weak_ship = ShipDesign {
            id: 2,
            name: "Poke".into(),
            hull: HullId::Scout,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::Laser,
                    count: 1,
                },
            ],
        };
        let mut races = BTreeMap::new();
        let mut rs_race = RaceConfig::default();
        rs_race.lrts.insert(Lrt::Rs);
        races.insert(1, rs_race);
        races.insert(2, RaceConfig::default());

        let parts = vec![
            BattleParticipant {
                fleet_id: Some(1),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(rs_ship, 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(2),
                planet_id: None,
                empire_id: 2,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(weak_ship, 1)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng = ChaCha8Rng::seed_from_u64(42);
        let (replay, survivors) =
            resolve_battle_with_races(2420, 100.0, 100.0, None, &parts, &races, &mut rng);
        assert_eq!(replay.initial_stacks[0].max_shields, 168); // 2 * 60 * 1.40 = 168
        assert_eq!(
            survivors.fleet_ships.get(&1).and_then(|m| m.get(&1)),
            Some(&1)
        );
    }

    #[test]
    fn l1_three_empire_spawn_and_multi_fleet_survivors_do_not_overflow() {
        let tech = TechLevels::new(10, 10, 10, 10, 10, 10);
        let mk_ship = |id: u32, armor: u8| ShipDesign {
            id,
            name: format!("Ship {}", id),
            hull: HullId::Frigate,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Laser,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::Tritanium,
                    count: armor,
                },
            ],
        };
        let d1 = mk_ship(1, 0);
        let mut d_kill = mk_ship(2, 2);
        d_kill.hull = HullId::Cruiser;
        d_kill.slots = vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 1,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::DeltaTorpedo,
                count: 2,
            },
        ];
        let mut races = BTreeMap::new();
        for e in 1..=3 {
            races.insert(e, RaceConfig::default());
        }
        // Three separate 1-ship fleets of Empire 1 sharing identical design 1, plus Empire 2 & Empire 3.
        let parts = vec![
            BattleParticipant {
                fleet_id: Some(10),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(d1.clone(), 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(11),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(d1.clone(), 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(12),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(d1, 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(20),
                planet_id: None,
                empire_id: 2,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(d_kill.clone(), 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(30),
                planet_id: None,
                empire_id: 3,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(d_kill, 1)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng = ChaCha8Rng::seed_from_u64(99);
        let (replay, survivors) =
            resolve_battle_with_races(2415, 50.0, 50.0, None, &parts, &races, &mut rng);
        // 3 empire initial stacks do not share coordinates.
        let coords: BTreeSet<(u8, u8)> = replay
            .initial_stacks
            .iter()
            .map(|s| (s.start_x, s.start_y))
            .collect();
        assert_eq!(coords.len(), replay.initial_stacks.len());
        // None of the three 1-ship Empire 1 fleets can ever exceed 1 surviving ship.
        for fid in [10, 11, 12] {
            let cnt = survivors
                .fleet_ships
                .get(&fid)
                .and_then(|m| m.get(&1))
                .copied()
                .unwrap_or(0);
            assert!(cnt <= 1, "fleet {} overflowed to {} ships", fid, cnt);
        }
    }

    #[test]
    fn kite_battleship_retreats_to_edge_against_equal_speed_beam_cruisers() {
        let emp2_tech = TechLevels::new(11, 16, 13, 13, 10, 10);
        let emp1_tech = TechLevels::new(21, 21, 21, 21, 21, 20);
        let brawler_cruiser = ShipDesign {
            id: 45,
            name: "Cruiser 2441".into(),
            hull: HullId::Cruiser,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::HeavyBlaster,
                    count: 3,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::HeavyBlaster,
                    count: 3,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::Crobmnium,
                    count: 3,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::Crobmnium,
                    count: 3,
                },
                SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::BattleComputer,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::BattleComputer,
                    count: 2,
                },
            ],
        };
        let one_man_team = ShipDesign {
            id: 119,
            name: "One man team".into(),
            hull: HullId::Battleship,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticMizerScoop,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::DoomsdayMissile,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::DoomsdayMissile,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::DoomsdayMissile,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::DoomsdayMissile,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::CompletePhaseShield,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::Valanium,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 7,
                    component: ComponentId::Valanium,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 8,
                    component: ComponentId::BattleNexus,
                    count: 3,
                },
                SlotAssignment {
                    slot_index: 9,
                    component: ComponentId::BeamDeflector,
                    count: 3,
                },
            ],
        };
        let parts = vec![
            BattleParticipant {
                fleet_id: Some(147),
                planet_id: None,
                empire_id: 2,
                tech: emp2_tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(brawler_cruiser, 41)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(1194),
                planet_id: None,
                empire_id: 1,
                tech: emp1_tech,
                battle_plan: BattlePlan {
                    primary: TargetPriority::ArmedShips,
                    secondary: TargetPriority::Any,
                    tactic: BattleTactic::Kite,
                    disengage_round: 4,
                    allow_mine_sweep: true,
                },
                ships: vec![(one_man_team, 2)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng = ChaCha8Rng::seed_from_u64(42);
        let (replay, _) = resolve_battle(2594, 320.8, 529.5, None, &parts, &mut rng);
        let kiter_sid = replay
            .initial_stacks
            .iter()
            .find(|s| s.empire_id == 1)
            .unwrap()
            .stack_id;

        let mut cur_round = 0u8;
        let mut moved_to_8_or_9 = false;
        let mut reached_x9 = false;
        let mut early_beam_shots = 0u32;
        for ev in &replay.events {
            match ev {
                BattleEvent::RoundStart { round } => cur_round = *round,
                BattleEvent::Move { stack_id, to_x, .. } if *stack_id == kiter_sid => {
                    if cur_round >= 2 && *to_x >= 8 {
                        moved_to_8_or_9 = true;
                    }
                    if *to_x == 9 {
                        reached_x9 = true;
                    }
                }
                BattleEvent::FireBeam { attacker, .. }
                    if *attacker != kiter_sid && cur_round <= 5 =>
                {
                    early_beam_shots += 1;
                }
                _ => {}
            }
        }
        assert!(
            moved_to_8_or_9 && reached_x9,
            "kiter should retreat eastward to x=8 and x=9 instead of sitting at x=7"
        );
        assert_eq!(
            early_beam_shots, 0,
            "range-2 equal-speed cruisers should not get beam shots in rounds 1..=5"
        );
    }

    #[test]
    fn faster_kite_cruiser_orbits_perimeter_without_corner_trap() {
        let emp2_tech = TechLevels::new(11, 16, 13, 13, 10, 10);
        let emp1_tech = TechLevels::new(21, 21, 21, 21, 21, 20);
        let brawler_cruiser = ShipDesign {
            id: 45,
            name: "Cruiser 2457".into(),
            hull: HullId::Cruiser,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::RadiatingHydroRam,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::OrganicArmor,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::BattleComputer,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::PhaserBazooka,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::PhaserBazooka,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::BattleComputer,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::OrganicArmor,
                    count: 2,
                },
            ],
        };
        let fast_kiter = ShipDesign {
            id: 201,
            name: "Fast Missile Battleship".into(),
            hull: HullId::Battleship,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticSuperScoop,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::ManeuveringJet,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::CompletePhaseShield,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::DoomsdayMissile,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::DoomsdayMissile,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::ManeuveringJet,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 8,
                    component: ComponentId::Valanium,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 9,
                    component: ComponentId::BattleNexus,
                    count: 3,
                },
            ],
        };
        let parts = vec![
            BattleParticipant {
                fleet_id: Some(1),
                planet_id: None,
                empire_id: 2,
                tech: emp2_tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(brawler_cruiser, 60)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(2),
                planet_id: None,
                empire_id: 1,
                tech: emp1_tech,
                battle_plan: BattlePlan {
                    tactic: BattleTactic::Kite,
                    ..BattlePlan::default()
                },
                ships: vec![(fast_kiter, 1)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng = ChaCha8Rng::seed_from_u64(77);
        let (replay, _) = resolve_battle(2594, 100.0, 100.0, None, &parts, &mut rng);
        let kiter_sid = replay
            .initial_stacks
            .iter()
            .find(|s| s.empire_id == 1)
            .unwrap()
            .stack_id;
        let kiter_snap = replay
            .initial_stacks
            .iter()
            .find(|s| s.stack_id == kiter_sid)
            .unwrap();
        assert!(
            kiter_snap.battle_speed > 1.25,
            "expected speed 1.50, got {}",
            kiter_snap.battle_speed
        );

        let mut kiter_fired_rounds = BTreeSet::new();
        let mut beam_hit_rounds = BTreeSet::new();
        let mut cur_round = 0u8;
        let mut max_round = 0u8;
        for ev in &replay.events {
            match ev {
                BattleEvent::RoundStart { round } => {
                    cur_round = *round;
                    max_round = max_round.max(*round);
                }
                BattleEvent::FireTorpedo { attacker, .. } if *attacker == kiter_sid => {
                    kiter_fired_rounds.insert(cur_round);
                }
                BattleEvent::FireBeam { target, .. } if *target == kiter_sid => {
                    beam_hit_rounds.insert(cur_round);
                }
                _ => {}
            }
        }
        assert_eq!(max_round, 16, "kiter should survive all 16 rounds");
        assert_eq!(
            kiter_fired_rounds.len(),
            16,
            "kiter should stay in missile range across all 16 rounds"
        );
        let safe_rounds = 16usize.saturating_sub(beam_hit_rounds.len());
        assert!(
            safe_rounds >= 10,
            "expected >=10 safe rounds avoiding beam range, got {} (hit rounds={:?})",
            safe_rounds,
            beam_hit_rounds
        );
    }

    #[test]
    fn kite_handles_stationary_starbase_and_short_range_weapons() {
        let tech = TechLevels::new(16, 16, 16, 16, 16, 16);
        let starbase = ShipDesign {
            id: 1,
            name: "Defense SB".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::Laser,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::CompletePhaseShield,
                    count: 4,
                },
            ],
        };
        let torp_kiter = ShipDesign {
            id: 2,
            name: "Torp Kiter".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::DeltaTorpedo,
                    count: 2,
                },
            ],
        };
        let parts_sb = vec![
            BattleParticipant {
                fleet_id: Some(10),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan {
                    primary: TargetPriority::Any,
                    secondary: TargetPriority::Any,
                    tactic: BattleTactic::Kite,
                    ..BattlePlan::default()
                },
                ships: vec![(torp_kiter.clone(), 4)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: None,
                planet_id: Some(99),
                empire_id: 2,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(starbase, 1)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng = ChaCha8Rng::seed_from_u64(5);
        let (replay_sb, _) =
            resolve_battle(2500, 10.0, 10.0, Some("Target".into()), &parts_sb, &mut rng);
        assert!(
            replay_sb
                .events
                .iter()
                .any(|ev| matches!(ev, BattleEvent::FireTorpedo { attacker: 1, .. })),
            "kiter should close to range 5 and bombard Starbase"
        );
        assert!(
            !replay_sb
                .events
                .iter()
                .any(|ev| matches!(ev, BattleEvent::FireBeam { attacker: 2, .. })),
            "kiter should hold at standoff dist > 2 so Range-2 Starbase never fires"
        );

        // Subcase B: Range-2 beam ship on Kite vs Range-5 torpedo ship still closes into beam range
        let short_beam = ShipDesign {
            id: 3,
            name: "Beam Kiter".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::HeavyBlaster,
                    count: 2,
                },
            ],
        };
        let parts_beam = vec![
            BattleParticipant {
                fleet_id: Some(20),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan {
                    tactic: BattleTactic::Kite,
                    ..BattlePlan::default()
                },
                ships: vec![(short_beam, 2)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(21),
                planet_id: None,
                empire_id: 2,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(torp_kiter, 1)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng2 = ChaCha8Rng::seed_from_u64(9);
        let (replay_beam, _) = resolve_battle(2500, 20.0, 20.0, None, &parts_beam, &mut rng2);
        assert!(
            replay_beam
                .events
                .iter()
                .any(|ev| matches!(ev, BattleEvent::FireBeam { attacker: 1, .. })),
            "range-2 Kite ship must still close into dist <= 2 to fire beams"
        );
    }

    #[test]
    fn classic_starbase_spawns_symmetrically_for_side0_defender() {
        let tech = TechLevels::new(6, 6, 6, 6, 6, 6);
        let sb = ShipDesign {
            id: 1,
            name: "Side0 SB".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::Laser,
                count: 4,
            }],
        };
        let dd = ShipDesign {
            id: 2,
            name: "Escort".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Laser,
                    count: 1,
                },
            ],
        };
        let parts = vec![
            BattleParticipant {
                fleet_id: None,
                planet_id: Some(1),
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(sb, 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(10),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(dd.clone(), 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(20),
                planet_id: None,
                empire_id: 2,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(dd, 1)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng = ChaCha8Rng::seed_from_u64(11);
        let (replay, _) = resolve_battle(2420, 50.0, 50.0, Some("Home".into()), &parts, &mut rng);
        let s0_sb = replay
            .initial_stacks
            .iter()
            .find(|s| s.empire_id == 1 && s.design.hull == HullId::OrbitalStarbase)
            .unwrap();
        let s0_escort = replay
            .initial_stacks
            .iter()
            .find(|s| s.empire_id == 1 && s.design.hull == HullId::Destroyer)
            .unwrap();
        let s1_att = replay
            .initial_stacks
            .iter()
            .find(|s| s.empire_id == 2)
            .unwrap();
        assert_eq!((s0_sb.start_x, s0_sb.start_y), (1, 4));
        assert_ne!((s0_escort.start_x, s0_escort.start_y), (1, 4));
        assert_eq!(s1_att.start_x, 8);
    }

    #[test]
    fn classic_three_impulse_movement_and_ssg_order() {
        assert_eq!(
            (1..=4).map(|r| moves_in_round(2, r)).collect::<Vec<_>>(),
            vec![1, 0, 1, 0]
        );
        assert_eq!(
            (1..=4).map(|r| moves_in_round(6, r)).collect::<Vec<_>>(),
            vec![2, 1, 2, 1]
        );
        assert_eq!(
            (1..=4).map(|r| moves_in_round(9, r)).collect::<Vec<_>>(),
            vec![3, 2, 2, 2]
        );
        assert_eq!(
            (1..=4).map(|r| moves_in_round(10, r)).collect::<Vec<_>>(),
            vec![3, 2, 3, 2]
        );
        assert_eq!(moves_in_subphase(6, 1, 0), 0); // impulse 3: needs >=3 moves
        assert_eq!(moves_in_subphase(6, 1, 1), 1); // impulse 2: needs >=2 moves
        assert_eq!(moves_in_subphase(6, 1, 2), 1); // impulse 1: needs >=1 move

        // SSG example: Cruiser (1.50 spd, heavy) vs Frigate (1.00 spd, light).
        // Round 1 moves: Cruiser, Cruiser, Frigate. Round 2 moves: Cruiser, Frigate.
        let tech = TechLevels::new(10, 10, 10, 10, 10, 10);
        let cruiser_exact = ShipDesign {
            id: 1,
            name: "Spd 1.5 CA".into(),
            hull: HullId::Cruiser,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::LongHump6, // ideal warp 6 -> 4q (1.00)
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Overthruster, // +2q -> 6q (1.50), total mass ~115 < 140
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::Laser,
                    count: 2,
                },
            ],
        };
        let frigate_exact = ShipDesign {
            id: 2,
            name: "Spd 1.0 FF".into(),
            hull: HullId::Frigate,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::LongHump6, // ideal warp 6 -> 4q (1.00), light mass
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::Laser,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::MoleSkinShield,
                    count: 1,
                },
            ],
        };
        let parts = vec![
            BattleParticipant {
                fleet_id: Some(1),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan {
                    tactic: BattleTactic::MaximizeDamage,
                    ..BattlePlan::default()
                },
                ships: vec![(cruiser_exact, 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(2),
                planet_id: None,
                empire_id: 2,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(frigate_exact, 1)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng = ChaCha8Rng::seed_from_u64(42);
        let (replay, _) = resolve_battle(2420, 50.0, 50.0, None, &parts, &mut rng);
        assert!(
            (replay.initial_stacks[0].battle_speed - 1.5).abs() < 0.01,
            "Cruiser expected 1.50, got {}",
            replay.initial_stacks[0].battle_speed
        );
        assert!(
            (replay.initial_stacks[1].battle_speed - 1.0).abs() < 0.01,
            "Frigate expected 1.00, got {}",
            replay.initial_stacks[1].battle_speed
        );
        let mut cur_r = 0u8;
        let mut r1_moves = Vec::new();
        let mut r2_moves = Vec::new();
        for ev in &replay.events {
            match ev {
                BattleEvent::RoundStart { round } => cur_r = *round,
                BattleEvent::Move { stack_id, .. } if cur_r == 1 => r1_moves.push(*stack_id),
                BattleEvent::Move { stack_id, .. } if cur_r == 2 => r2_moves.push(*stack_id),
                _ => {}
            }
        }
        assert_eq!(r1_moves, vec![1, 1, 2]);
        assert_eq!(r2_moves, vec![1, 2]);
    }

    #[test]
    fn classic_fire_in_passing_hits_in_range_secondary_when_primary_far() {
        let tech = TechLevels::new(20, 20, 20, 20, 20, 20);
        // Side 0 Destroyer with Range-3 HeavyBlaster, primary=Starbases, secondary=ArmedShips.
        let attacker = ShipDesign {
            id: 1,
            name: "Raider".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::HeavyBlaster,
                    count: 1,
                },
            ],
        };
        // Side 1 Starbase sits at (8,4); Side 1 fast Laser Destroyer closes into range 3 of Side 0 in Round 1!
        let sb = ShipDesign {
            id: 2,
            name: "Far SB".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![SlotAssignment {
                slot_index: 4,
                component: ComponentId::CompletePhaseShield,
                count: 4,
            }],
        };
        let escort = ShipDesign {
            id: 3,
            name: "Escort DD".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticDrive,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Laser,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::Overthruster,
                    count: 1,
                },
            ],
        };
        let parts = vec![
            BattleParticipant {
                fleet_id: Some(10),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan {
                    primary: TargetPriority::Starbases,
                    secondary: TargetPriority::ArmedShips,
                    tactic: BattleTactic::MaximizeDamage,
                    ..BattlePlan::default()
                },
                ships: vec![(attacker, 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: None,
                planet_id: Some(99),
                empire_id: 2,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(sb, 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(20),
                planet_id: None,
                empire_id: 2,
                tech,
                battle_plan: BattlePlan {
                    tactic: BattleTactic::MaximizeDamage,
                    ..BattlePlan::default()
                },
                ships: vec![(escort, 1)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng = ChaCha8Rng::seed_from_u64(13);
        let (replay, _) = resolve_battle(2500, 10.0, 10.0, Some("Target".into()), &parts, &mut rng);
        let sb_sid = replay
            .initial_stacks
            .iter()
            .find(|s| s.design.hull == HullId::OrbitalStarbase)
            .unwrap()
            .stack_id;
        let escort_sid = replay
            .initial_stacks
            .iter()
            .find(|s| s.empire_id == 2 && s.design.hull == HullId::Destroyer)
            .unwrap()
            .stack_id;
        // Round 1: Starbase is still out of Range 3, while Escort has closed within Range 3 -> fires in passing at Escort!
        let mut cur_r = 0u8;
        let mut r1_targets = Vec::new();
        for ev in &replay.events {
            match ev {
                BattleEvent::RoundStart { round } => cur_r = *round,
                BattleEvent::FireBeam {
                    attacker: 1,
                    target,
                    ..
                } if cur_r == 1 => r1_targets.push(*target),
                _ => {}
            }
        }
        assert!(
            r1_targets.contains(&escort_sid) && !r1_targets.contains(&sb_sid),
            "Should fire in passing at in-range Secondary while Primary SB is out of range: {:?}",
            r1_targets
        );
    }

    #[test]
    fn classic_armor_spread_overkill_carryover_and_sb_base_range_falloff() {
        // 1. Exact SSG 702 dmg vs 10 x 550 armor -> 1 kill, remaining 4798 HP (533 each).
        let mut dds = dummy_stack(0, 550, 10);
        let out = apply_stack_damage(&mut dds, 702, false);
        assert_eq!(out.kills, 1);
        assert_eq!(dds.count, 9);
        assert_eq!(dds.total_armor, 4798);
        assert_eq!(dds.total_armor / dds.count, 533);

        // 2. Beam overkill carryover across multiple enemy stacks in the same round.
        let mut s1 = dummy_stack(0, 20, 1);
        let mut s2 = dummy_stack(0, 20, 1);
        s1.stack_id = 10;
        s2.stack_id = 11;
        let (o1, rem1) = apply_stack_damage_inner(&mut s1, 100, false);
        assert_eq!(o1.kills, 1);
        assert_eq!(rem1, 80);
        let (o2, rem2) = apply_stack_damage_inner(&mut s2, rem1, false);
        assert_eq!(o2.kills, 1);
        assert_eq!(rem2, 60);

        // Full battle overkill carryover: 1 Beam Cruiser destroys two separate 1-Scout fleets at dist 1 in Round 1.
        let tech = TechLevels::new(16, 16, 16, 16, 16, 16);
        let scout = ShipDesign {
            id: 1,
            name: "Chaff Scout".into(),
            hull: HullId::Scout,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 1,
            }],
        };
        let heavy_beamer = ShipDesign {
            id: 2,
            name: "Overkiller".into(),
            hull: HullId::Cruiser,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticDrive,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::HeavyBlaster, // 2 x 66 = 132 dmg, dist<=3 -> wipes 2+ 20-HP scouts in 1 volley!
                    count: 2,
                },
            ],
        };
        let scout_b = ShipDesign {
            id: 3,
            ..scout.clone()
        };
        let parts_carry = vec![
            BattleParticipant {
                fleet_id: Some(1),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan {
                    tactic: BattleTactic::MaximizeDamage,
                    ..BattlePlan::default()
                },
                ships: vec![(heavy_beamer, 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(2),
                planet_id: None,
                empire_id: 2,
                tech,
                battle_plan: BattlePlan {
                    tactic: BattleTactic::MaximizeDamage, // stays near center/close range
                    ..BattlePlan::default()
                },
                ships: vec![(scout.clone(), 1), (scout_b, 1)],
                armor_damage: BTreeMap::new(),
            },
        ];
        // Make targets armed (Laser) so they close into range rather than fleeing!
        let mut armed_a = scout.clone();
        armed_a.slots.push(SlotAssignment {
            slot_index: 2,
            component: ComponentId::Laser,
            count: 1,
        });
        let mut armed_b = ShipDesign {
            id: 3,
            ..armed_a.clone()
        };
        armed_b.name = "Target B".into();
        let mut parts_carry = parts_carry;
        parts_carry[1].ships = vec![(armed_a, 1), (armed_b, 1)];
        let mut rng_c = ChaCha8Rng::seed_from_u64(3);
        let (rep_c, surv_c) = resolve_battle(2500, 10.0, 10.0, None, &parts_carry, &mut rng_c);
        assert!(!surv_c.fleet_ships.contains_key(&2));
        let r_end = rep_c
            .events
            .iter()
            .filter(|e| matches!(e, BattleEvent::RoundStart { .. }))
            .count();
        assert!(
            r_end <= 3,
            "Overkill carryover should wipe both chaff stacks quickly, took {} rounds",
            r_end
        );

        // 3. Starbase base-range falloff: Side 0 Laser SB (base 1, SB +1 = 2) at dist 2 deals 10 * 0.80 = 8 (not 9).
        let laser_sb = ShipDesign {
            id: 10,
            name: "Laser SB".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::Laser, // 10 dmg, base_range=1, SB range=2
                count: 1,
            }],
        };
        let dummy_target = ShipDesign {
            id: 11,
            name: "Slow Hulk".into(),
            hull: HullId::Destroyer, // 200 armor
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5, // speed 0.75 or 1.00
                count: 1,
            }],
        };
        let parts_sb = vec![
            BattleParticipant {
                fleet_id: None,
                planet_id: Some(1),
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(laser_sb, 1)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(2),
                planet_id: None,
                empire_id: 2,
                tech,
                battle_plan: BattlePlan {
                    tactic: BattleTactic::MaximizeDamage,
                    ..BattlePlan::default()
                },
                ships: vec![(
                    ShipDesign {
                        slots: vec![
                            SlotAssignment {
                                slot_index: 0,
                                component: ComponentId::TransGalacticDrive, // closes to (2,4) dist 1..=2
                                count: 1,
                            },
                            SlotAssignment {
                                slot_index: 1,
                                component: ComponentId::Laser,
                                count: 1,
                            },
                        ],
                        ..dummy_target
                    },
                    1,
                )],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng_s = ChaCha8Rng::seed_from_u64(19);
        let (rep_s, _) = resolve_battle(2500, 10.0, 10.0, Some("SB".into()), &parts_sb, &mut rng_s);
        let first_sb_beam_dmg = rep_s
            .events
            .iter()
            .find_map(|e| match e {
                BattleEvent::FireBeam {
                    attacker: 1,
                    armor_dmg,
                    ..
                } => Some(*armor_dmg),
                _ => None,
            })
            .expect("SB must fire Laser");
        assert!(
            first_sb_beam_dmg <= 9,
            "SB Laser must apply Classic base-range falloff (<=9 at dist>=1), got {}",
            first_sb_beam_dmg
        );
    }

    #[test]
    fn t1_allies_never_fight_and_two_vs_one_allied_battle_shares_edge_and_winner() {
        let tech = TechLevels::new(6, 6, 6, 6, 6, 6);
        let gunship = ShipDesign {
            id: 10,
            name: "Allied Laser DD".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Laser,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::MoleSkinShield,
                    count: 1,
                },
            ],
        };
        let mut teams: BTreeMap<EmpireId, TeamId> = BTreeMap::new();
        teams.insert(1, 1);
        teams.insert(2, 1);
        teams.insert(3, 3);

        // 1. Allies only -> 0 shots fired, 0 ships lost
        let ally_only = vec![
            BattleParticipant {
                fleet_id: Some(1),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(gunship.clone(), 2)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(2),
                planet_id: None,
                empire_id: 2,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(gunship.clone(), 2)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng_a = ChaCha8Rng::seed_from_u64(42);
        let (rep_a, surv_a) = resolve_battle_with_teams(
            2450,
            50.0,
            50.0,
            None,
            &ally_only,
            &BTreeMap::new(),
            &teams,
            &mut rng_a,
        );
        assert!(
            !rep_a.events.iter().any(|e| matches!(
                e,
                BattleEvent::FireBeam { .. } | BattleEvent::FireTorpedo { .. }
            )),
            "Allied fleets must never fire on each other"
        );
        assert_eq!(
            surv_a.fleet_ships.get(&1).and_then(|m| m.get(&10)),
            Some(&2)
        );
        assert_eq!(
            surv_a.fleet_ships.get(&2).and_then(|m| m.get(&10)),
            Some(&2)
        );

        // 2. 2v1 allied battle -> allies share grid edge x=1, hostile at x=8, team terminates cleanly
        let two_vs_one = vec![
            BattleParticipant {
                fleet_id: Some(101),
                planet_id: None,
                empire_id: 1,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(gunship.clone(), 3)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(102),
                planet_id: None,
                empire_id: 2,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(gunship.clone(), 3)],
                armor_damage: BTreeMap::new(),
            },
            BattleParticipant {
                fleet_id: Some(103),
                planet_id: None,
                empire_id: 3,
                tech,
                battle_plan: BattlePlan::default(),
                ships: vec![(gunship, 1)],
                armor_damage: BTreeMap::new(),
            },
        ];
        let mut rng_b = ChaCha8Rng::seed_from_u64(77);
        let (rep_b, _surv_b) = resolve_battle_with_teams(
            2451,
            50.0,
            50.0,
            None,
            &two_vs_one,
            &BTreeMap::new(),
            &teams,
            &mut rng_b,
        );
        let s1 = rep_b
            .initial_stacks
            .iter()
            .find(|s| s.empire_id == 1)
            .unwrap();
        let s2 = rep_b
            .initial_stacks
            .iter()
            .find(|s| s.empire_id == 2)
            .unwrap();
        let s3 = rep_b
            .initial_stacks
            .iter()
            .find(|s| s.empire_id == 3)
            .unwrap();
        assert_eq!(s1.start_x, 1);
        assert_eq!(s2.start_x, 1);
        assert_ne!(
            s1.start_y, s2.start_y,
            "Allies should spread cleanly on the same edge"
        );
        assert_eq!(s3.start_x, 8);
        assert!(
            matches!(rep_b.winner_empire, Some(1) | Some(2)),
            "Expected winning team empire 1 or 2, got {:?}",
            rep_b.winner_empire
        );
        // Ensure neither ally ever targeted the other
        for ev in &rep_b.events {
            if let BattleEvent::FireBeam {
                attacker, target, ..
            } = ev
            {
                assert!(
                    !((*attacker == s1.stack_id && *target == s2.stack_id)
                        || (*attacker == s2.stack_id && *target == s1.stack_id)),
                    "Allies must never shoot each other in 2v1 battle"
                );
            }
        }
    }
}
