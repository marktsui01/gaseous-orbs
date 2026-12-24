use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = serde_json::from_str(trimmed).expect("valid BotTurnRequest JSON");
        let turn_idx = req["turn_index"].as_u64().unwrap_or(0);
        let mut planet_queues = serde_json::Map::new();
        if let Some(planets) = req["view"]["owned_planets"].as_array() {
            for p in planets {
                let is_empty = p["queue"].as_array().is_some_and(|q| q.is_empty());
                if is_empty {
                    if let Some(pid) = p["id"].as_u64() {
                        let zero_cost = json!({
                            "resources": 0,
                            "minerals": { "ironium": 0, "boranium": 0, "germanium": 0 }
                        });
                        planet_queues.insert(
                            pid.to_string(),
                            json!([
                                { "kind": "AutoFactory", "count": 50, "partial_paid": zero_cost },
                                { "kind": "AutoMine", "count": 50, "partial_paid": zero_cost }
                            ]),
                        );
                    }
                }
            }
        }
        let resp = json!({
            "orders": {
                "research_field": if turn_idx % 2 == 0 { "Energy" } else { "Propulsion" },
                "research_pct": 25,
                "planet_queues": planet_queues,
                "fleet_waypoints": {},
                "fleet_battle_plans": {},
                "new_designs": [],
                "delete_designs": []
            },
            "bot_state": req["bot_state"],
        });
        writeln!(out, "{}", resp).expect("write response");
        out.flush().expect("flush stdout");
    }
}
