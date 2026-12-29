use crate::ai_common::{is_hostile_empire, seen_design_is_hostile};
use crate::ai_profile::AiProfile;
use sim_core::rules::{
    component_spec, component_trait_req, compute_design_stats_for_race, hull_spec, hull_trait_req,
    trait_req_satisfied, validate_design_strict_for_race, ComponentKind,
};
use sim_core::state::{
    AiDifficulty, ComponentId, DesignId, Empire, HullId, Lrt, PlayerView, Prt, ShipDesign,
    SlotAssignment, SlotType, TechCostMod, TechField,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct SeenThreatProfile {
    pub enemy_beams: u32,
    pub enemy_torps: u32,
    pub enemy_shields: u32,
    pub enemy_armor: u32,
    pub enemy_has_cloak: bool,
    pub enemy_has_packets: bool,
}

fn accumulate_seen_design_threat(emp: &Empire, d: &ShipDesign, prof: &mut SeenThreatProfile) {
    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
    prof.enemy_shields += st.shields;
    prof.enemy_armor += st.armor;
    if !st.is_starbase && st.cloak_pts > 0 {
        prof.enemy_has_cloak = true;
    }
    for w in &st.weapons {
        if w.is_torpedo {
            prof.enemy_torps += w.count;
        } else {
            prof.enemy_beams += w.count;
        }
    }
}

pub fn analyze_seen_threats(emp: &Empire, enable_counter: bool) -> SeenThreatProfile {
    let mut prof = SeenThreatProfile::default();
    if !enable_counter {
        return prof;
    }
    for d in emp.seen_designs.values() {
        accumulate_seen_design_threat(emp, d, &mut prof);
    }
    prof
}

/// Fog-honest threat analyzer that also detects cloak/theft activity from `PlayerView` logs.
pub fn analyze_seen_threats_from_view(
    view: &PlayerView,
    enable_counter: bool,
) -> SeenThreatProfile {
    let mut prof = SeenThreatProfile::default();
    if !enable_counter {
        return prof;
    }
    for (key, d) in &view.empire.seen_designs {
        if seen_design_is_hostile(view, key) {
            accumulate_seen_design_threat(&view.empire, d, &mut prof);
        }
    }
    if view.log_history.iter().rev().take(24).any(|e| {
        matches!(
            e.event,
            sim_core::state::TurnEvent::StealthRaidersStoleCargo { .. }
        )
    }) {
        prof.enemy_has_cloak = true;
    }
    if view
        .visible_packets
        .iter()
        .any(|pk| is_hostile_empire(view, pk.owner))
        || view.log_history.iter().rev().take(24).any(|e| {
            matches!(
                e.event,
                sim_core::state::TurnEvent::PacketStruckOwnPlanet { .. }
            )
        })
    {
        prof.enemy_has_packets = true;
    }
    prof
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StarbaseRole {
    LightHub,
    Fortress,
    ArmedDock,
    PacketCatcher,
}

/// PRT & LRT weighted research selector with `TechCostMod` awareness.
pub fn choose_research_field_t2(emp: &Empire, year: u32) -> TechField {
    choose_research_field_t2_for_profile(emp, year, AiDifficulty::Hard)
}

/// Difficulty-aware weighted research selector (Expert prioritizes Battleship Con 13 + high Weapons).
pub fn choose_research_field_t2_for_profile(
    emp: &Empire,
    year: u32,
    difficulty: AiDifficulty,
) -> TechField {
    choose_research_field_t2_with_threats(emp, year, difficulty, false)
}

pub fn choose_research_field_t2_with_threats(
    emp: &Empire,
    year: u32,
    difficulty: AiDifficulty,
    enemy_has_packets: bool,
) -> TechField {
    choose_research_field_t2_with_tuning(
        emp,
        year,
        difficulty,
        enemy_has_packets,
        &crate::ai_profile::AiTuningOverrides::default(),
    )
}

pub fn choose_research_field_t2_with_tuning(
    emp: &Empire,
    year: u32,
    difficulty: AiDifficulty,
    enemy_has_packets: bool,
    tuning: &crate::ai_profile::AiTuningOverrides,
) -> TechField {
    choose_research_field_t2_full(emp, year, difficulty, enemy_has_packets, false, tuning)
}

pub fn choose_research_field_t2_full(
    emp: &Empire,
    year: u32,
    difficulty: AiDifficulty,
    enemy_has_packets: bool,
    enemy_has_cloak: bool,
    tuning: &crate::ai_profile::AiTuningOverrides,
) -> TechField {
    let mut best_f = TechField::Weapons;
    let mut best_score = i32::MIN;
    let has_gr = emp.race.has_lrt(Lrt::Gr);

    for f in TechField::ALL {
        let lvl = emp.tech.get(f) as i32;
        if lvl >= 26 {
            continue;
        }
        let mut score = 110 - lvl * 5;

        // PRT signature doctrine priorities
        score += match (emp.race.prt, f) {
            (Prt::Ca, TechField::Biotechnology) if lvl < 14 => 28,
            (Prt::Ca, TechField::Propulsion) if lvl < 8 => 14,
            (Prt::Ca, TechField::Weapons) if lvl < 12 => 22,
            (Prt::Ca, TechField::Weapons) if lvl < 16 => 18,
            (Prt::Ca, TechField::Weapons) => 12,
            (Prt::Ss, TechField::Electronics) if lvl < 12 => 28,
            (Prt::Ss, TechField::Weapons) => 12,
            (Prt::It, TechField::Propulsion) if lvl < 12 => 24,
            (Prt::It, TechField::Construction) if lvl < 12 => 22,
            (Prt::It, TechField::Weapons) if lvl < 12 => 26,
            (Prt::It, TechField::Weapons) if lvl < 18 => 20,
            (Prt::It, TechField::Weapons) => 12,
            (Prt::It, TechField::Biotechnology) if lvl >= 7 => -14,
            (Prt::Sd, TechField::Weapons) if lvl < 12 => 18,
            (Prt::Sd, TechField::Weapons) if lvl < 16 => 16,
            (Prt::Sd, TechField::Weapons) => 12,
            (Prt::Sd, TechField::Construction) if lvl < 13 => 15,
            (Prt::Sd, TechField::Propulsion) if lvl < 10 => 18,
            (Prt::Sd, TechField::Biotechnology) if lvl < 8 => 16,
            (Prt::Wm, TechField::Weapons) => 30,
            (Prt::Wm, TechField::Propulsion) => 15,
            (Prt::Wm, TechField::Construction) => 14,
            (Prt::Ar, TechField::Construction) if lvl < 2 => 69,
            (Prt::Ar, TechField::Electronics) if lvl < 1 => 74,
            (Prt::Ar, TechField::Propulsion) if lvl < 1 => 56,
            (Prt::Ar, TechField::Energy) if lvl < 10 => 36,
            (Prt::Ar, TechField::Energy) if lvl < 16 => 28,
            (Prt::Ar, TechField::Energy) if lvl < 22 => 26,
            (Prt::Ar, TechField::Energy) => 22,
            (Prt::Ar, TechField::Construction) if lvl < 13 => 30,
            (Prt::Ar, TechField::Construction) if lvl < 18 => 24,
            (Prt::Ar, TechField::Construction) if lvl < 20 => 8,
            (Prt::Ar, TechField::Construction) => 0,
            (Prt::Ar, TechField::Weapons) if lvl < 6 => 20,
            (Prt::Ar, TechField::Weapons) if lvl < 16 => 32,
            (Prt::Ar, TechField::Weapons) if lvl < 24 => 34,
            (Prt::Ar, TechField::Weapons) => 20,
            (Prt::Ar, TechField::Electronics) if lvl < 4 => 38,
            (Prt::Ar, TechField::Electronics) if lvl < 11 => 34,
            (Prt::Ar, TechField::Electronics) if emp.tech.weapons < 24 || emp.tech.energy < 22 => {
                -20
            }
            (Prt::Ar, TechField::Electronics) if lvl < 19 => 8,
            (Prt::Ar, TechField::Electronics) => 0,
            (Prt::Ar, TechField::Propulsion)
                if lvl < 9 && emp.tech.construction >= 9 && emp.tech.weapons >= 10 =>
            {
                32
            }
            (Prt::Ar, TechField::Propulsion) if lvl < 12 => 14,
            (Prt::Ar, TechField::Propulsion) => 2,
            (Prt::Ar, TechField::Biotechnology)
                if emp.tech.weapons < 24 || emp.tech.energy < 24 || emp.tech.construction < 18 =>
            {
                -40
            }
            (Prt::Pp, TechField::Energy) if lvl < 11 => 20,
            (Prt::Pp, TechField::Energy) => 4,
            (Prt::Pp, TechField::Weapons) if lvl < 16 => 24,
            (Prt::Pp, TechField::Weapons) if lvl < 20 => 18,
            (Prt::Pp, TechField::Weapons) => 12,
            (Prt::Pp, TechField::Construction) if lvl < 14 => 20,
            (Prt::Pp, TechField::Construction) => 10,
            (Prt::Pp, TechField::Electronics) if lvl < 12 => 12,
            (Prt::Pp, TechField::Propulsion) if lvl < 11 => 14,
            (Prt::He, TechField::Weapons) if lvl < 16 => 26,
            (Prt::He, TechField::Weapons) => 18,
            (Prt::He, TechField::Construction) if lvl < 14 => 18,
            (Prt::He, TechField::Construction) => 10,
            (Prt::He, TechField::Propulsion) if lvl < 12 => 24,
            (Prt::He, TechField::Propulsion) => 8,
            (Prt::He, TechField::Energy) if lvl < 10 => 10,
            (Prt::He, TechField::Energy) if lvl < 16 => 16,
            (Prt::He, TechField::Energy) => 6,
            (Prt::He, TechField::Electronics) if lvl < 11 => 18,
            (Prt::He, TechField::Electronics) => 12,
            (Prt::He, TechField::Biotechnology) if lvl < 7 => -2,
            (Prt::He, TechField::Biotechnology) => -12,
            (Prt::Is, TechField::Electronics) if enemy_has_cloak && lvl < 14 => 40,
            (Prt::Is, TechField::Weapons) if lvl < 18 => 24,
            (Prt::Is, TechField::Weapons) => 14,
            (Prt::Is, TechField::Construction) if lvl < 13 => 24,
            (Prt::Is, TechField::Construction) => 2,
            (Prt::Is, TechField::Energy) if lvl < 14 => 14,
            (Prt::Is, TechField::Energy) => 0,
            (Prt::Is, TechField::Biotechnology) if lvl >= 7 => -16,
            (Prt::Joat, TechField::Weapons) if lvl < 16 => 20,
            (Prt::Joat, TechField::Weapons) => 14,
            (Prt::Joat, TechField::Construction) if lvl < 13 => 16,
            (Prt::Joat, TechField::Propulsion) if lvl < 12 => 16,
            (Prt::Joat, TechField::Energy) if lvl < 10 => 14,
            (Prt::Joat, TechField::Electronics) if lvl < 10 => 10,
            _ => 0,
        };

        // Universal strategic breakpoints (early Prop 5 engines, Con 3-9 hulls, Weap 6 weapons, En 5)
        if f == TechField::Propulsion && lvl < 5 {
            score += 14;
        }
        if f == TechField::Construction && (2..=9).contains(&lvl) {
            score += 14;
        }
        if f == TechField::Weapons && lvl < 6 {
            score += 12;
        }
        if f == TechField::Energy && lvl < 5 && emp.tech.construction >= 2 {
            score += 8;
        }

        let midgame_expensive_bio_unlock = emp.race.prt != Prt::Ar
            && emp.race.tech_cost_mod(TechField::Biotechnology) == TechCostMod::Expensive
            && ((emp.tech.biotechnology < 3
                && emp.tech.weapons >= 8
                && emp.tech.propulsion >= 7
                && emp.tech.construction >= 9
                && emp.tech.energy >= 6)
                || (emp.tech.biotechnology < 4
                    && emp.tech.weapons >= 13
                    && emp.tech.energy >= 11
                    && emp.tech.construction >= 13));
        let skip_expensive_bio = f == TechField::Biotechnology
            && if emp.race.prt == Prt::Ar {
                emp.tech.weapons < 24 || emp.tech.energy < 24 || emp.tech.construction < 18
            } else {
                emp.race.tech_cost_mod(TechField::Biotechnology) == TechCostMod::Expensive
                    && !matches!(emp.race.prt, Prt::Ca | Prt::He | Prt::Sd)
                    && !midgame_expensive_bio_unlock
                    && (emp.tech.weapons < 18 || emp.tech.energy < 18 || emp.tech.construction < 16)
            };

        if difficulty == AiDifficulty::Expert {
            if f == TechField::Construction && lvl < 8 {
                score += 10;
            }
            if f == TechField::Weapons && lvl < 12 {
                score += 8;
            } else if f == TechField::Weapons && lvl < 16 {
                score += 5;
            }
            if f == TechField::Propulsion && lvl < 7 {
                score += 6;
            }
            if f == TechField::Propulsion
                && ((lvl < 6 && emp.tech.weapons >= 9) || (lvl < 8 && emp.tech.weapons >= 13))
            {
                score += 10;
            }
            if (f == TechField::Energy || f == TechField::Electronics)
                && emp.tech.construction >= 5
                && lvl < 4
            {
                score += 6;
            }
            if lvl < 6 && !skip_expensive_bio {
                score += 6 - lvl;
            }
            if enemy_has_packets && f == TechField::Energy {
                let target_drv_e = if emp.race.prt == Prt::Pp { 4 } else { 7 };
                if lvl < target_drv_e {
                    score += 30;
                } else if lvl == target_drv_e {
                    score += 10;
                }
            }
        }

        // TechCostMod awareness
        match emp
            .race
            .tech_costs
            .get(&f)
            .copied()
            .unwrap_or(TechCostMod::Normal)
        {
            TechCostMod::Cheap => score += 9,
            TechCostMod::Normal => {}
            TechCostMod::Expensive => {
                // Avoid dumping primary RP into Expensive fields (especially useless Expensive Bio)
                // while Cheap/Normal military & economic fields are still scaling.
                if skip_expensive_bio {
                    score -= 55;
                } else if has_gr || lvl >= 4 {
                    score -= 14;
                }
            }
        }

        // Deterministic periodic tie-break so needed fields eventually progress cleanly
        if !skip_expensive_bio && year.is_multiple_of(7) && lvl + 2 < emp.tech.weapons as i32 {
            score += 10;
        }

        // Optional runtime tuning biases (default 0 when None)
        score += match f {
            TechField::Energy => tuning.energy_tech_bias.unwrap_or(0),
            TechField::Weapons => tuning.weapons_tech_bias.unwrap_or(0),
            TechField::Propulsion => tuning.propulsion_tech_bias.unwrap_or(0),
            TechField::Construction => tuning.construction_tech_bias.unwrap_or(0),
            TechField::Electronics => tuning.electronics_tech_bias.unwrap_or(0),
            TechField::Biotechnology => tuning.bio_tech_bias.unwrap_or(0),
        };

        if score > best_score {
            best_score = score;
            best_f = f;
        }
    }
    best_f
}

pub fn component_unlocked_any(emp: &Empire, cid: ComponentId, allowed_types: &[SlotType]) -> bool {
    if sim_core::rules::is_mystery_trader_component(cid) {
        return false;
    }
    let spec = component_spec(cid);
    if !allowed_types.iter().any(|t| spec.allowed_slots.contains(t)) {
        return false;
    }
    if !emp.tech.meets(&spec.req_tech) {
        return false;
    }
    trait_req_satisfied(&component_trait_req(cid), &emp.race).is_ok()
}

pub fn component_unlocked(emp: &Empire, cid: ComponentId, slot_type: SlotType) -> bool {
    component_unlocked_any(emp, cid, &[slot_type])
}

pub fn hull_unlocked(emp: &Empire, hull: HullId) -> bool {
    let hs = hull_spec(hull);
    if emp.tech.construction < hs.req_construction {
        return false;
    }
    trait_req_satisfied(&hull_trait_req(hull), &emp.race).is_ok()
}

pub fn best_engine_for(emp: &Empire, is_combat: bool) -> ComponentId {
    best_engine_for_map(emp, is_combat, 800.0)
}

pub fn best_engine_for_map(emp: &Empire, is_combat: bool, map_width: f32) -> ComponentId {
    best_engine_for_role(emp, is_combat, map_width, true)
}

fn best_engine_for_role(
    emp: &Empire,
    is_combat: bool,
    map_width: f32,
    allow_radiating: bool,
) -> ComponentId {
    let prefer_cheap_warp = emp.race.has_lrt(Lrt::Ce) && emp.tech.propulsion < 7;
    let ife = emp.race.has_lrt(Lrt::Ife);
    let large_map = map_width >= 1200.0;
    let mut best = (i32::MIN, ComponentId::QuickJump5);

    for &cid in &ComponentId::ALL {
        if cid == ComponentId::SettlersDelight || !component_unlocked(emp, cid, SlotType::Engine) {
            continue;
        }
        let spec = component_spec(cid);
        if let ComponentKind::Engine {
            ideal_warp,
            free_warp,
            is_ramscoop,
            is_radiating,
            ..
        } = spec.kind
        {
            if is_radiating && !allow_radiating {
                continue;
            }
            let mut sc = ideal_warp as i32 * if large_map { 26 } else { 22 }
                + free_warp as i32 * if large_map { 14 } else { 10 };
            if is_ramscoop {
                sc += if large_map {
                    if is_combat {
                        32
                    } else {
                        48
                    }
                } else if is_combat {
                    14
                } else {
                    24
                };
                if !is_combat && emp.race.prt == Prt::Ar {
                    sc += 16;
                }
            }
            if cid == ComponentId::FuelMizer && (ife || large_map) {
                sc += if ife { 28 } else { 18 };
            }
            if prefer_cheap_warp && ideal_warp > 6 {
                sc -= 18;
            }
            sc -= (spec.cost.resources as i32) / 5;
            if sc > best.0 {
                best = (sc, cid);
            }
        }
    }
    best.1
}

fn best_weapon_for(
    emp: &Empire,
    allowed_types: &[SlotType],
    threats: &SeenThreatProfile,
    prefer_beam: bool,
    allow_sapper: bool,
    is_starbase: bool,
) -> Option<ComponentId> {
    best_weapon_for_kind(
        emp,
        allowed_types,
        threats,
        prefer_beam,
        allow_sapper,
        is_starbase,
        false,
    )
}

fn best_unlocked_computer_bonus(emp: &Empire, is_starbase: bool) -> f32 {
    let mut best_acc = 0.0f32;
    for &cid in &ComponentId::ALL {
        if !component_unlocked_any(emp, cid, &[SlotType::Electrical, SlotType::General]) {
            continue;
        }
        if let ComponentKind::Computer { accuracy_bonus, .. } = component_spec(cid).kind {
            if accuracy_bonus > best_acc {
                best_acc = accuracy_bonus;
            }
        }
    }
    if best_acc <= 0.0 {
        return 0.0;
    }
    let slots = if is_starbase { 3 } else { 2 };
    1.0 - (1.0 - best_acc).powi(slots)
}

fn best_weapon_for_kind(
    emp: &Empire,
    allowed_types: &[SlotType],
    threats: &SeenThreatProfile,
    prefer_beam: bool,
    allow_sapper: bool,
    is_starbase: bool,
    strict_kind: bool,
) -> Option<ComponentId> {
    let heavy_shields = threats.enemy_shields > threats.enemy_armor.max(1);
    let comp_bonus = best_unlocked_computer_bonus(emp, is_starbase);
    let mut best: Option<(i32, ComponentId)> = None;
    for &cid in &ComponentId::ALL {
        if !component_unlocked_any(emp, cid, allowed_types) {
            continue;
        }
        let spec = component_spec(cid);
        let sc = match spec.kind {
            ComponentKind::Beam {
                range,
                damage,
                initiative,
                is_gatling,
                is_sapper,
            } => {
                if (is_sapper && !allow_sapper) || (strict_kind && !prefer_beam) {
                    continue;
                }
                if emp.race.prt == Prt::Ar
                    && is_starbase
                    && prefer_beam
                    && emp.tech.weapons >= 10
                    && range < 3
                {
                    continue;
                }
                let eff_range = range + if is_starbase { 1 } else { 0 };
                let mut s = damage as i32 * 2 + eff_range as i32 * 14 + initiative as i32 * 3;
                // Range-0 point-blank weapons cannot fire against kiting opponents at >=Range 1,
                // and immobile starbases must never mount range-0 (eff_range 1) Blackjack/Blunderbuss.
                if eff_range == 0 || (is_starbase && eff_range <= 1) {
                    s = (damage as i32) / 4 - 200;
                } else if is_starbase && eff_range == 2 && emp.tech.weapons >= 8 {
                    s -= 95;
                } else if !is_starbase && !prefer_beam && eff_range == 1 && emp.tech.weapons >= 6 {
                    // Range-1 beams (e.g., GatlingLaser, MyopicDisruptor) get kited by Range-4/6 missiles.
                    s -= 95;
                }
                if is_gatling {
                    s += if is_starbase { 20 } else { 15 };
                }
                if is_sapper {
                    s += if heavy_shields { 48 } else { 15 };
                }
                if prefer_beam {
                    s += 90;
                }
                s - (spec.cost.resources as i32) / 4
            }
            ComponentKind::Torpedo {
                range,
                damage,
                accuracy,
                initiative,
                is_capital_missile,
            } => {
                if strict_kind && prefer_beam {
                    continue;
                }
                let eff_range = range + if is_starbase { 1 } else { 0 };
                // Account for unlocked Computers (BattleComputer/SuperComputer/BattleNexus) and
                // Capital Missile 2x armor damage (~1.45x blended vs shields+armor).
                let eff_acc = (1.0 - (1.0 - accuracy) * (1.0 - comp_bonus)).clamp(accuracy, 0.95);
                let cap_mult = if is_capital_missile { 1.45 } else { 1.0 };
                let eff_dmg = (damage as f32 * eff_acc * cap_mult) as i32;
                let mut s = eff_dmg * 2 + eff_range as i32 * 22 + initiative as i32 * 2;
                if !prefer_beam {
                    s += 24;
                }
                s - (spec.cost.resources as i32) / 4
            }
            _ => continue,
        };
        if best.is_none_or(|b| sc > b.0) {
            best = Some((sc, cid));
        }
    }
    best.map(|(_, id)| id)
}

fn best_defense_for_slot(
    emp: &Empire,
    allowed_types: &[SlotType],
    is_starbase: bool,
    prefer_shield: bool,
    prefer_armor: bool,
) -> Option<ComponentId> {
    let rs = emp.race.has_lrt(Lrt::Rs);
    let mut best_pref: Option<(i32, ComponentId)> = None;
    let mut best_any: Option<(i32, ComponentId)> = None;
    for &cid in &ComponentId::ALL {
        if !component_unlocked_any(emp, cid, allowed_types) {
            continue;
        }
        let spec = component_spec(cid);
        let (has_shield, has_armor, sc) = match spec.kind {
            ComponentKind::Shield { shields } => {
                let mult = if rs || prefer_shield {
                    18
                } else if prefer_armor {
                    4
                } else {
                    11
                };
                (
                    true,
                    false,
                    shields as i32 * mult - (spec.cost.resources as i32) / 3,
                )
            }
            ComponentKind::Armor { armor } => {
                let sc = if is_starbase || rs || prefer_shield {
                    armor as i32 * 4 - (spec.cost.resources as i32) / 3
                } else if prefer_armor {
                    armor as i32 * 16 - (spec.cost.resources as i32) / 3
                } else {
                    armor as i32 * 11 - (spec.cost.resources as i32) / 3
                };
                (false, true, sc)
            }
            ComponentKind::ArmorWithCloak { armor, cloak_pts } => {
                let bonus = if emp.race.prt == Prt::Ss {
                    cloak_pts as i32
                } else {
                    cloak_pts as i32 / 3
                };
                let mult = if is_starbase || rs || prefer_shield {
                    4
                } else if prefer_armor {
                    16
                } else {
                    11
                };
                (
                    false,
                    true,
                    armor as i32 * mult + bonus - (spec.cost.resources as i32) / 3,
                )
            }
            ComponentKind::Sharmor { shields, armor } => {
                let sh_m = if rs || prefer_shield { 18 } else { 12 };
                let ar_m = if prefer_armor { 14 } else { 10 };
                (
                    true,
                    true,
                    shields as i32 * sh_m + armor as i32 * ar_m - (spec.cost.resources as i32) / 3,
                )
            }
            ComponentKind::ShieldWithCloak { shields, cloak_pts } => {
                let bonus = if emp.race.prt == Prt::Ss {
                    cloak_pts as i32
                } else {
                    cloak_pts as i32 / 3
                };
                let mult = if prefer_shield {
                    18
                } else if prefer_armor {
                    4
                } else {
                    11
                };
                (true, false, shields as i32 * mult + bonus)
            }
            _ => continue,
        };
        if best_any.is_none_or(|b| sc > b.0) {
            best_any = Some((sc, cid));
        }
        let matches_pref = (prefer_shield && !prefer_armor && has_shield)
            || (prefer_armor && !prefer_shield && has_armor);
        if matches_pref && best_pref.is_none_or(|b| sc > b.0) {
            best_pref = Some((sc, cid));
        }
    }
    best_pref.or(best_any).map(|(_, id)| id)
}

fn best_defense_for(
    emp: &Empire,
    allowed_types: &[SlotType],
    is_starbase: bool,
    prefer_shield: bool,
) -> Option<ComponentId> {
    best_defense_for_slot(emp, allowed_types, is_starbase, prefer_shield, false)
}

fn best_elec_for(
    emp: &Empire,
    allowed_types: &[SlotType],
    threats: &SeenThreatProfile,
    want_scanner: bool,
    want_beam_comp: bool,
    allow_tachyon: bool,
) -> Option<ComponentId> {
    let want_jam = threats.enemy_torps > threats.enemy_beams;
    let want_deflect = threats.enemy_beams >= threats.enemy_torps && threats.enemy_beams > 0;
    let is_ss = emp.race.prt == Prt::Ss;
    let is_nas = emp.race.has_lrt(Lrt::Nas);
    let mut best: Option<(i32, ComponentId)> = None;

    for &cid in &ComponentId::ALL {
        if !component_unlocked_any(emp, cid, allowed_types) {
            continue;
        }
        let spec = component_spec(cid);
        let sc = match spec.kind {
            ComponentKind::ScannerWithStealAndCloak {
                normal_range,
                pen_range,
                cloak_pts,
                steal_cargo: _,
                steal_planet: _,
            } => {
                if !want_scanner {
                    continue;
                }
                let nr = if is_nas {
                    normal_range * 2.0
                } else {
                    normal_range
                };
                let mut s = (nr as i32) / 3 + (pen_range as i32) * 2;
                // Bonus for pen-scanning / cloaked SS scanners (Chameleon / RobberBaron), not 0-pen PickPocket.
                if is_ss && (cloak_pts > 0 || pen_range > 0.0) {
                    s += 95;
                }
                if threats.enemy_has_cloak {
                    s += 30;
                }
                s
            }
            ComponentKind::Scanner {
                normal_range,
                pen_range,
            } => {
                if !want_scanner {
                    continue;
                }
                let nr = if is_nas {
                    normal_range * 2.0
                } else {
                    normal_range
                };
                (nr as i32) / 3 + (pen_range as i32) * 2
            }
            ComponentKind::Jammer { jammer_pct } => {
                if want_scanner {
                    continue;
                }
                let j = (jammer_pct * 100.0) as i32;
                if want_jam {
                    j * 2
                } else {
                    j
                }
            }
            ComponentKind::Deflector { damage_reduction } => {
                if want_scanner {
                    continue;
                }
                let d = (damage_reduction * 100.0) as i32;
                if want_deflect {
                    d * 5
                } else {
                    d * 2
                }
            }
            ComponentKind::Computer {
                accuracy_bonus,
                initiative_bonus,
            } => {
                if want_scanner {
                    continue;
                }
                if want_beam_comp {
                    initiative_bonus as i32 * 10
                } else {
                    ((accuracy_bonus * 100.0) as i32) * 3 + initiative_bonus as i32 * 8
                }
            }
            ComponentKind::Capacitor { beam_mult_bonus } => {
                if want_scanner {
                    continue;
                }
                let b = (beam_mult_bonus * 100.0) as i32;
                if want_beam_comp {
                    b * 12
                } else {
                    b * 2
                }
            }
            ComponentKind::CapacitorWithInit {
                beam_mult_bonus,
                initiative_bonus,
            } => {
                if want_scanner {
                    continue;
                }
                let b = (beam_mult_bonus * 100.0) as i32;
                (if want_beam_comp { b * 12 } else { b * 3 })
                    + initiative_bonus as i32 * if want_beam_comp { 12 } else { 10 }
            }
            ComponentKind::TachyonDetector => {
                if !allow_tachyon {
                    continue;
                }
                if threats.enemy_has_cloak {
                    150
                } else {
                    15
                }
            }
            ComponentKind::Thruster {
                speed_quarters_bonus,
            } => speed_quarters_bonus as i32 * 18,
            _ => continue,
        };
        if best.is_none_or(|b| sc > b.0) {
            best = Some((sc, cid));
        }
    }
    best.map(|(_, id)| id)
}

fn stargate_tier_score(max_mass: u32, max_range: u32) -> i32 {
    let unlim_bonus = if max_mass >= 10_000 { 450 } else { 0 };
    unlim_bonus + (max_mass.min(1000) as i32) / 5 + (max_range.min(5000) as i32) / 10
}

fn best_orbital_for(
    emp: &Empire,
    allowed_types: &[SlotType],
    idx: usize,
    force_driver_first: bool,
) -> Option<ComponentId> {
    let driver_first = emp.race.prt == Prt::Pp || (emp.race.prt != Prt::It && force_driver_first);
    let mut best_driver: Option<(i32, ComponentId)> = None;
    let mut best_gate: Option<(i32, ComponentId)> = None;
    for &cid in &ComponentId::ALL {
        if !component_unlocked_any(emp, cid, allowed_types) {
            continue;
        }
        match component_spec(cid).kind {
            ComponentKind::MassDriver { warp_rating } => {
                let sc = warp_rating as i32 * 20;
                if best_driver.is_none_or(|b| sc > b.0) {
                    best_driver = Some((sc, cid));
                }
            }
            ComponentKind::Stargate {
                max_mass,
                max_range,
            } => {
                let sc = stargate_tier_score(max_mass, max_range);
                if best_gate.is_none_or(|b| sc > b.0) {
                    best_gate = Some((sc, cid));
                }
            }
            _ => {}
        }
    }
    if idx == 0 {
        if driver_first {
            best_driver.or(best_gate).map(|(_, id)| id)
        } else {
            best_gate.or(best_driver).map(|(_, id)| id)
        }
    } else if idx == 1 {
        // Never duplicate an identical Stargate or MassDriver across both Orbital slots.
        if driver_first && best_driver.is_some() {
            best_gate.map(|(_, id)| id)
        } else if !driver_first && best_gate.is_some() {
            best_driver.map(|(_, id)| id)
        } else {
            None
        }
    } else {
        None
    }
}

pub(crate) fn build_starbase_design_t2(
    emp: &Empire,
    hull: HullId,
    role: StarbaseRole,
    threats: &SeenThreatProfile,
    force_driver_first: bool,
    name: String,
) -> Option<ShipDesign> {
    let hs = hull_spec(hull);
    if !hs.is_starbase || !hull_unlocked(emp, hull) {
        return None;
    }
    let is_ar = emp.race.prt == Prt::Ar;
    let mut slots = Vec::new();
    let mut weapon_slot_num = 0usize;
    let mut sa_slot_num = 0usize;
    let mut elec_slot_num = 0usize;
    let mut orbital_idx = 0usize;
    let mut has_tachyon = false;

    let sb_has_torp = best_weapon_for(emp, &[SlotType::Weapon], threats, false, false, true)
        .is_some_and(|id| matches!(component_spec(id).kind, ComponentKind::Torpedo { .. }));
    let total_elec_slots = hs
        .slots
        .iter()
        .filter(|s| s.slot_type == SlotType::Electrical)
        .count();

    let fortress_slot_cap = |max_c: u8| -> u8 {
        let tier: u8 = if is_ar {
            // Keep AR Fortress starbases Ironium-affordable so habitats actually upgrade to citadels.
            if emp.tech.weapons < 8 {
                4
            } else if emp.tech.weapons < 15 {
                8
            } else {
                12
            }
        } else if emp.tech.weapons < 8 {
            4
        } else if emp.tech.weapons < 13 {
            8
        } else if emp.tech.weapons < 18 {
            12
        } else {
            16
        };
        let scaled = if max_c > 16 && !is_ar {
            tier.saturating_mul(2)
        } else {
            tier
        };
        scaled.min(max_c)
    };

    for (slot_idx, def) in hs.slots.iter().enumerate() {
        match def.slot_type {
            SlotType::Weapon => {
                weapon_slot_num += 1;
                let (comp, cnt) = match role {
                    StarbaseRole::PacketCatcher => (None, 0),
                    StarbaseRole::LightHub => {
                        if weapon_slot_num > 1 {
                            (None, 0)
                        } else {
                            let w_cnt = if is_ar {
                                match hull {
                                    HullId::DeathStar => 16u8,
                                    HullId::UltraStation => 12u8,
                                    _ => 8u8,
                                }
                            } else {
                                4u8
                            };
                            (
                                best_weapon_for(
                                    emp,
                                    def.allowed_types,
                                    threats,
                                    false,
                                    false,
                                    true,
                                ),
                                w_cnt.min(def.max_count),
                            )
                        }
                    }
                    StarbaseRole::ArmedDock => {
                        if weapon_slot_num > 1 {
                            (None, 0)
                        } else {
                            let ar_zero_fe_beam = is_ar && emp.tech.weapons >= 8;
                            let w_cnt = if is_ar { 12u8 } else { 8u8 };
                            (
                                if ar_zero_fe_beam {
                                    best_weapon_for_kind(
                                        emp,
                                        def.allowed_types,
                                        threats,
                                        true,
                                        false,
                                        true,
                                        true,
                                    )
                                } else {
                                    None
                                }
                                .or_else(|| {
                                    best_weapon_for(
                                        emp,
                                        def.allowed_types,
                                        threats,
                                        ar_zero_fe_beam,
                                        false,
                                        true,
                                    )
                                }),
                                w_cnt.min(def.max_count),
                            )
                        }
                    }
                    StarbaseRole::Fortress => {
                        // AR Fortress starbases mount 2 long-range Missile/Torpedo slots (SB range 6-7, outranging
                        // all kiting fleets at 0.4x AR SB cost: ~401 Fe on UltraStation at W12) and 0-Fe Range-4
                        // Beams on remaining slots; other PRTs keep 50/50 alternating Beams & Torpedoes.
                        let use_beam = if is_ar && emp.tech.weapons >= 10 {
                            weapon_slot_num > 2
                        } else {
                            weapon_slot_num % 2 == 1
                        };
                        (
                            best_weapon_for_kind(
                                emp,
                                def.allowed_types,
                                threats,
                                use_beam,
                                false,
                                true,
                                true,
                            )
                            .or_else(|| {
                                best_weapon_for(
                                    emp,
                                    def.allowed_types,
                                    threats,
                                    use_beam,
                                    false,
                                    true,
                                )
                            }),
                            fortress_slot_cap(def.max_count),
                        )
                    }
                };
                if let Some(cid) = comp {
                    if cnt > 0 {
                        slots.push(SlotAssignment {
                            slot_index: slot_idx,
                            component: cid,
                            count: cnt,
                        });
                    }
                }
            }
            SlotType::Shield | SlotType::Armor => {
                sa_slot_num += 1;
                let (comp, cnt) = match role {
                    StarbaseRole::PacketCatcher => (None, 0),
                    StarbaseRole::LightHub => {
                        if sa_slot_num > 1 {
                            (None, 0)
                        } else {
                            let s_cnt = if is_ar {
                                match hull {
                                    HullId::DeathStar => 20u8,
                                    HullId::UltraStation => 14u8,
                                    _ => 10u8,
                                }
                            } else {
                                4u8
                            };
                            (
                                best_defense_for_slot(emp, def.allowed_types, true, true, false),
                                s_cnt.min(def.max_count),
                            )
                        }
                    }
                    StarbaseRole::ArmedDock => {
                        if sa_slot_num > 1 {
                            (None, 0)
                        } else {
                            let s_cnt = if is_ar { 12u8 } else { 8u8 };
                            (
                                best_defense_for_slot(emp, def.allowed_types, true, true, false),
                                s_cnt.min(def.max_count),
                            )
                        }
                    }
                    StarbaseRole::Fortress => (
                        best_defense_for_slot(emp, def.allowed_types, true, true, false),
                        fortress_slot_cap(def.max_count),
                    ),
                };
                if let Some(cid) = comp {
                    if cnt > 0 {
                        slots.push(SlotAssignment {
                            slot_index: slot_idx,
                            component: cid,
                            count: cnt,
                        });
                    }
                }
            }
            SlotType::Electrical | SlotType::Scanner => {
                elec_slot_num += 1;
                let comp = match role {
                    StarbaseRole::PacketCatcher => None,
                    StarbaseRole::LightHub => {
                        let allow_tach = emp.race.prt == Prt::Is
                            && !has_tachyon
                            && elec_slot_num == total_elec_slots;
                        let picked = if is_ar && elec_slot_num == 1 {
                            best_elec_for(
                                emp,
                                def.allowed_types,
                                threats,
                                false,
                                !sb_has_torp,
                                false,
                            )
                        } else if allow_tach
                            && threats.enemy_has_cloak
                            && component_unlocked_any(
                                emp,
                                ComponentId::TachyonDetector,
                                def.allowed_types,
                            )
                        {
                            Some(ComponentId::TachyonDetector)
                        } else {
                            None
                        };
                        if picked == Some(ComponentId::TachyonDetector) {
                            has_tachyon = true;
                        }
                        picked
                    }
                    StarbaseRole::ArmedDock => {
                        if elec_slot_num == 1 {
                            let ar_beam = is_ar && emp.tech.weapons >= 8;
                            best_elec_for(
                                emp,
                                def.allowed_types,
                                threats,
                                false,
                                ar_beam || !sb_has_torp,
                                false,
                            )
                        } else {
                            None
                        }
                    }
                    StarbaseRole::Fortress => {
                        let allow_tach = !has_tachyon && elec_slot_num == total_elec_slots;
                        let picked = if allow_tach
                            && threats.enemy_has_cloak
                            && component_unlocked_any(
                                emp,
                                ComponentId::TachyonDetector,
                                def.allowed_types,
                            ) {
                            Some(ComponentId::TachyonDetector)
                        } else {
                            let want_beam_comp = if is_ar && emp.tech.weapons >= 10 {
                                let ar_fort_has_torp = slots.iter().any(|s| {
                                    matches!(
                                        component_spec(s.component).kind,
                                        ComponentKind::Torpedo { .. }
                                    )
                                });
                                if ar_fort_has_torp {
                                    elec_slot_num.is_multiple_of(2)
                                } else {
                                    true
                                }
                            } else {
                                !sb_has_torp
                            };
                            best_elec_for(
                                emp,
                                def.allowed_types,
                                threats,
                                false,
                                want_beam_comp,
                                allow_tach,
                            )
                        };
                        if picked == Some(ComponentId::TachyonDetector) {
                            has_tachyon = true;
                        }
                        picked
                    }
                };
                if let Some(cid) = comp {
                    slots.push(SlotAssignment {
                        slot_index: slot_idx,
                        component: cid,
                        count: def.max_count,
                    });
                }
            }
            SlotType::Orbital => {
                let comp = match role {
                    StarbaseRole::ArmedDock => None,
                    StarbaseRole::PacketCatcher => {
                        if orbital_idx == 0 {
                            orbital_idx += 1;
                            if is_ar
                                && component_unlocked_any(
                                    emp,
                                    ComponentId::MassDriver5,
                                    def.allowed_types,
                                )
                            {
                                Some(ComponentId::MassDriver5)
                            } else {
                                best_orbital_for(emp, def.allowed_types, 0, true).filter(|&cid| {
                                    matches!(
                                        component_spec(cid).kind,
                                        ComponentKind::MassDriver { .. }
                                    )
                                })
                            }
                        } else {
                            None
                        }
                    }
                    StarbaseRole::LightHub | StarbaseRole::Fortress => {
                        if is_ar && role == StarbaseRole::LightHub {
                            // Equip AR LightHub with 1 cheap Stargate (~20 Fe after SB+ISB discount)
                            // for instant 1-turn fleet defense & staging, plus cheap MassDriver5 in slot 2.
                            let c = if orbital_idx == 0 {
                                best_orbital_for(emp, def.allowed_types, 0, false).filter(|&cid| {
                                    matches!(
                                        component_spec(cid).kind,
                                        ComponentKind::Stargate { .. }
                                    )
                                })
                            } else if orbital_idx == 1
                                && component_unlocked_any(
                                    emp,
                                    ComponentId::MassDriver5,
                                    def.allowed_types,
                                )
                            {
                                Some(ComponentId::MassDriver5)
                            } else {
                                None
                            };
                            orbital_idx += 1;
                            c
                        } else {
                            let c = best_orbital_for(
                                emp,
                                def.allowed_types,
                                orbital_idx,
                                force_driver_first,
                            );
                            orbital_idx += 1;
                            c
                        }
                    }
                };
                if let Some(cid) = comp {
                    slots.push(SlotAssignment {
                        slot_index: slot_idx,
                        component: cid,
                        count: def.max_count,
                    });
                }
            }
            _ => {}
        }
    }

    if role == StarbaseRole::PacketCatcher
        && !slots.iter().any(|s| {
            matches!(
                component_spec(s.component).kind,
                ComponentKind::MassDriver { .. }
            )
        })
    {
        return None;
    }

    let design = ShipDesign {
        id: 0,
        name,
        hull,
        slots,
    };
    if validate_design_strict_for_race(&design, &emp.tech, &emp.race).is_ok() {
        Some(design)
    } else {
        None
    }
}

pub fn build_warship_design_t2(
    emp: &Empire,
    hull: HullId,
    threats: &SeenThreatProfile,
    name: String,
) -> Option<ShipDesign> {
    build_warship_design_t2_with_map(emp, hull, threats, 800.0, name)
}

pub fn build_warship_design_t2_with_map(
    emp: &Empire,
    hull: HullId,
    threats: &SeenThreatProfile,
    map_width: f32,
    name: String,
) -> Option<ShipDesign> {
    build_warship_design_t2_inner(emp, hull, threats, map_width, false, false, name)
}

fn build_warship_design_t2_inner(
    emp: &Empire,
    hull: HullId,
    threats: &SeenThreatProfile,
    map_width: f32,
    expert_mode: bool,
    allow_wm_torp_counter: bool,
    name: String,
) -> Option<ShipDesign> {
    if !hull_unlocked(emp, hull) {
        return None;
    }
    let hs = hull_spec(hull);
    if hs.is_starbase {
        return build_starbase_design_t2(emp, hull, StarbaseRole::Fortress, threats, false, name);
    }
    let engine = best_engine_for_map(emp, true, map_width);
    // On Expert, never force short-range beams against Range-4/5 Torpedo fleets.
    // On Hard+ WM capital hulls (req_con >= 9), flip to Torpedo siege counters vs heavy shields/torps.
    let wm_torp_counter = emp.race.prt == Prt::Wm
        && allow_wm_torp_counter
        && hs.req_construction >= 9
        && emp.tech.propulsion >= 4
        && (threats.enemy_shields > threats.enemy_armor || threats.enemy_torps > 0);
    let prefer_beam = hull == HullId::Frigate
        || (emp.race.prt == Prt::Wm && !wm_torp_counter)
        || (!expert_mode && emp.tech.weapons >= 6 && threats.enemy_torps > threats.enemy_beams);
    // Match Electrical/General synergy (Capacitors vs Computers) to the weapon type actually picked
    // for this hull rather than only `prefer_beam` so pure-beam Battleships mount Capacitors, not BattleNexus.
    let actual_weapon_is_beam = if wm_torp_counter {
        false
    } else {
        best_weapon_for(
            emp,
            &[SlotType::Weapon, SlotType::General],
            threats,
            prefer_beam,
            false,
            false,
        )
        .is_some_and(|cid| matches!(component_spec(cid).kind, ComponentKind::Beam { .. }))
    };
    let elec_want_beam = prefer_beam || actual_weapon_is_beam;
    let force_driver_first = false;
    let mut slots = Vec::new();
    let mut weapon_slot_num = 0usize;
    let mut sa_slot_num = 0usize;
    let mut has_shield_slot = false;
    let mut has_armor_slot = false;
    let mut elec_slot_num = 0usize;
    let mut has_tachyon = false;
    let mut has_computer = false;
    let mut has_pen_scan = false;
    let mut orbital_idx = 0usize;
    let mut general_slot_num = 0usize;
    let dedicated_weapon_slots = hs
        .slots
        .iter()
        .filter(|s| s.slot_type == SlotType::Weapon)
        .count();
    let total_general_slots = hs
        .slots
        .iter()
        .filter(|s| s.slot_type == SlotType::General)
        .count();
    let total_sa_slots = hs
        .slots
        .iter()
        .filter(|s| matches!(s.slot_type, SlotType::Shield | SlotType::Armor))
        .count();
    let weapon_general_quota = if dedicated_weapon_slots == 0 && !hs.is_starbase {
        if total_general_slots >= 8 {
            6
        } else if total_general_slots >= 5 {
            3
        } else if total_general_slots >= 2 {
            2
        } else {
            1
        }
    } else {
        0
    };
    let all_general_warship = dedicated_weapon_slots == 0 && total_sa_slots == 0 && !hs.is_starbase;
    let elec_general_quota: usize = if all_general_warship {
        if elec_want_beam && total_general_slots >= 7 {
            2
        } else {
            1
        }
    } else {
        0
    };
    let mut elec_general_used = 0usize;
    let total_elec_slots = hs
        .slots
        .iter()
        .filter(|s| s.slot_type == SlotType::Electrical)
        .count();
    let total_scan_slots = hs
        .slots
        .iter()
        .filter(|s| s.slot_type == SlotType::Scanner)
        .count();

    for (slot_idx, def) in hs.slots.iter().enumerate() {
        let comp = match def.slot_type {
            SlotType::Engine => Some(engine),
            SlotType::Weapon => {
                weapon_slot_num += 1;
                let use_beam = if hs.is_starbase {
                    weapon_slot_num % 2 == 1 || prefer_beam
                } else {
                    prefer_beam
                };
                // Never poison main Cruisers or Starbases with 0-armor-dmg PulsedSappers (Support DD owns sappers).
                let allow_sapper = false;
                if wm_torp_counter && !use_beam {
                    best_weapon_for_kind(emp, def.allowed_types, threats, false, false, false, true)
                        .or_else(|| {
                            best_weapon_for(
                                emp,
                                def.allowed_types,
                                threats,
                                use_beam,
                                allow_sapper,
                                false,
                            )
                        })
                } else {
                    best_weapon_for(
                        emp,
                        def.allowed_types,
                        threats,
                        use_beam,
                        allow_sapper,
                        false,
                    )
                }
            }
            SlotType::Armor => {
                sa_slot_num += 1;
                has_armor_slot = true;
                best_defense_for_slot(emp, def.allowed_types, hs.is_starbase, false, true)
            }
            SlotType::Shield => {
                sa_slot_num += 1;
                if !hs.is_starbase
                    && !has_computer
                    && total_elec_slots == 0
                    && def.allowed_types.contains(&SlotType::Electrical)
                {
                    // Mount a Computer in the first Shield/Electrical slot (gives initiative for beams
                    // and accuracy for torpedoes) while keeping subsequent SA slots for Armor/Shields.
                    let elec = best_elec_for(emp, def.allowed_types, threats, false, false, false);
                    if let Some(cid) = elec {
                        if matches!(
                            component_spec(cid).kind,
                            ComponentKind::Computer { .. }
                                | ComponentKind::Capacitor { .. }
                                | ComponentKind::CapacitorWithInit { .. }
                        ) {
                            has_computer = true;
                        }
                        Some(cid)
                    } else {
                        best_defense_for_slot(emp, def.allowed_types, hs.is_starbase, true, false)
                    }
                } else {
                    let (want_sh, want_ar) = if hs.is_starbase
                        || emp.race.has_lrt(Lrt::Rs)
                        || !def.allowed_types.contains(&SlotType::Armor)
                    {
                        (true, false)
                    } else if total_sa_slots >= 2 {
                        if sa_slot_num == 1 || !has_armor_slot {
                            (false, true)
                        } else if !has_shield_slot {
                            (true, false)
                        } else {
                            (
                                sa_slot_num.is_multiple_of(2),
                                !sa_slot_num.is_multiple_of(2),
                            )
                        }
                    } else {
                        (false, false)
                    };
                    let picked = best_defense_for_slot(
                        emp,
                        def.allowed_types,
                        hs.is_starbase,
                        want_sh,
                        want_ar,
                    );
                    if let Some(cid) = picked {
                        match component_spec(cid).kind {
                            ComponentKind::Shield { .. }
                            | ComponentKind::ShieldWithCloak { .. } => {
                                has_shield_slot = true;
                            }
                            ComponentKind::Armor { .. } | ComponentKind::ArmorWithCloak { .. } => {
                                has_armor_slot = true;
                            }
                            ComponentKind::Sharmor { .. } => {
                                has_shield_slot = true;
                                has_armor_slot = true;
                            }
                            _ => {}
                        }
                    }
                    picked
                }
            }
            SlotType::Scanner => {
                let picked =
                    best_elec_for(emp, def.allowed_types, threats, true, prefer_beam, false)
                        .or_else(|| {
                            if def.allowed_types.contains(&SlotType::Electrical) {
                                best_elec_for(
                                    emp,
                                    def.allowed_types,
                                    threats,
                                    false,
                                    elec_want_beam,
                                    false,
                                )
                            } else {
                                None
                            }
                        });
                if let Some(cid) = picked {
                    let pen = match component_spec(cid).kind {
                        ComponentKind::Scanner { pen_range, .. }
                        | ComponentKind::ScannerWithStealAndCloak { pen_range, .. } => pen_range,
                        _ => 0.0,
                    };
                    if pen > 0.0 {
                        has_pen_scan = true;
                    }
                }
                picked
            }
            SlotType::Electrical => {
                elec_slot_num += 1;
                let allow_tach = !has_tachyon
                    && ((hs.is_starbase && elec_slot_num == total_elec_slots)
                        || (threats.enemy_has_cloak
                            && total_elec_slots >= 2
                            && elec_slot_num == total_elec_slots));
                let picked = if hs.is_starbase
                    && allow_tach
                    && threats.enemy_has_cloak
                    && component_unlocked_any(emp, ComponentId::TachyonDetector, def.allowed_types)
                {
                    Some(ComponentId::TachyonDetector)
                } else {
                    // Pair slot #1 Computer (first-strike initiative) with slot #2+ Capacitors on beam ships.
                    let want_cap_here = elec_want_beam && has_computer;
                    best_elec_for(
                        emp,
                        def.allowed_types,
                        threats,
                        false,
                        want_cap_here,
                        allow_tach,
                    )
                };
                if let Some(cid) = picked {
                    if cid == ComponentId::TachyonDetector {
                        has_tachyon = true;
                    }
                    if matches!(component_spec(cid).kind, ComponentKind::Computer { .. }) {
                        has_computer = true;
                    }
                }
                picked
            }
            SlotType::General => {
                general_slot_num += 1;
                let want_pen_scanner = emp.race.prt == Prt::Ss
                    && !hs.is_starbase
                    && total_scan_slots == 0
                    && !has_pen_scan;
                let pick_defense_balanced = || {
                    let (want_sh, want_ar) = if emp.race.has_lrt(Lrt::Rs) || !has_shield_slot {
                        (true, false)
                    } else if !has_armor_slot {
                        (false, true)
                    } else {
                        (
                            sa_slot_num.is_multiple_of(2),
                            !sa_slot_num.is_multiple_of(2),
                        )
                    };
                    best_defense_for_slot(emp, def.allowed_types, hs.is_starbase, want_sh, want_ar)
                };
                let pick_utility_or_weapon = |want_scan: bool| {
                    best_elec_for(
                        emp,
                        def.allowed_types,
                        threats,
                        want_scan,
                        elec_want_beam && has_computer,
                        !has_tachyon && !hs.is_starbase && total_elec_slots >= 2,
                    )
                    .or_else(pick_defense_balanced)
                    .or_else(|| {
                        best_weapon_for(emp, def.allowed_types, threats, prefer_beam, false, false)
                    })
                };
                let picked = if general_slot_num <= weapon_general_quota {
                    best_weapon_for(emp, def.allowed_types, threats, prefer_beam, false, false)
                        .or_else(|| pick_utility_or_weapon(false))
                } else if all_general_warship {
                    let remaining_general = total_general_slots.saturating_sub(general_slot_num);
                    let elec_needed = elec_general_quota.saturating_sub(elec_general_used);
                    let need_elec_now = elec_needed > 0
                        && (def.max_count == 1
                            || (has_shield_slot && has_armor_slot)
                            || remaining_general < elec_needed);
                    if need_elec_now {
                        elec_general_used += 1;
                        best_elec_for(
                            emp,
                            def.allowed_types,
                            threats,
                            want_pen_scanner,
                            elec_want_beam && has_computer,
                            !has_tachyon && elec_general_quota >= 2,
                        )
                        .or_else(pick_defense_balanced)
                    } else {
                        pick_defense_balanced().or_else(|| pick_utility_or_weapon(want_pen_scanner))
                    }
                } else {
                    let c = pick_utility_or_weapon(want_pen_scanner);
                    if want_pen_scanner && c.is_some() {
                        c
                    } else if want_pen_scanner {
                        pick_utility_or_weapon(false)
                    } else {
                        c
                    }
                };
                if let Some(cid) = picked {
                    match component_spec(cid).kind {
                        ComponentKind::Scanner { pen_range, .. }
                        | ComponentKind::ScannerWithStealAndCloak { pen_range, .. }
                            if pen_range > 0.0 =>
                        {
                            has_pen_scan = true;
                        }
                        ComponentKind::Computer { .. } => {
                            has_computer = true;
                        }
                        ComponentKind::Shield { .. } | ComponentKind::ShieldWithCloak { .. } => {
                            has_shield_slot = true;
                            sa_slot_num += 1;
                        }
                        ComponentKind::Armor { .. } | ComponentKind::ArmorWithCloak { .. } => {
                            has_armor_slot = true;
                            sa_slot_num += 1;
                        }
                        ComponentKind::Sharmor { .. } => {
                            has_shield_slot = true;
                            has_armor_slot = true;
                            sa_slot_num += 1;
                        }
                        _ => {}
                    }
                }
                picked
            }
            SlotType::Orbital => {
                let c = best_orbital_for(emp, def.allowed_types, orbital_idx, force_driver_first);
                orbital_idx += 1;
                c
            }
            SlotType::Bomb => best_bomb_for(emp),
            SlotType::Mechanical => [
                ComponentId::Overthruster,
                ComponentId::ManeuveringJet,
                ComponentId::BeamDeflector,
            ]
            .into_iter()
            .find(|&cid| component_unlocked_any(emp, cid, def.allowed_types)),
            SlotType::MineLayer => {
                if def.allowed_types.contains(&SlotType::Electrical) {
                    best_elec_for(
                        emp,
                        def.allowed_types,
                        threats,
                        false,
                        elec_want_beam,
                        false,
                    )
                } else if def.allowed_types.contains(&SlotType::Mechanical) {
                    [
                        ComponentId::Overthruster,
                        ComponentId::ManeuveringJet,
                        ComponentId::BeamDeflector,
                    ]
                    .into_iter()
                    .find(|&cid| component_unlocked_any(emp, cid, def.allowed_types))
                } else {
                    None
                }
            }
            SlotType::Mining => None,
        };
        if let Some(cid) = comp {
            slots.push(SlotAssignment {
                slot_index: slot_idx,
                component: cid,
                count: def.max_count,
            });
        }
    }

    let design = ShipDesign {
        id: 0,
        name,
        hull,
        slots,
    };
    if validate_design_strict_for_race(&design, &emp.tech, &emp.race).is_ok() {
        Some(design)
    } else {
        None
    }
}

fn best_bomb_for(emp: &Empire) -> Option<ComponentId> {
    let mut best: Option<(i32, ComponentId)> = None;
    for &cid in &ComponentId::ALL {
        if !component_unlocked(emp, cid, SlotType::Bomb) {
            continue;
        }
        if let ComponentKind::Bomb {
            bomb_power,
            inst_power,
            is_smart,
            retro_terraform: _,
        } = component_spec(cid).kind
        {
            if bomb_power == 0 && inst_power == 0 {
                continue;
            }
            let sc = bomb_power as i32 * 4 + inst_power as i32 + if is_smart { 80 } else { 0 };
            if best.is_none_or(|b| sc > b.0) {
                best = Some((sc, cid));
            }
        }
    }
    best.map(|(_, id)| id)
}

fn build_utility_design_t2(
    emp: &Empire,
    hull: HullId,
    role: &str,
    map_width: f32,
    name: String,
) -> Option<ShipDesign> {
    if !hull_unlocked(emp, hull) {
        return None;
    }
    let hs = hull_spec(hull);
    // Allow RadiatingHydroRam for miners/bombers, never for colonizers or passenger freighters.
    let allow_radiating = !matches!(role, "colonizer" | "freighter");
    let base_engine = best_engine_for_role(emp, false, map_width, allow_radiating);
    let engine = if hull == HullId::MiniColonyShip
        && component_unlocked(emp, ComponentId::SettlersDelight, SlotType::Engine)
    {
        let (base_ideal, base_ram) = match component_spec(base_engine).kind {
            ComponentKind::Engine {
                ideal_warp,
                is_ramscoop,
                ..
            } => (ideal_warp, is_ramscoop),
            _ => (1, false),
        };
        if base_ram && base_ideal >= 7 {
            base_engine
        } else {
            ComponentId::SettlersDelight
        }
    } else {
        base_engine
    };
    let mut slots = Vec::new();
    let mut has_steal_scanner = false;
    let mut raider_general_idx = 0usize;
    for (slot_idx, def) in hs.slots.iter().enumerate() {
        let comp = match def.slot_type {
            SlotType::Engine => Some(engine),
            SlotType::Bomb => best_bomb_for(emp),
            SlotType::Mining => match role {
                "adjuster" => {
                    component_unlocked_any(emp, ComponentId::OrbitalAdjuster, def.allowed_types)
                        .then_some(ComponentId::OrbitalAdjuster)
                }
                _ => best_miner_part(emp, def.allowed_types),
            },
            SlotType::General => match role {
                "scout" => best_fuel_part(emp, def.allowed_types),
                "raider" => {
                    if !has_steal_scanner {
                        let sc = best_steal_scanner(emp, def.allowed_types);
                        if sc.is_some() {
                            has_steal_scanner = true;
                        }
                        sc
                    } else {
                        raider_general_idx += 1;
                        if raider_general_idx == 1 {
                            best_cargo_pod(emp, def.allowed_types)
                                .or_else(|| best_cloak_for(emp, def.allowed_types))
                        } else {
                            best_cloak_for(emp, def.allowed_types)
                                .or_else(|| best_cargo_pod(emp, def.allowed_types))
                        }
                    }
                }
                _ => None,
            },
            SlotType::Scanner => match role {
                "raider" => {
                    let sc = best_steal_scanner(emp, def.allowed_types);
                    if sc.is_some() {
                        has_steal_scanner = true;
                    }
                    sc
                }
                "scout" => best_non_steal_scanner(emp, def.allowed_types),
                "freighter" => best_cargo_pod(emp, def.allowed_types)
                    .or_else(|| best_non_steal_scanner(emp, def.allowed_types)),
                "tanker" => best_fuel_part(emp, def.allowed_types)
                    .or_else(|| best_non_steal_scanner(emp, def.allowed_types)),
                _ => best_elec_for(
                    emp,
                    def.allowed_types,
                    &SeenThreatProfile::default(),
                    true,
                    false,
                    false,
                ),
            },
            SlotType::Electrical => match role {
                "bomber" | "raider" => {
                    // Unarmed bombers & raiders want Cloaks (SS) / Jammers / Thrusters, never BattleNexus.
                    let cloak = if emp.race.prt == Prt::Ss || role == "raider" {
                        best_cloak_for(emp, def.allowed_types)
                    } else {
                        None
                    };
                    cloak.or_else(|| {
                        [
                            ComponentId::Jammer50,
                            ComponentId::Jammer30,
                            ComponentId::Jammer20,
                            ComponentId::Jammer10,
                            ComponentId::Overthruster,
                            ComponentId::ManeuveringJet,
                        ]
                        .into_iter()
                        .find(|&cid| component_unlocked_any(emp, cid, def.allowed_types))
                    })
                }
                _ => best_elec_for(
                    emp,
                    def.allowed_types,
                    &SeenThreatProfile::default(),
                    false,
                    false,
                    false,
                ),
            },
            SlotType::Shield | SlotType::Armor => {
                if role == "raider" && emp.race.prt == Prt::Ss {
                    [ComponentId::ShadowShield, ComponentId::DepletedNeutronium]
                        .into_iter()
                        .find(|&cid| component_unlocked_any(emp, cid, def.allowed_types))
                        .or_else(|| {
                            best_defense_for_slot(emp, def.allowed_types, false, false, false)
                        })
                } else {
                    best_defense_for_slot(emp, def.allowed_types, false, false, false)
                }
            }
            SlotType::Mechanical => {
                if role == "freighter" {
                    best_cargo_pod(emp, def.allowed_types)
                } else if role == "tanker" {
                    best_fuel_part(emp, def.allowed_types)
                } else if role == "colonizer" {
                    if emp.race.prt == Prt::Ar {
                        Some(ComponentId::OrbitalConstructionModule)
                    } else {
                        Some(ComponentId::ColonyModule)
                    }
                } else {
                    None
                }
            }
            SlotType::MineLayer if role == "minelayer" => {
                best_mine_dispenser(emp, def.allowed_types)
            }
            SlotType::MineLayer => None,
            SlotType::Weapon => best_weapon_for(
                emp,
                def.allowed_types,
                &SeenThreatProfile::default(),
                true,
                false,
                false,
            ),
            _ => None,
        };
        if let Some(cid) = comp {
            let cnt = if role == "adjuster" && cid == ComponentId::OrbitalAdjuster {
                1
            } else {
                def.max_count
            };
            slots.push(SlotAssignment {
                slot_index: slot_idx,
                component: cid,
                count: cnt,
            });
        }
    }

    let design = ShipDesign {
        id: 0,
        name,
        hull,
        slots,
    };
    if validate_design_strict_for_race(&design, &emp.tech, &emp.race).is_ok() {
        let st = compute_design_stats_for_race(&design, &emp.tech, &emp.race);
        let role_ok = match role {
            "miner" => st.mining_rate > 0,
            "adjuster" => st.terraform_rate > 0,
            "minelayer" => !st.mine_layers.is_empty(),
            "raider" => st.steal_cargo,
            "bomber" => st.bomb_power > 0 || st.bomb_smart_pop > 0,
            "tanker" => st.fuel_capacity >= 700 && st.fuel_gen_per_year > 0,
            _ => true,
        };
        if role_ok {
            Some(design)
        } else {
            None
        }
    } else {
        None
    }
}

fn best_miner_part(emp: &Empire, allowed_types: &[SlotType]) -> Option<ComponentId> {
    let mut best: Option<(u32, ComponentId)> = None;
    for &cid in &ComponentId::ALL {
        if !component_unlocked_any(emp, cid, allowed_types) {
            continue;
        }
        if let ComponentKind::Miner { mining_rate } = component_spec(cid).kind {
            let rank = if emp.race.prt == Prt::Ar && cid == ComponentId::RoboUltraMiner {
                mining_rate + 4
            } else {
                mining_rate
            };
            if best.is_none_or(|b| rank > b.0) {
                best = Some((rank, cid));
            }
        }
    }
    best.map(|(_, id)| id)
}

fn best_cargo_pod(emp: &Empire, allowed_types: &[SlotType]) -> Option<ComponentId> {
    let mut best: Option<(u32, ComponentId)> = None;
    for &cid in &ComponentId::ALL {
        if !component_unlocked_any(emp, cid, allowed_types) {
            continue;
        }
        if let ComponentKind::Cargo { capacity } = component_spec(cid).kind {
            if best.is_none_or(|b| capacity > b.0) {
                best = Some((capacity, cid));
            }
        }
    }
    best.map(|(_, id)| id)
}

fn best_fuel_part(emp: &Empire, allowed_types: &[SlotType]) -> Option<ComponentId> {
    let mut best: Option<(i32, ComponentId)> = None;
    for &cid in &ComponentId::ALL {
        if !component_unlocked_any(emp, cid, allowed_types) {
            continue;
        }
        let sc = match component_spec(cid).kind {
            ComponentKind::FuelGenerator {
                capacity,
                fuel_gen_per_year,
            } => capacity as i32 + fuel_gen_per_year as i32 * 20,
            ComponentKind::FuelTank { capacity } => capacity as i32,
            _ => continue,
        };
        if best.is_none_or(|b| sc > b.0) {
            best = Some((sc, cid));
        }
    }
    best.map(|(_, id)| id)
}

fn best_mine_dispenser(emp: &Empire, allowed_types: &[SlotType]) -> Option<ComponentId> {
    let mut best: Option<(i32, ComponentId)> = None;
    for &cid in &ComponentId::ALL {
        if !component_unlocked_any(emp, cid, allowed_types) {
            continue;
        }
        if let ComponentKind::MineLayer {
            mines_per_year,
            mine_type,
        } = component_spec(cid).kind
        {
            let type_bonus = if matches!(mine_type, sim_core::state::MineType::SpeedTrap) {
                40
            } else if matches!(mine_type, sim_core::state::MineType::Heavy) {
                25
            } else {
                0
            };
            let sc = mines_per_year as i32 + type_bonus;
            if best.is_none_or(|b| sc > b.0) {
                best = Some((sc, cid));
            }
        }
    }
    best.map(|(_, id)| id)
}

fn best_steal_scanner(emp: &Empire, allowed_types: &[SlotType]) -> Option<ComponentId> {
    [
        ComponentId::RobberBaronScanner,
        ComponentId::PickPocketScanner,
    ]
    .into_iter()
    .find(|&cid| component_unlocked_any(emp, cid, allowed_types))
}

/// The strongest cloak for an unarmed design (raiders and bombers are the only callers).
fn best_cloak_for(emp: &Empire, allowed_types: &[SlotType]) -> Option<ComponentId> {
    let mut best: Option<(u32, ComponentId)> = None;
    for &cid in &ComponentId::ALL {
        if !component_unlocked_any(emp, cid, allowed_types) {
            continue;
        }
        if let ComponentKind::Cloak { cloak_pts, .. } = component_spec(cid).kind {
            if best.is_none_or(|b| cloak_pts > b.0) {
                best = Some((cloak_pts, cid));
            }
        }
    }
    best.map(|(_, id)| id)
}

fn best_non_steal_scanner(emp: &Empire, allowed_types: &[SlotType]) -> Option<ComponentId> {
    let is_nas = emp.race.has_lrt(Lrt::Nas);
    let mut best: Option<(i32, ComponentId)> = None;
    for &cid in &ComponentId::ALL {
        if !component_unlocked_any(emp, cid, allowed_types) {
            continue;
        }
        let sc = match component_spec(cid).kind {
            ComponentKind::Scanner {
                normal_range,
                pen_range,
            } => {
                let nr = if is_nas {
                    normal_range * 2.0
                } else {
                    normal_range
                };
                (nr as i32) / 3 + (pen_range as i32) * 2
            }
            ComponentKind::ScannerWithStealAndCloak {
                normal_range,
                pen_range,
                cloak_pts,
                steal_cargo: false,
                ..
            } => {
                let nr = if is_nas {
                    normal_range * 2.0
                } else {
                    normal_range
                };
                (nr as i32) / 3 + (pen_range as i32) * 2 + (cloak_pts as i32)
            }
            _ => continue,
        };
        if best.is_none_or(|b| sc > b.0) {
            best = Some((sc, cid));
        }
    }
    best.map(|(_, id)| id)
}

fn primary_weapon_and_engine(d: &ShipDesign) -> (Option<ComponentId>, Option<ComponentId>) {
    let mut eng = None;
    let mut weap = None;
    for s in &d.slots {
        if s.count == 0 {
            continue;
        }
        match component_spec(s.component).kind {
            ComponentKind::Engine { .. } if eng.is_none() => eng = Some(s.component),
            ComponentKind::Beam { .. } | ComponentKind::Torpedo { .. } if weap.is_none() => {
                weap = Some(s.component)
            }
            _ => {}
        }
    }
    (weap, eng)
}

fn best_unlocked_driver_and_gate(emp: &Empire) -> (u8, u32, u32) {
    let mut drv = 0u8;
    let mut best_gate: Option<(i32, u32, u32)> = None;
    for &cid in &ComponentId::ALL {
        if !component_unlocked(emp, cid, SlotType::Orbital) {
            continue;
        }
        match component_spec(cid).kind {
            ComponentKind::MassDriver { warp_rating } => drv = drv.max(warp_rating),
            ComponentKind::Stargate {
                max_mass,
                max_range,
            } => {
                let sc = stargate_tier_score(max_mass, max_range);
                if best_gate.is_none_or(|b| sc > b.0) {
                    best_gate = Some((sc, max_mass, max_range));
                }
            }
            _ => {}
        }
    }
    let (_, gate_mass, gate_rng) = best_gate.unwrap_or((0, 0, 0));
    (drv, gate_mass, gate_rng)
}

fn build_chaff_or_sapper_t2(
    emp: &Empire,
    is_chaff: bool,
    threats: &SeenThreatProfile,
    map_width: f32,
    name: String,
) -> Option<ShipDesign> {
    let hull = if is_chaff {
        HullId::Frigate
    } else {
        HullId::Destroyer
    };
    if !hull_unlocked(emp, hull) {
        return None;
    }
    let hs = hull_spec(hull);
    let eng = best_engine_for_map(emp, true, map_width);
    let mut slots = Vec::new();
    let mut weapon_slot_num = 0usize;
    let mut has_tachyon = false;
    for (idx, def) in hs.slots.iter().enumerate() {
        let comp = match def.slot_type {
            SlotType::Engine => Some(eng),
            SlotType::Weapon => {
                weapon_slot_num += 1;
                if is_chaff {
                    best_weapon_for(emp, def.allowed_types, threats, true, false, false)
                } else if weapon_slot_num >= 2
                    && component_unlocked_any(emp, ComponentId::PulsedSapper, def.allowed_types)
                {
                    Some(ComponentId::PulsedSapper)
                } else if component_unlocked_any(emp, ComponentId::GatlingLaser, def.allowed_types)
                {
                    Some(ComponentId::GatlingLaser)
                } else {
                    best_weapon_for(emp, def.allowed_types, threats, true, false, false)
                }
            }
            SlotType::Shield | SlotType::Armor => best_defense_for(
                emp,
                def.allowed_types,
                false,
                !is_chaff && emp.tech.energy >= 4 && def.slot_type != SlotType::Armor,
            ),
            SlotType::Scanner | SlotType::Electrical | SlotType::General | SlotType::Mechanical => {
                if is_chaff {
                    [
                        ComponentId::Overthruster,
                        ComponentId::Jammer20,
                        ComponentId::Jammer10,
                        ComponentId::ManeuveringJet,
                    ]
                    .into_iter()
                    .find(|&c| component_unlocked_any(emp, c, def.allowed_types))
                } else if def.slot_type == SlotType::Mechanical {
                    [
                        ComponentId::Overthruster,
                        ComponentId::ManeuveringJet,
                        ComponentId::BeamDeflector,
                    ]
                    .into_iter()
                    .find(|&c| component_unlocked_any(emp, c, def.allowed_types))
                } else if !has_tachyon
                    && def.slot_type == SlotType::Electrical
                    && threats.enemy_has_cloak
                    && component_unlocked_any(emp, ComponentId::TachyonDetector, def.allowed_types)
                {
                    has_tachyon = true;
                    Some(ComponentId::TachyonDetector)
                } else {
                    best_elec_for(
                        emp,
                        def.allowed_types,
                        threats,
                        def.slot_type == SlotType::Scanner || def.slot_type == SlotType::General,
                        true,
                        false,
                    )
                }
            }
            _ => None,
        };
        if let Some(cid) = comp {
            slots.push(SlotAssignment {
                slot_index: idx,
                component: cid,
                count: def.max_count,
            });
        }
    }
    let d = ShipDesign {
        id: 0,
        name,
        hull,
        slots,
    };
    if validate_design_strict_for_race(&d, &emp.tech, &emp.race).is_ok() {
        Some(d)
    } else {
        None
    }
}

/// Ensures the empire maintains up-to-date Warship, Bomber, Starbase, and PRT specialist designs,
/// incorporating fog-honest `PlayerView` log alerts (cloak/theft detection).
pub fn ensure_modern_designs_for_view_t2(
    view: &PlayerView,
    profile: &AiProfile,
    new_designs: &mut Vec<ShipDesign>,
) {
    let threats = analyze_seen_threats_from_view(view, profile.enable_counter_design);
    let starved_yards = view
        .owned_planets
        .iter()
        .filter(|p| {
            p.starbase.is_some()
                && (view.empire.race.prt != Prt::Ar
                    || crate::ai_t1::planet_has_unlimited_dock(p, &view.empire))
                && p.surface.ironium < 120
        })
        .count();
    let hostile_scanned: Vec<sim_core::state::ScannedFleet> = view
        .scanned_fleets
        .iter()
        .filter(|sf| is_hostile_empire(view, sf.owner))
        .cloned()
        .collect();
    let emergency_defense = crate::ai_t1::early_rush_alarm_radius(view, 220.0)
        || hostile_scanned.iter().any(|sf| {
            sf.total_ships > 0
                && crate::ai_t4::estimate_scanned_fleet_power(sf, &view.empire) > 0
                && view
                    .owned_planets
                    .iter()
                    .any(|p| (sf.x - p.x).hypot(sf.y - p.y) <= 220.0)
        });
    ensure_modern_designs_inner(
        &view.empire,
        profile,
        view.year,
        view.width,
        starved_yards,
        emergency_defense,
        &threats,
        &hostile_scanned,
        new_designs,
    );
}

/// Ensures the empire maintains up-to-date Warship, Bomber, Starbase, and PRT specialist designs.
pub fn ensure_modern_designs_t2(
    emp: &Empire,
    profile: &AiProfile,
    year: u32,
    map_width: f32,
    new_designs: &mut Vec<ShipDesign>,
) {
    let threats = analyze_seen_threats(emp, profile.enable_counter_design);
    ensure_modern_designs_inner(
        emp,
        profile,
        year,
        map_width,
        0,
        false,
        &threats,
        &[],
        new_designs,
    );
}

#[allow(clippy::too_many_arguments)]
fn ensure_modern_designs_inner(
    emp: &Empire,
    profile: &AiProfile,
    year: u32,
    map_width: f32,
    starved_yards: usize,
    emergency_defense: bool,
    threats: &SeenThreatProfile,
    scanned_fleets: &[sim_core::state::ScannedFleet],
    new_designs: &mut Vec<ShipDesign>,
) {
    let mut ship_slots_used = emp
        .designs
        .iter()
        .filter(|d| !hull_spec(d.hull).is_starbase)
        .count();
    let mut sb_slots_used = emp.designs.len().saturating_sub(ship_slots_used);
    if ship_slots_used >= sim_core::rules::MAX_SHIP_DESIGN_SLOTS
        && sb_slots_used >= sim_core::rules::MAX_STARBASE_DESIGN_SLOTS
    {
        return;
    }
    let mut budget = if profile.difficulty >= AiDifficulty::Standard {
        if emp.race.prt == Prt::Ar {
            8usize
        } else {
            6usize
        }
    } else {
        4usize
    };

    let push_if_missing = |candidate: Option<ShipDesign>,
                           new_designs: &mut Vec<ShipDesign>,
                           budget: &mut usize,
                           ship_slots_used: &mut usize,
                           sb_slots_used: &mut usize| {
        if *budget == 0 {
            return;
        }
        if let Some(d) = candidate {
            let is_sb = hull_spec(d.hull).is_starbase;
            if (is_sb && *sb_slots_used >= sim_core::rules::MAX_STARBASE_DESIGN_SLOTS)
                || (!is_sb && *ship_slots_used >= sim_core::rules::MAX_SHIP_DESIGN_SLOTS)
            {
                return;
            }
            let dup = emp
                .designs
                .iter()
                .chain(new_designs.iter())
                .any(|ex| ex.hull == d.hull && ex.slots == d.slots);
            if !dup {
                if is_sb {
                    *sb_slots_used += 1;
                } else {
                    *ship_slots_used += 1;
                }
                new_designs.push(d);
                *budget -= 1;
            }
        }
    };

    // 0. Ar/Arm Remote Miner priority (and late-game iron-starved non-AR yards) so mineral income unblocks.
    let want_miner = ((emp.race.prt == Prt::Ar || emp.race.has_lrt(Lrt::Arm))
        && !emp.race.has_lrt(Lrt::Obrm))
        || (year >= 2435 && starved_yards >= 2 && ship_slots_used < 14);
    if want_miner {
        if let Some(&best_m_hull) = [
            HullId::UltraMiner,
            HullId::MaxiMiner,
            HullId::Miner,
            HullId::MiniMiner,
            HullId::MidgetMiner,
        ]
        .iter()
        .find(|&&h| hull_unlocked(emp, h))
        {
            let cand = build_utility_design_t2(
                emp,
                best_m_hull,
                "miner",
                map_width,
                format!("{:?} {}", best_m_hull, year),
            );
            let cand_rate = cand
                .as_ref()
                .map(|c| compute_design_stats_for_race(c, &emp.tech, &emp.race).mining_rate)
                .unwrap_or(0);
            let cand_fe_cost = cand
                .as_ref()
                .map(|c| {
                    compute_design_stats_for_race(c, &emp.tech, &emp.race)
                        .cost
                        .minerals
                        .ironium
                })
                .unwrap_or(u32::MAX);
            let skip_minor_miner_churn = best_m_hull == HullId::MiniMiner && ship_slots_used >= 14;
            if cand_rate > 0
                && !emp.designs.iter().any(|d| {
                    let d_st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    let ar_cheaper_refit = emp.race.prt == Prt::Ar
                        && cand_fe_cost.saturating_mul(10)
                            <= d_st.cost.minerals.ironium.saturating_mul(7)
                        && cand_rate.saturating_mul(10) >= d_st.mining_rate.saturating_mul(9);
                    d.hull == best_m_hull
                        && !ar_cheaper_refit
                        && (skip_minor_miner_churn || d_st.mining_rate * 5 >= cand_rate * 4)
                })
            {
                push_if_missing(
                    cand,
                    new_designs,
                    &mut budget,
                    &mut ship_slots_used,
                    &mut sb_slots_used,
                );
            }
        }
        // Keep a <=200 kT MidgetMiner blueprint available early on AR+ARM before MaxiMiner/freighters scale up.
        if emp.race.prt == Prt::Ar
            && emp.race.has_lrt(Lrt::Arm)
            && emp.tech.construction < 4
            && !emp.designs.iter().any(|d| {
                d.hull == HullId::MidgetMiner
                    && compute_design_stats_for_race(d, &emp.tech, &emp.race).mining_rate > 0
            })
        {
            let cand = build_utility_design_t2(
                emp,
                HullId::MidgetMiner,
                "miner",
                map_width,
                format!("MidgetMiner {}", year),
            );
            push_if_missing(
                cand,
                new_designs,
                &mut budget,
                &mut ship_slots_used,
                &mut sb_slots_used,
            );
        }
    }

    // 1. Primary Warship hull across all unlocked eras (avoid churning ship slots for minor armor tweaks)
    let is_frigate_rush =
        profile.archetype == crate::ai_profile::AiArchetype::FrigateRushCheese;
    let warship_candidates: &[HullId] = if is_frigate_rush {
        &[
            HullId::Dreadnought,
            HullId::Battleship,
            HullId::BattleCruiser,
            HullId::Cruiser,
            HullId::Frigate,
            HullId::Destroyer,
        ]
    } else {
        match emp.race.prt {
            Prt::Ss => &[
                HullId::Dreadnought,
                HullId::Battleship,
                HullId::BattleCruiser,
                HullId::Cruiser,
                HullId::Rogue,
                HullId::Destroyer,
                HullId::Frigate,
            ],
            Prt::He => &[
                HullId::Dreadnought,
                HullId::Battleship,
                HullId::Cruiser,
                HullId::Destroyer,
                HullId::Frigate,
            ],
            _ => &[
                HullId::Dreadnought,
                HullId::Battleship,
                HullId::BattleCruiser,
                HullId::Cruiser,
                HullId::Destroyer,
                HullId::Frigate,
            ],
        }
    };
    if let Some(&best_war_hull) = warship_candidates.iter().find(|&&h| hull_unlocked(emp, h)) {
        let skip_early_dd_for_rush = is_frigate_rush
            && emp.tech.construction < 6
            && best_war_hull == HullId::Destroyer
            && !emergency_defense;
        let skip_throwaway_dll7_frigate = is_frigate_rush
            && !emp.race.has_lrt(Lrt::Nrse)
            && best_war_hull == HullId::Frigate
            && emp.tech.propulsion == 5
            && emp.designs.iter().any(|d| {
                d.hull == HullId::Frigate
                    && compute_design_stats_for_race(d, &emp.tech, &emp.race).is_armed()
            });
        let is_capital_hull = hull_spec(best_war_hull).req_construction >= 13;
        let is_expert = profile.difficulty == AiDifficulty::Expert;
        let war_slot_cap = if is_expert { 22 } else { 20 };
        // Reserve final ship design slots for late-game Capitals/Bombers while letting Expert upgrade midgame hulls.
        let headroom_ok = !skip_early_dd_for_rush
            && !skip_throwaway_dll7_frigate
            && (profile.difficulty < AiDifficulty::Standard
                || ship_slots_used < war_slot_cap
                || is_capital_hull);
        let allow_wm_torp_counter =
            profile.difficulty >= AiDifficulty::Hard && profile.enable_counter_design;
        if headroom_ok {
            if emp.race.prt == Prt::Ar && profile.difficulty >= AiDifficulty::Hard {
                // Stagger and cadence-gate cold VCR design tournaments so stateless WASM
                // turns never run both primary + beam fallback tournaments on the same turn.
                let has_primary_on_hull = emp.designs.iter().any(|d| {
                    d.hull == best_war_hull
                        && !d.name.starts_with("Beam ")
                        && !d.name.starts_with("Support DD ")
                        && !d.name.starts_with("Chaff ")
                        && {
                            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                            st.is_armed() && st.mine_layers.is_empty()
                        }
                });
                let has_beam_fallback_on_hull = emp.designs.iter().any(|d| {
                    d.hull == best_war_hull
                        && !d.name.starts_with("Support DD ")
                        && !d.name.starts_with("Chaff ")
                        && {
                            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                            st.is_armed()
                                && st.mine_layers.is_empty()
                                && st.cost.minerals.ironium <= 400
                        }
                });
                let run_primary_vcr = !has_primary_on_hull || year.is_multiple_of(4);
                let run_beam_vcr =
                    !run_primary_vcr && (!has_beam_fallback_on_hull || year % 4 == 2);
                if run_primary_vcr {
                    if let Some(cand) = crate::ar_vcr::select_best_ar_warship_design(
                        emp,
                        best_war_hull,
                        map_width,
                        scanned_fleets,
                        year,
                    ) {
                        push_if_missing(
                            Some(cand),
                            new_designs,
                            &mut budget,
                            &mut ship_slots_used,
                            &mut sb_slots_used,
                        );
                    }
                }
                if is_capital_hull && ship_slots_used < 23 && budget > 0 && run_beam_vcr {
                    if let Some(beam_cand) = crate::ar_vcr::select_best_ar_beam_fallback_design(
                        emp,
                        best_war_hull,
                        map_width,
                        scanned_fleets,
                        year,
                    ) {
                        push_if_missing(
                            Some(beam_cand),
                            new_designs,
                            &mut budget,
                            &mut ship_slots_used,
                            &mut sb_slots_used,
                        );
                    }
                }
            } else if let Some(cand) = build_warship_design_t2_inner(
                emp,
                best_war_hull,
                threats,
                map_width,
                is_expert,
                allow_wm_torp_counter,
                format!("{:?} {}", best_war_hull, year),
            ) {
                let (cand_w, cand_e) = primary_weapon_and_engine(&cand);
                let cand_st = compute_design_stats_for_race(&cand, &emp.tech, &emp.race);
                let cand_hp = cand_st.armor + cand_st.shields;
                let cand_dps: u32 = cand_st
                    .weapons
                    .iter()
                    .map(|w| w.damage_per_shot * w.count)
                    .sum();
                let cand_max_range: u8 = cand_st.weapons.iter().map(|w| w.range).max().unwrap_or(0);
                let already_equivalent = emp.designs.iter().any(|ex| {
                    if ex.hull != best_war_hull {
                        return false;
                    }
                    let (ex_w, ex_e) = primary_weapon_and_engine(ex);
                    let ex_st = compute_design_stats_for_race(ex, &emp.tech, &emp.race);
                    let ex_hp = ex_st.armor + ex_st.shields;
                    let ex_dps: u32 = ex_st
                        .weapons
                        .iter()
                        .map(|w| w.damage_per_shot * w.count)
                        .sum();
                    let ex_max_range: u8 =
                        ex_st.weapons.iter().map(|w| w.range).max().unwrap_or(0);
                    let comp_same =
                        !is_expert || (cand_st.computer_bonus - ex_st.computer_bonus).abs() < 0.01;
                    let def_balance_ok =
                        !is_expert || (cand_st.shields == 0) == (ex_st.shields == 0);
                    let engine_ok = ex_e == cand_e
                        || (ship_slots_used >= 10
                            && ex_st.is_ramscoop
                            && cand_st.is_ramscoop
                            && cand_st.warp_speed <= ex_st.warp_speed.saturating_add(2));
                    let wpn_ok = ex_w == cand_w
                        || (cand_dps * 10 < ex_dps.max(1) * 12 && cand_max_range <= ex_max_range);
                    wpn_ok
                        && engine_ok
                        && comp_same
                        && def_balance_ok
                        && cand_hp * 10 < ex_hp.max(1) * 13
                });
                if !already_equivalent {
                    push_if_missing(
                        Some(cand),
                        new_designs,
                        &mut budget,
                        &mut ship_slots_used,
                        &mut sb_slots_used,
                    );
                }
            }
        }
    }

    // 1b. P1 Chaff screen & Sapper/Gatling support craft on Hard/Expert when facing torpedoes/shields.
    if profile.enable_counter_design
        && profile.difficulty >= AiDifficulty::Hard
        && ship_slots_used < 18
    {
        if threats.enemy_torps > 0
            && hull_unlocked(emp, HullId::Destroyer)
            && !emp.designs.iter().any(|d| d.name.starts_with("Chaff "))
        {
            let cand = build_chaff_or_sapper_t2(
                emp,
                true,
                threats,
                map_width,
                format!("Chaff Frigate {}", year),
            );
            push_if_missing(
                cand,
                new_designs,
                &mut budget,
                &mut ship_slots_used,
                &mut sb_slots_used,
            );
        }
        let need_tach_support = emp.race.prt == Prt::Is
            && threats.enemy_has_cloak
            && component_unlocked(emp, ComponentId::TachyonDetector, SlotType::Electrical)
            && !emp.designs.iter().any(|d| {
                d.name.starts_with("Support DD ")
                    && compute_design_stats_for_race(d, &emp.tech, &emp.race).tachyon_detectors > 0
            });
        if (threats.enemy_shields > threats.enemy_armor.max(1)
            || component_unlocked(emp, ComponentId::GatlingLaser, SlotType::Weapon)
            || need_tach_support)
            && hull_unlocked(emp, HullId::Cruiser)
            && (need_tach_support
                || !emp
                    .designs
                    .iter()
                    .any(|d| d.name.starts_with("Support DD ")))
        {
            let cand = build_chaff_or_sapper_t2(
                emp,
                false,
                threats,
                map_width,
                format!("Support DD {}", year),
            );
            push_if_missing(
                cand,
                new_designs,
                &mut budget,
                &mut ship_slots_used,
                &mut sb_slots_used,
            );
        }
    }

    // 2. Role-split Starbase designs: LightHub, Fortress, AR ArmedDock, and Expert PacketCatcher
    let unlim_sb_candidates: &[HullId] = &[
        HullId::DeathStar,
        HullId::UltraStation,
        HullId::OrbitalStarbase,
    ];
    let sb_candidates: &[HullId] = &[
        HullId::DeathStar,
        HullId::UltraStation,
        HullId::OrbitalStarbase,
        HullId::SpaceDock,
    ];
    let (best_drv_warp, best_gate_mass, best_gate_rng) = best_unlocked_driver_and_gate(emp);
    let is_expert_tier = profile.difficulty == AiDifficulty::Expert;
    let is_hard_plus = profile.difficulty >= AiDifficulty::Hard;
    let is_standard_plus = profile.difficulty >= AiDifficulty::Standard;
    let under_packet_threat = is_expert_tier && threats.enemy_has_packets;
    let want_driver = emp.race.prt == Prt::Pp || under_packet_threat;
    let want_gate_sb = emp.race.prt == Prt::It
        || (emp.race.prt != Prt::Pp && best_gate_rng > 0 && (map_width >= 1200.0 || is_hard_plus));

    let sb_orbital_ok = |d: &ShipDesign, hull_id: HullId| -> bool {
        let sb_orbital_slots = hull_spec(hull_id)
            .slots
            .iter()
            .filter(|s| s.slot_type == SlotType::Orbital)
            .count();
        let drv_req = want_driver && (sb_orbital_slots >= 2 || emp.race.prt == Prt::Pp);
        let gate_req = want_gate_sb && (sb_orbital_slots >= 2 || !drv_req);
        let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
        let drv_ok = !drv_req || best_drv_warp == 0 || st.driver_warp >= best_drv_warp;
        let gate_ok =
            !gate_req || (st.stargate_mass >= best_gate_mass && st.stargate_range >= best_gate_rng);
        drv_ok && gate_ok
    };

    // 2a. Fortress Starbase first (scaled combat slots + mixed Beam/Torp + Tachyon when cloaks seen)
    if is_standard_plus {
        if let Some(&best_sb_hull) = sb_candidates.iter().find(|&&h| hull_unlocked(emp, h)) {
            let cand = build_starbase_design_t2(
                emp,
                best_sb_hull,
                StarbaseRole::Fortress,
                threats,
                under_packet_threat,
                format!("MK {:?} {}", best_sb_hull, year),
            );
            if let Some(c) = cand {
                let c_st = compute_design_stats_for_race(&c, &emp.tech, &emp.race);
                let c_wpn_parts: u32 = c_st.weapons.iter().map(|w| w.count).sum();
                let c_max_rng: u8 = c_st.weapons.iter().map(|w| w.range).max().unwrap_or(0);
                let c_dps: u32 = c_st
                    .weapons
                    .iter()
                    .map(|w| w.damage_per_shot * w.count)
                    .sum();
                let has_matching_sb = emp.designs.iter().chain(new_designs.iter()).any(|d| {
                    if d.hull != best_sb_hull {
                        return false;
                    }
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    let wpn_parts: u32 = st.weapons.iter().map(|w| w.count).sum();
                    let tach_ok = !threats.enemy_has_cloak
                        || !component_unlocked(
                            emp,
                            ComponentId::TachyonDetector,
                            SlotType::Electrical,
                        )
                        || st.tachyon_detectors > 0;
                    let ar_wpn_ok = if emp.race.prt == Prt::Ar {
                        let ar_sb_slot_guard = sb_slots_used
                            >= if best_sb_hull == HullId::DeathStar {
                                9
                            } else {
                                7
                            };
                        let d_max_rng = st.weapons.iter().map(|w| w.range).max().unwrap_or(0);
                        let d_dps: u32 =
                            st.weapons.iter().map(|w| w.damage_per_shot * w.count).sum();
                        ar_sb_slot_guard
                            || (d_max_rng >= c_max_rng
                                && d_dps.saturating_mul(10) >= c_dps.saturating_mul(6))
                    } else {
                        true
                    };
                    sb_orbital_ok(d, best_sb_hull)
                        && tach_ok
                        && ar_wpn_ok
                        && wpn_parts >= c_wpn_parts.saturating_sub(4)
                        && (st.armor + st.shields) * 10 >= (c_st.armor + c_st.shields) * 8
                });
                if !has_matching_sb {
                    push_if_missing(
                        Some(c),
                        new_designs,
                        &mut budget,
                        &mut ship_slots_used,
                        &mut sb_slots_used,
                    );
                }
            }
        }

        // 2b. LightHub design (cheap OrbitalStarbase for normal races; lightly-armed orbital-free habitat for AR pop caps)
        let mut light_hulls: Vec<HullId> = Vec::new();
        if emp.race.prt == Prt::Ar {
            if let Some(best_lh) = unlim_sb_candidates
                .iter()
                .copied()
                .find(|&h| hull_unlocked(emp, h))
            {
                light_hulls.push(best_lh);
                if best_lh != HullId::OrbitalStarbase && hull_unlocked(emp, HullId::OrbitalStarbase)
                {
                    light_hulls.push(HullId::OrbitalStarbase);
                }
            }
        } else if hull_unlocked(emp, HullId::OrbitalStarbase) {
            light_hulls.push(HullId::OrbitalStarbase);
        }
        let min_light_parts = if emp.race.prt == Prt::Ar { 6 } else { 0 };
        for lh_hull in light_hulls {
            let max_light_parts = if emp.race.prt == Prt::Ar {
                match lh_hull {
                    HullId::DeathStar => 38,
                    HullId::UltraStation => 28,
                    _ => 20,
                }
            } else {
                8
            };
            let cand = build_starbase_design_t2(
                emp,
                lh_hull,
                StarbaseRole::LightHub,
                threats,
                emp.race.prt == Prt::Pp,
                format!("Light {:?} {}", lh_hull, year),
            );
            let cand_combat = cand.as_ref().map(|c| {
                let cst = compute_design_stats_for_race(c, &emp.tech, &emp.race);
                let dps: u32 = cst
                    .weapons
                    .iter()
                    .map(|w| w.damage_per_shot * w.count)
                    .sum();
                (cst.shields, dps)
            });
            let has_light_hub = emp.designs.iter().chain(new_designs.iter()).any(|d| {
                d.hull == lh_hull && {
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    let wpn_shd_parts: u32 = d
                        .slots
                        .iter()
                        .filter(|sl| {
                            matches!(
                                component_spec(sl.component).kind,
                                ComponentKind::Beam { .. }
                                    | ComponentKind::Torpedo { .. }
                                    | ComponentKind::Shield { .. }
                                    | ComponentKind::Armor { .. }
                                    | ComponentKind::Sharmor { .. }
                            )
                        })
                        .map(|sl| sl.count as u32)
                        .sum();
                    let orb_ok = if emp.race.prt == Prt::Ar {
                        let sb_orb_slots = hull_spec(lh_hull)
                            .slots
                            .iter()
                            .filter(|s| s.slot_type == SlotType::Orbital)
                            .count();
                        let md5_ok =
                            !component_unlocked(emp, ComponentId::MassDriver5, SlotType::Orbital)
                                || sb_orb_slots < 2
                                || st.driver_warp == 5;
                        let gate_ok = best_gate_rng == 0
                            || (st.stargate_range >= best_gate_rng
                                && st.stargate_mass >= best_gate_mass);
                        md5_ok && gate_ok
                    } else {
                        sb_orbital_ok(d, lh_hull)
                    };
                    let power_ok = if emp.race.prt == Prt::Ar {
                        if let Some((c_shd, c_dps)) = cand_combat {
                            let d_dps: u32 =
                                st.weapons.iter().map(|w| w.damage_per_shot * w.count).sum();
                            // Reserve >=3 of 10 SB slots for UltraStation & DeathStar so AR never
                            // gets locked out of DeathStar at Con 17 by LightHub churn.
                            sb_slots_used >= 7 || (st.shields * 2 >= c_shd && d_dps * 2 >= c_dps)
                        } else {
                            true
                        }
                    } else {
                        true
                    };
                    let tach_ok = emp.race.prt != Prt::Is
                        || !threats.enemy_has_cloak
                        || !component_unlocked(
                            emp,
                            ComponentId::TachyonDetector,
                            SlotType::Electrical,
                        )
                        || st.tachyon_detectors > 0;
                    wpn_shd_parts >= min_light_parts
                        && wpn_shd_parts <= max_light_parts
                        && orb_ok
                        && power_ok
                        && tach_ok
                        && st.cost.resources > 0
                }
            });
            if !has_light_hub {
                push_if_missing(
                    cand,
                    new_designs,
                    &mut budget,
                    &mut ship_slots_used,
                    &mut sb_slots_used,
                );
            }
        }

        // 2c. Same-hull ArmedFort (OrbitalFort) for AR colonies: 0 hull cost + 0-Ironium beams + shields
        // arms every AR Starter Colony cheaply before OrbitalStarbase Ge arrives, without burning
        // extra SB design slots that DeathStar needs at Con 17.
        let ar_armed_hull = if hull_unlocked(emp, HullId::OrbitalFort) {
            Some(HullId::OrbitalFort)
        } else {
            None
        };
        if is_hard_plus && emp.race.prt == Prt::Ar {
            if let Some(armed_hull) = ar_armed_hull {
                let cand = build_starbase_design_t2(
                    emp,
                    armed_hull,
                    StarbaseRole::ArmedDock,
                    threats,
                    false,
                    format!("ArmedDock {}", year),
                );
                let cand_pwr = cand.as_ref().map(|c| {
                    let st = compute_design_stats_for_race(c, &emp.tech, &emp.race);
                    let dps: u32 = st.weapons.iter().map(|w| w.damage_per_shot * w.count).sum();
                    (st.shields, dps)
                });
                let has_modern_armed_dock = emp.designs.iter().chain(new_designs.iter()).any(|d| {
                    if d.hull != armed_hull {
                        return false;
                    }
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    if !st.is_armed() {
                        return false;
                    }
                    if let Some((c_shd, c_dps)) = cand_pwr {
                        let dps: u32 = st.weapons.iter().map(|w| w.damage_per_shot * w.count).sum();
                        sb_slots_used >= 6 || (st.shields * 2 >= c_shd && dps * 2 >= c_dps)
                    } else {
                        true
                    }
                });
                if !has_modern_armed_dock {
                    push_if_missing(
                        cand,
                        new_designs,
                        &mut budget,
                        &mut ship_slots_used,
                        &mut sb_slots_used,
                    );
                }
            }
        }

        // 2d. Expert PacketCatcher (cheap OrbitalFort + best MassDriver) when facing hostile MassDriver packets
        if under_packet_threat
            && emp.race.prt != Prt::Ar
            && best_drv_warp > 0
            && hull_unlocked(emp, HullId::OrbitalFort)
        {
            let has_catcher = emp.designs.iter().chain(new_designs.iter()).any(|d| {
                d.hull == HullId::OrbitalFort && {
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    st.driver_warp >= best_drv_warp && !st.is_armed()
                }
            });
            if !has_catcher {
                let cand = build_starbase_design_t2(
                    emp,
                    HullId::OrbitalFort,
                    StarbaseRole::PacketCatcher,
                    threats,
                    true,
                    format!("Catcher Fort {}", year),
                );
                push_if_missing(
                    cand,
                    new_designs,
                    &mut budget,
                    &mut ship_slots_used,
                    &mut sb_slots_used,
                );
            }
        }

        if is_hard_plus
            && emp.race.prt == Prt::Ar
            && component_unlocked(emp, ComponentId::MassDriver5, SlotType::Orbital)
            && hull_unlocked(emp, HullId::OrbitalFort)
            && sb_slots_used < 7
        {
            let has_ar_driver_fort = emp.designs.iter().chain(new_designs.iter()).any(|d| {
                d.hull == HullId::OrbitalFort && {
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    st.driver_warp > 0 && !st.is_armed()
                }
            });
            if !has_ar_driver_fort {
                let cand = build_starbase_design_t2(
                    emp,
                    HullId::OrbitalFort,
                    StarbaseRole::PacketCatcher,
                    threats,
                    true,
                    format!("AR Driver Fort {}", year),
                );
                push_if_missing(
                    cand,
                    new_designs,
                    &mut budget,
                    &mut ship_slots_used,
                    &mut sb_slots_used,
                );
            }
        }
    } else if let Some(&best_sb_hull) = sb_candidates.iter().find(|&&h| hull_unlocked(emp, h)) {
        // Keep Easy tier on simple basic LightHub starbases (never mega Fortresses).
        let has_matching_sb = emp
            .designs
            .iter()
            .any(|d| d.hull == best_sb_hull && sb_orbital_ok(d, best_sb_hull));
        if !has_matching_sb {
            let cand = build_starbase_design_t2(
                emp,
                best_sb_hull,
                StarbaseRole::LightHub,
                threats,
                false,
                format!("Basic {:?} {}", best_sb_hull, year),
            );
            push_if_missing(
                cand,
                new_designs,
                &mut budget,
                &mut ship_slots_used,
                &mut sb_slots_used,
            );
        }
    }

    // 3. Multi-era Bomber (require actual bomb slots unlocked; modernize to ramscoop + stronger bombs)
    if let Some(&best_bomb_hull) = [
        HullId::StealthBomber,
        HullId::B52Bomber,
        HullId::B17Bomber,
        HullId::Bomber,
    ]
    .iter()
    .find(|&&h| hull_unlocked(emp, h))
    {
        let cand = build_utility_design_t2(
            emp,
            best_bomb_hull,
            "bomber",
            map_width,
            format!("{:?} {}", best_bomb_hull, year),
        );
        if let Some(c) = cand {
            let c_st = compute_design_stats_for_race(&c, &emp.tech, &emp.race);
            let c_bpow = c_st.bomb_power + c_st.bomb_smart_pop;
            let has_modern_bomber = emp.designs.iter().any(|d| {
                d.hull == best_bomb_hull && {
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    let bpow = st.bomb_power + st.bomb_smart_pop;
                    let ram_ok = !c_st.is_ramscoop || st.is_ramscoop;
                    bpow > 0
                        && (profile.difficulty < AiDifficulty::Standard
                            || (ram_ok && bpow * 10 >= c_bpow * 6))
                }
            });
            if c_bpow > 0 && !has_modern_bomber {
                push_if_missing(
                    Some(c),
                    new_designs,
                    &mut budget,
                    &mut ship_slots_used,
                    &mut sb_slots_used,
                );
            }
        }
    }

    // 3b. Fast non-radiating ColonyShip / MiniColonyShip upgrade (avoid Warp-5/6 crawl on 800-1600 ly maps)
    let col_hull = if hull_unlocked(emp, HullId::MiniColonyShip) {
        HullId::MiniColonyShip
    } else {
        HullId::ColonyShip
    };
    if profile.difficulty >= AiDifficulty::Standard
        && ship_slots_used < 20
        && hull_unlocked(emp, col_hull)
    {
        if let Some(cand) = build_utility_design_t2(
            emp,
            col_hull,
            "colonizer",
            map_width,
            format!("{:?} {}", col_hull, year),
        ) {
            let c_st = compute_design_stats_for_race(&cand, &emp.tech, &emp.race);
            let best_existing_col = emp
                .designs
                .iter()
                .filter_map(|d| {
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    (st.can_colonize && !st.is_radiating).then_some((st.is_ramscoop, st.warp_speed))
                })
                .max();
            let worth_upgrade = c_st.can_colonize
                && !c_st.is_radiating
                && match best_existing_col {
                    None => true,
                    Some((ex_ram, ex_w)) => {
                        let min_step =
                            if emp.race.prt == Prt::He && map_width >= 1200.0 && ex_w <= 6 {
                                1
                            } else {
                                2
                            };
                        (!ex_ram && c_st.is_ramscoop)
                            || c_st.warp_speed >= ex_w.saturating_add(min_step)
                    }
                };
            if worth_upgrade {
                push_if_missing(
                    Some(cand),
                    new_designs,
                    &mut budget,
                    &mut ship_slots_used,
                    &mut sb_slots_used,
                );
            }
        }
    }

    // 4. Upgraded Freighter when unlocked (SuperFreighter / LargeFreighter / MediumFreighter), plus ramscoop refresh.
    if let Some(&best_fr_hull) = [
        HullId::SuperFreighter,
        HullId::LargeFreighter,
        HullId::MediumFreighter,
    ]
    .iter()
    .find(|&&h| hull_unlocked(emp, h))
    {
        let best_fr_eng = best_engine_for_role(emp, false, map_width, false);
        let best_fr_is_ram = matches!(
            component_spec(best_fr_eng).kind,
            ComponentKind::Engine {
                is_ramscoop: true,
                ..
            }
        );
        let has_matching_fr = emp.designs.iter().any(|d| {
            d.hull == best_fr_hull
                && (best_fr_hull == HullId::MediumFreighter
                    || profile.difficulty < AiDifficulty::Standard
                    || !best_fr_is_ram
                    || compute_design_stats_for_race(d, &emp.tech, &emp.race).is_ramscoop)
        });
        if !has_matching_fr {
            let cand = build_utility_design_t2(
                emp,
                best_fr_hull,
                "freighter",
                map_width,
                format!("{:?} {}", best_fr_hull, year),
            );
            push_if_missing(
                cand,
                new_designs,
                &mut budget,
                &mut ship_slots_used,
                &mut sb_slots_used,
            );
        }
    }

    // 4b. P5 Fleet Oiler / Fuel Transport on Large/Huge maps (1200+ ly)
    if map_width >= 1200.0 && ship_slots_used < 23 {
        if let Some(&tank_hull) = [HullId::SuperFuelXport, HullId::FuelTransport]
            .iter()
            .find(|&&h| hull_unlocked(emp, h))
        {
            if !emp.designs.iter().any(|d| {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                !st.is_armed() && st.fuel_capacity >= 700 && st.fuel_gen_per_year > 0
            }) {
                let cand = build_utility_design_t2(
                    emp,
                    tank_hull,
                    "tanker",
                    map_width,
                    format!("Fleet Oiler {}", year),
                );
                push_if_missing(
                    cand,
                    new_designs,
                    &mut budget,
                    &mut ship_slots_used,
                    &mut sb_slots_used,
                );
            }
        }
    }

    // 5. Long-range Ramscoop/Mizer scout upgrade so 800+ ly maps survey completely without stranding.
    // Always reserve room for the first LR Scout up to slot 23; throttle subsequent refreshes below 18.
    if map_width >= 800.0 && ship_slots_used < 23 {
        let best_eng = best_engine_for_map(emp, false, map_width);
        let (best_is_long, best_warp) = match component_spec(best_eng).kind {
            ComponentKind::Engine {
                ideal_warp,
                is_ramscoop,
                ..
            } => (
                is_ramscoop || best_eng == ComponentId::FuelMizer,
                ideal_warp,
            ),
            _ => (false, 0),
        };
        let existing_best_long_warp = emp
            .designs
            .iter()
            .filter(|d| d.hull == HullId::Scout)
            .filter_map(|d| {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                let has_mizer = d
                    .slots
                    .iter()
                    .any(|s| s.component == ComponentId::FuelMizer);
                (!st.is_armed()
                    && st.terraform_rate == 0
                    && !st.steal_cargo
                    && (st.is_ramscoop || has_mizer))
                    .then_some(st.warp_speed)
            })
            .max();
        let should_add_lr_scout = best_is_long
            && match existing_best_long_warp {
                None => true,
                Some(old_w) => {
                    profile.difficulty >= AiDifficulty::Standard
                        && ship_slots_used < 18
                        && best_warp >= old_w + 2
                }
            }
            && !emp.designs.iter().any(|d| {
                d.hull == HullId::Scout && d.slots.iter().any(|s| s.component == best_eng)
            });
        if should_add_lr_scout {
            let cand = build_utility_design_t2(
                emp,
                HullId::Scout,
                "scout",
                map_width,
                format!("LR Scout {}", year),
            );
            push_if_missing(
                cand,
                new_designs,
                &mut budget,
                &mut ship_slots_used,
                &mut sb_slots_used,
            );
        } else if is_frigate_rush
            && emp.tech.electronics >= 1
            && !best_is_long
            && ship_slots_used < 18
            && !emp.designs.iter().any(|d| {
                d.hull == HullId::Scout && {
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    !st.is_armed() && st.scanner_range >= 40.0 && st.fuel_capacity >= 200
                }
            })
        {
            let cand = build_utility_design_t2(
                emp,
                HullId::Scout,
                "scout",
                map_width,
                format!("Recon Scout {}", year),
            );
            push_if_missing(
                cand,
                new_designs,
                &mut budget,
                &mut ship_slots_used,
                &mut sb_slots_used,
            );
        }
    }

    // 6. PRT Specialists (SD SuperMineLayer, Ca Orbital Adjuster, Ss Raider)
    if emp.race.prt == Prt::Sd
        && hull_unlocked(emp, HullId::SuperMineLayer)
        && !emp.designs.iter().any(|d| d.hull == HullId::SuperMineLayer)
    {
        let cand = build_utility_design_t2(
            emp,
            HullId::SuperMineLayer,
            "minelayer",
            map_width,
            format!("MineWall {}", year),
        );
        push_if_missing(
            cand,
            new_designs,
            &mut budget,
            &mut ship_slots_used,
            &mut sb_slots_used,
        );
    }
    if emp.race.prt == Prt::Ca
        && component_unlocked(emp, ComponentId::OrbitalAdjuster, SlotType::Mining)
        && !emp
            .designs
            .iter()
            .any(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).terraform_rate > 0)
    {
        if let Some(&adj_hull) = [
            HullId::UltraMiner,
            HullId::MaxiMiner,
            HullId::Miner,
            HullId::MiniMiner,
        ]
        .iter()
        .find(|&&h| hull_unlocked(emp, h))
        {
            let cand = build_utility_design_t2(
                emp,
                adj_hull,
                "adjuster",
                map_width,
                format!("CA Adjuster {}", year),
            );
            push_if_missing(
                cand,
                new_designs,
                &mut budget,
                &mut ship_slots_used,
                &mut sb_slots_used,
            );
        }
    }
    if emp.race.prt == Prt::Ss
        && (best_steal_scanner(emp, &[SlotType::Scanner]).is_some()
            || best_steal_scanner(emp, &[SlotType::General]).is_some())
    {
        let raider_hull = if hull_unlocked(emp, HullId::Rogue) {
            HullId::Rogue
        } else {
            HullId::Scout
        };
        if let Some(cand) = build_utility_design_t2(
            emp,
            raider_hull,
            "raider",
            map_width,
            format!("Shadow Raider {}", year),
        ) {
            let c_st = compute_design_stats_for_race(&cand, &emp.tech, &emp.race);
            let existing_best = emp
                .designs
                .iter()
                .filter(|d| crate::ai_t1::is_dedicated_raider_design(d, emp))
                .map(|d| {
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    (
                        d.hull == HullId::Rogue,
                        st.steal_planet,
                        st.is_ramscoop,
                        st.warp_speed,
                    )
                })
                .max();
            let worth_raider = match existing_best {
                None => true,
                Some((ex_rogue, ex_planet, ex_ram, ex_w)) => {
                    ship_slots_used < 20
                        && ((!ex_rogue && cand.hull == HullId::Rogue)
                            || (!ex_planet && c_st.steal_planet)
                            || (!ex_ram && c_st.is_ramscoop)
                            || c_st.warp_speed >= ex_w.saturating_add(2))
                }
            };
            if worth_raider {
                push_if_missing(
                    Some(cand),
                    new_designs,
                    &mut budget,
                    &mut ship_slots_used,
                    &mut sb_slots_used,
                );
            }
        }
    }
}

pub fn pick_best_starbase_id(emp: &Empire) -> Option<DesignId> {
    pick_starbase_id_for_role(emp, StarbaseRole::Fortress, None)
}

pub fn pick_starbase_id_for_role(
    emp: &Empire,
    role: StarbaseRole,
    preferred_hull: Option<HullId>,
) -> Option<DesignId> {
    let score_orbital = |d: &ShipDesign| -> i32 {
        let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
        let prt_bonus = if (emp.race.prt == Prt::Pp && st.driver_warp > 0)
            || (emp.race.prt == Prt::It && st.stargate_range > 0)
        {
            500
        } else {
            0
        };
        let unlim_gate_bonus = if st.stargate_mass >= 10_000 { 250 } else { 0 };
        prt_bonus
            + st.driver_warp as i32 * 80
            + (st.stargate_range.min(2000) as i32) / 10
            + unlim_gate_bonus
    };

    match role {
        StarbaseRole::PacketCatcher => emp
            .designs
            .iter()
            .filter(|d| d.hull == HullId::OrbitalFort)
            .filter_map(|d| {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                (st.driver_warp > 0).then_some((d.id, st.driver_warp, st.cost.resources))
            })
            .max_by_key(|&(_, dw, res)| (dw, std::cmp::Reverse(res)))
            .map(|(id, _, _)| id),
        StarbaseRole::ArmedDock => emp
            .designs
            .iter()
            .filter(|d| matches!(d.hull, HullId::SpaceDock | HullId::OrbitalFort))
            .filter_map(|d| {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                let dps: u32 = st.weapons.iter().map(|w| w.damage_per_shot * w.count).sum();
                let ar_fort_pref = emp.race.prt == Prt::Ar && d.hull == HullId::OrbitalFort;
                st.is_armed()
                    .then_some((d.id, ar_fort_pref, st.shields + dps, d.id))
            })
            .max_by_key(|&(_, af, pwr, id)| (af, pwr, id))
            .map(|(id, _, _, _)| id),
        StarbaseRole::LightHub => {
            if emp.race.prt == Prt::Ar {
                emp.designs
                    .iter()
                    .filter(|d| {
                        hull_spec(d.hull).is_starbase && preferred_hull.is_none_or(|h| d.hull == h)
                    })
                    .max_by_key(|d| {
                        let hs = hull_spec(d.hull);
                        let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                        let unlim_dock_bonus = if hs.dock_capacity.is_none() { 2_000 } else { 0 };
                        let has_driver = st.driver_warp > 0;
                        let unlim_gate = st.stargate_mass >= 10_000;
                        let has_gate = st.stargate_range > 0;
                        let wpn_shd_parts: u32 = d
                            .slots
                            .iter()
                            .filter(|sl| {
                                matches!(
                                    component_spec(sl.component).kind,
                                    ComponentKind::Beam { .. }
                                        | ComponentKind::Torpedo { .. }
                                        | ComponentKind::Shield { .. }
                                        | ComponentKind::Armor { .. }
                                        | ComponentKind::Sharmor { .. }
                                )
                            })
                            .map(|sl| sl.count as u32)
                            .sum();
                        let max_lh_parts = match d.hull {
                            HullId::DeathStar => 38,
                            HullId::UltraStation => 28,
                            _ => 20,
                        };
                        let light_sized = wpn_shd_parts <= max_lh_parts;
                        let md5_driver = st.driver_warp == 5;
                        let wpn_dps: u32 =
                            st.weapons.iter().map(|w| w.damage_per_shot * w.count).sum();
                        (
                            unlim_dock_bonus,
                            light_sized,
                            md5_driver,
                            has_driver,
                            unlim_gate,
                            has_gate,
                            st.is_armed(),
                            st.shields + wpn_dps,
                            std::cmp::Reverse(st.cost.minerals.germanium),
                            std::cmp::Reverse(st.cost.resources),
                            d.id,
                        )
                    })
                    .map(|d| d.id)
            } else {
                emp.designs
                    .iter()
                    .filter(|d| {
                        hull_spec(d.hull).is_starbase && preferred_hull.is_none_or(|h| d.hull == h)
                    })
                    .max_by_key(|d| {
                        let hs = hull_spec(d.hull);
                        let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                        let unlim_dock_bonus = if hs.dock_capacity.is_none() { 2_000 } else { 0 };
                        let wpn_shd_parts: u32 = d
                            .slots
                            .iter()
                            .filter(|sl| {
                                matches!(
                                    component_spec(sl.component).kind,
                                    ComponentKind::Beam { .. }
                                        | ComponentKind::Torpedo { .. }
                                        | ComponentKind::Shield { .. }
                                        | ComponentKind::Armor { .. }
                                        | ComponentKind::Sharmor { .. }
                                )
                            })
                            .map(|sl| sl.count as u32)
                            .sum();
                        let light_bonus = if wpn_shd_parts <= 12 { 150 } else { 0 };
                        let tach_bonus = if emp.race.prt == Prt::Is && st.tachyon_detectors > 0 {
                            120
                        } else {
                            0
                        };
                        (
                            unlim_dock_bonus + score_orbital(d) + light_bonus + tach_bonus,
                            std::cmp::Reverse(st.cost.resources),
                            d.id,
                        )
                    })
                    .map(|d| d.id)
            }
        }
        StarbaseRole::Fortress => emp
            .designs
            .iter()
            .filter(|d| hull_spec(d.hull).is_starbase && preferred_hull.is_none_or(|h| d.hull == h))
            .max_by_key(|d| {
                let hs = hull_spec(d.hull);
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                let unlim_dock_bonus = if hs.dock_capacity.is_none() { 2_000 } else { 0 };
                unlim_dock_bonus
                    + hs.req_construction as i32 * 100
                    + score_orbital(d)
                    + st.cost.resources as i32
            })
            .map(|d| d.id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::galaxy::generate_galaxy;
    use sim_core::state::TechLevels;

    #[test]
    fn high_tech_weapon_and_elec_selectors_avoid_myopic_jammer_and_scanner_traps() {
        let mut g = generate_galaxy(7711, 24, 2);
        let threats = SeenThreatProfile::default();

        // 1. High-tech WM Battleship/Cruiser skips Range-0 MyopicDisruptor and prefers Capacitor over Jammer50 when no torpedoes are seen.
        let emp_wm = g.empires.get_mut(&1).unwrap();
        emp_wm.race.prt = Prt::Wm;
        emp_wm.tech = TechLevels::new(14, 22, 12, 14, 16, 10);
        for hull in [HullId::Cruiser, HullId::Battleship] {
            let design = build_warship_design_t2_with_map(
                emp_wm,
                hull,
                &threats,
                800.0,
                format!("WM {:?}", hull),
            )
            .expect("WM warship");
            assert!(
                !design
                    .slots
                    .iter()
                    .any(|s| s.component == ComponentId::MyopicDisruptor),
                "{:?} should not equip Range-0 MyopicDisruptor",
                hull
            );
            assert!(
                design.slots.iter().any(|s| matches!(
                    s.component,
                    ComponentId::EnergyCapacitor | ComponentId::FluxCapacitor
                )),
                "{:?} should equip a Capacitor when no enemy torpedoes seen: {:?}",
                hull,
                design.slots
            );
            assert!(
                !design
                    .slots
                    .iter()
                    .any(|s| s.component == ComponentId::Jammer50),
                "{:?} should not equip Jammer50 when no enemy torpedoes seen",
                hull
            );
        }

        // 2. High-tech SS Cruiser/Battleship mounts a Computer in its primary Electrical/ShEM slot, not a Scanner.
        let emp_ss = g.empires.get_mut(&2).unwrap();
        emp_ss.race.prt = Prt::Ss;
        emp_ss.tech = TechLevels::new(26, 26, 26, 26, 26, 26);
        for hull in [HullId::Cruiser, HullId::Battleship] {
            let hs = hull_spec(hull);
            let first_elec_idx = hs
                .slots
                .iter()
                .position(|s| s.slot_type == SlotType::Electrical)
                .or_else(|| {
                    hs.slots
                        .iter()
                        .position(|s| s.allowed_types.contains(&SlotType::Electrical))
                })
                .expect("has Electrical-capable slot");
            let design = build_warship_design_t2_with_map(
                emp_ss,
                hull,
                &threats,
                800.0,
                format!("SS {:?}", hull),
            )
            .expect("SS warship");
            let primary_elec = design
                .slots
                .iter()
                .find(|s| s.slot_index == first_elec_idx)
                .expect("primary Electrical slot assigned")
                .component;
            assert!(
                matches!(
                    primary_elec,
                    ComponentId::BattleNexus | ComponentId::SuperComputer
                ),
                "{:?} primary Electrical slot should be a Computer, got {:?}",
                hull,
                primary_elec
            );
            if hull == HullId::Cruiser {
                let st = compute_design_stats_for_race(&design, &emp_ss.tech, &emp_ss.race);
                assert!(
                    st.scanner_range >= 300.0,
                    "SS Cruiser General slot should carry a long-range scanner while ShEM #1 carries a Computer"
                );
            }
        }

        // 3. Flexible warship hulls with 0 dedicated Weapon slots (Frigate, Rogue) are still armed and strictly valid.
        for (prt, hull) in [(Prt::Joat, HullId::Frigate), (Prt::Ss, HullId::Rogue)] {
            let emp_flex = g.empires.get_mut(&2).unwrap();
            emp_flex.race.prt = prt;
            emp_flex.tech = TechLevels::new(14, 14, 14, 14, 14, 10);
            let design = build_warship_design_t2_with_map(
                emp_flex,
                hull,
                &threats,
                800.0,
                format!("Armed {:?}", hull),
            )
            .expect("flexible warship");
            assert!(
                validate_design_strict_for_race(&design, &emp_flex.tech, &emp_flex.race).is_ok(),
                "{:?} should pass strict validation",
                hull
            );
            let st = compute_design_stats_for_race(&design, &emp_flex.tech, &emp_flex.race);
            assert!(
                !st.weapons.is_empty(),
                "{:?} should arm primary General slot(s): {:?}",
                hull,
                design.slots
            );
        }
    }
}
