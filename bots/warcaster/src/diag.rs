use bot_kit::sim_core::rules::compute_design_stats_for_race;
use bot_kit::sim_core::state::*;
use bot_kit::Turn;
use std::collections::BTreeMap;
pub fn battles(turn: &Turn) {
    let v = &turn.view;
    let me = v.empire.id;
    for r in v.recent_replays.iter().filter(|r| r.year + 1 == v.year) {
        let mut lost: BTreeMap<u32, u32> = BTreeMap::new();
        for e in &r.events {
            if let BattleEvent::FireBeam { target, kills, .. } | BattleEvent::FireTorpedo { target, kills, .. } = e {
                *lost.entry(*target).or_default() += kills;
            }
        }
        // [mine, theirs] => cost, lost, armed ships
        let mut a = [[0u64; 3]; 2];
        let mut sb = [0; 2];
        for s in &r.initial_stacks {
            let st = compute_design_stats_for_race(&s.design, &v.empire.tech, &v.empire.race);
            let c = (st.cost.resources + st.cost.minerals.total()) as u64;
            let i = usize::from(s.empire_id != me);
            a[i][0] += c * s.count as u64;
            a[i][1] += c * lost.get(&s.stack_id).copied().unwrap_or(0) as u64;
            if st.is_starbase { sb[i] = if lost.contains_key(&s.stack_id) && lost[&s.stack_id] > 0 { 2 } else { 1 } } else if st.is_armed() { a[i][2] += s.count as u64 }
        }
        let own = v.owned_planets.iter().any(|p| (p.x - r.location_x).hypot(p.y - r.location_y) < 1.0);
        let enemy_near = v.planet_reports.iter().any(|p| (p.x - r.location_x).hypot(p.y - r.location_y) < 1.0 && p.intel.as_ref().and_then(|i| i.owner).is_some_and(|o| o != me));
        let kind = if sb[1] > 0 { "siege" } else if sb[0] > 0 { "homesb" } else if a[1][2] == 0 { "hunt" } else if a[0][2] == 0 { if enemy_near { "preyEnemyWorld" } else if own { "preyHome" } else if r.planet_name.is_some() { "preyNeutral" } else { "preySpace" } }
          else if v.owned_planets.iter().any(|p| (p.x - r.location_x).hypot(p.y - r.location_y) < 1.0) { "homefield" }
          else if r.planet_name.is_some() { "raid" } else { "space" };
        if a[0][2] == 0 { for s in r.initial_stacks.iter().filter(|s| s.empire_id == me) {
            let st = compute_design_stats_for_race(&s.design, &v.empire.tech, &v.empire.race);
            let role = if st.is_starbase { "base" } else if st.bomb_power + st.bomb_smart_pop > 0 { "bomber" } else if st.can_colonize { "colonizer" } else if st.mining_rate > 0 { "miner" } else if !st.mine_layers.is_empty() { "layer" } else if st.cargo_capacity >= 50 { "freighter" } else { "other" };
            eprintln!("P {} {} {}", role, lost.get(&s.stack_id).copied().unwrap_or(0), (st.cost.resources + st.cost.minerals.total()) * lost.get(&s.stack_id).copied().unwrap_or(0));
        } }
        if kind == "space" && a[0][1] > a[1][1] + 3000 {
            eprintln!("L {} size {} my {} {} n {} opp {} {} n {}", v.year, v.width, a[0][0], a[0][1], a[0][2], a[1][0], a[1][1], a[1][2]);
        }
        eprintln!("B {} {} my {} {} {} opp {} {} {} sb {} {} dec {}", v.year, kind, a[0][0], a[0][1], a[0][2], a[1][0], a[1][1], a[1][2], sb[0], sb[1], (v.year-2400)/40);
    }
}
