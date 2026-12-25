use arena_core::{
    evaluate_arena_game_over, parse_stock_prt, prt_code, summarize_series_games, tier_pair_specs,
    validate_bot_state, ArenaScorePoint, BotTurnRequest, BotTurnResponse, GameResultSummary,
    GauntletTier, ARENA_PROTOCOL_VERSION, DEFAULT_MAX_ARENA_TURNS, DEFAULT_TIME_BUDGET_MS,
};
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde_json::{json, Value};
use sim_ai::{plan_turn_with_profile, profile_for, AiArchetype};
use sim_core::galaxy::generate_galaxy_with_custom_races;
use sim_core::planet_names::PlanetNameTheme;
use sim_core::rules::race_preset;
use sim_core::state::{AiCheeseStrategy, EmpireId, EmpireOrders};
use sim_core::turn::resolve_turn;
use sim_core::visibility::build_player_view;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

fn parse_str<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == key).map(|w| w[1].as_str())
}

fn parse_u64(args: &[String], key: &str) -> Option<u64> {
    parse_str(args, key).and_then(|s| s.parse::<u64>().ok())
}

struct StdioBot {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl StdioBot {
    fn spawn(cmd_line: &str) -> Result<Self, String> {
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(cmd_line)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("Failed to spawn bot '{}': {}", cmd_line, e))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Failed to open bot stdin".to_string())?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| "Failed to open bot stdout".to_string())?,
        );
        Ok(Self {
            child,
            stdin,
            stdout,
        })
    }

    fn call_turn(&mut self, req_json: &str) -> Result<BotTurnResponse, String> {
        writeln!(self.stdin, "{}", req_json)
            .map_err(|e| format!("Failed writing to bot stdin: {}", e))?;
        self.stdin
            .flush()
            .map_err(|e| format!("Failed flushing bot stdin: {}", e))?;
        let mut line = String::new();
        let n = self
            .stdout
            .read_line(&mut line)
            .map_err(|e| format!("Failed reading from bot stdout: {}", e))?;
        if n == 0 {
            return Err("Bot closed stdout unexpectedly (EOF)".to_string());
        }
        let resp: BotTurnResponse = serde_json::from_str(line.trim())
            .map_err(|e| format!("Invalid BotTurnResponse JSON: {}", e))?;
        validate_bot_state(&resp.bot_state)?;
        Ok(resp)
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for StdioBot {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn run_arena_local(args: &[String]) {
    let Some(cmd) = parse_str(args, "--cmd") else {
        eprintln!(
            "Usage: sim_cli arena-local --cmd \"<bot command>\" --prt <prt> [--tier silver] [--max-turns 500] [--pairs N] [--seed S]"
        );
        std::process::exit(2);
    };
    let prt_raw = parse_str(args, "--prt").unwrap_or("joat");
    let Some(bot_prt) = parse_stock_prt(prt_raw) else {
        eprintln!("Invalid --prt '{}' (expected He, Ss, Wm, Ca, Is, Sd, Pp, It, Ar, or Joat)", prt_raw);
        std::process::exit(2);
    };
    let tier_raw = parse_str(args, "--tier").unwrap_or("silver");
    let Some(tier) = GauntletTier::parse(tier_raw) else {
        eprintln!("Invalid --tier '{}' (expected bronze, silver, gold, or platinum)", tier_raw);
        std::process::exit(2);
    };
    let max_turns = parse_u64(args, "--max-turns").unwrap_or(DEFAULT_MAX_ARENA_TURNS as u64) as u32;
    let base_seed = parse_u64(args, "--seed").unwrap_or(1001);
    let all_pairs = tier_pair_specs(tier);
    let pair_count = parse_u64(args, "--pairs")
        .map(|p| (p as usize).clamp(1, all_pairs.len()))
        .unwrap_or(all_pairs.len());
    let total_games = pair_count * 2;

    println!(
        "=== Arena Local ({}) | PRT={} | {} pairs ({} games) | max_turns={} ===",
        tier.display_name(),
        prt_code(bot_prt),
        pair_count,
        total_games,
        max_turns
    );

    let mut bot = match StdioBot::spawn(cmd) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{}", e);
            std::process::exit(1);
        }
    };

    let mut results = Vec::new();
    for (pair_idx, spec) in all_pairs.iter().take(pair_count).enumerate() {
        let pair_seed = base_seed.wrapping_add((pair_idx as u64).wrapping_mul(10_007));
        for seat in 0..2 {
            let game_index = pair_idx * 2 + seat;
            let bot_eid: EmpireId = if seat == 0 { 1 } else { 2 };
            let opp_eid: EmpireId = if bot_eid == 1 { 2 } else { 1 };
            let (w, h) = spec.map_size.dimensions();
            let mut races = BTreeMap::new();
            races.insert(bot_eid, race_preset(bot_prt));
            races.insert(opp_eid, race_preset(spec.opp_prt));
            let mut names = BTreeMap::new();
            names.insert(bot_eid, "LocalBot".to_string());
            names.insert(opp_eid, spec.opp_label.to_string());
            let mut u = generate_galaxy_with_custom_races(
                pair_seed,
                spec.num_planets,
                2,
                w,
                h,
                &races,
                &names,
                PlanetNameTheme::Astronomical,
            );
            if let Some(opp_emp) = u.empires.get_mut(&opp_eid) {
                opp_emp.ai_difficulty = spec.opp_difficulty;
                opp_emp.ai_cheese = spec.opp_cheese;
            }
            let arch = match spec.opp_cheese {
                Some(AiCheeseStrategy::FrigateRush) => AiArchetype::FrigateRushCheese,
                Some(AiCheeseStrategy::EcoTurtle) => AiArchetype::PureEcoTurtle,
                Some(AiCheeseStrategy::PacketSpam) => AiArchetype::PacketSpamCheese,
                Some(AiCheeseStrategy::MineWall) => AiArchetype::MineWallCheese,
                None => AiArchetype::Standard(spec.opp_difficulty),
            };
            let opp_profile = profile_for(arch, spec.opp_prt);

            let mut bot_state: Option<String> = None;
            let mut faults = 0u32;
            let mut consec_faults = 0u32;
            let mut score_curve = vec![ArenaScorePoint {
                year: u.year,
                stats: sim_core::rules::compute_empire_turn_stats(&u),
            }];
            let (winner, s1, s2) = loop {
                let view = build_player_view(&u, bot_eid).expect("bot view");
                let req = BotTurnRequest {
                    protocol_version: ARENA_PROTOCOL_VERSION,
                    match_id: format!("local_{}_{}", tier.as_str(), game_index),
                    game_index,
                    total_games,
                    turn_index: u.year.saturating_sub(2400),
                    year: u.year,
                    time_budget_ms: DEFAULT_TIME_BUDGET_MS,
                    fuel_budget: None,
                    bot_state: bot_state.clone(),
                    view,
                };
                let req_json = serde_json::to_string(&req).expect("serialize BotTurnRequest");
                let bot_orders = match bot.call_turn(&req_json) {
                    Ok(resp) => {
                        consec_faults = 0;
                        bot_state = resp.bot_state;
                        resp.orders
                    }
                    Err(e) => {
                        faults += 1;
                        consec_faults += 1;
                        eprintln!("  [G{} Yr {}] Bot fault ({}): {}", game_index + 1, u.year, faults, e);
                        EmpireOrders::default()
                    }
                };
                let mut all_orders = BTreeMap::new();
                all_orders.insert(bot_eid, bot_orders);
                if let Some(opp_view) = build_player_view(&u, opp_eid) {
                    let ai_seed = pair_seed
                        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                        .wrapping_add((u.year as u64) << 12)
                        ^ (opp_eid as u64);
                    let mut rng = ChaCha8Rng::seed_from_u64(ai_seed);
                    all_orders.insert(opp_eid, plan_turn_with_profile(&opp_view, &opp_profile, &mut rng));
                }
                resolve_turn(&mut u, &all_orders);
                score_curve.push(ArenaScorePoint {
                    year: u.year,
                    stats: sim_core::rules::compute_empire_turn_stats(&u),
                });
                if consec_faults >= 5 {
                    let st = sim_core::rules::compute_empire_turn_stats(&u);
                    let sc1 = st.iter().find(|s| s.empire_id == 1).map(|s| s.score as u64).unwrap_or(0);
                    let sc2 = st.iter().find(|s| s.empire_id == 2).map(|s| s.score as u64).unwrap_or(0);
                    break (Some(opp_eid), sc1, sc2);
                }
                if let Some(done) = evaluate_arena_game_over(&u, max_turns, &score_curve) {
                    break done;
                }
            };

            let (bot_score, opp_score) = if bot_eid == 1 { (s1, s2) } else { (s2, s1) };
            let outcome = match winner {
                Some(id) if id == bot_eid => "WIN",
                Some(_) => "LOSS",
                None => "DRAW",
            };
            println!(
                "  G{}/{} (Pair {} E{}) vs {:22} => {:4} | Yr {} | {} vs {} | faults={}",
                game_index + 1,
                total_games,
                pair_idx + 1,
                bot_eid,
                spec.opp_label,
                outcome,
                u.year,
                bot_score,
                opp_score,
                faults
            );
            results.push(GameResultSummary {
                game_index,
                pair_index: pair_idx,
                bot_empire_id: bot_eid,
                opp_prt: prt_code(spec.opp_prt).to_string(),
                opp_label: spec.opp_label.to_string(),
                map_size: spec.map_size_str().to_string(),
                winner_empire: winner,
                bot_score,
                opp_score,
                final_year: u.year,
                bot_planets: u.planets.iter().filter(|p| p.owner == Some(bot_eid)).count() as u32,
                opp_planets: u.planets.iter().filter(|p| p.owner == Some(opp_eid)).count() as u32,
                fault_count: faults,
                forfeited: consec_faults >= 5,
            });
        }
    }

    let agg = summarize_series_games(&results);
    println!(
        "=== DONE: W={} L={} D={} | Series Score={:.1}% | Mean Margin={:+.3} ===",
        agg.bot_wins,
        agg.bot_losses,
        agg.draws,
        agg.score_a * 100.0,
        agg.mean_margin
    );
}

fn fetch_resume_turn(url: &str, auth_hdr: &str, series_id: i64) -> Result<Value, (Option<u16>, String)> {
    match ureq::get(&format!("{}/api/arena/v1/runs/{}/turn", url, series_id))
        .set("Authorization", auth_hdr)
        .call()
    {
        Ok(r) => r
            .into_json()
            .map_err(|e| (None, format!("parse resume turn response: {}", e))),
        Err(ureq::Error::Status(code, r)) => Err((Some(code), r.into_string().unwrap_or_default())),
        Err(e) => Err((None, e.to_string())),
    }
}

fn print_completed_series_summary(url: &str, series_id: i64) {
    if let Ok(r) = ureq::get(&format!("{}/api/arena/v1/series/{}", url, series_id)).call() {
        if let Ok(val) = r.into_json::<Value>() {
            if let Some(sum) = val.get("series") {
                println!(
                    "=== SERIES #{} {}: W={} L={} D={} | Score={:.1}% | Margin={:+.3} ===",
                    series_id,
                    sum["status"].as_str().unwrap_or("?").to_ascii_uppercase(),
                    sum["bot_wins"].as_u64().unwrap_or(0),
                    sum["bot_losses"].as_u64().unwrap_or(0),
                    sum["draws"].as_u64().unwrap_or(0),
                    sum["score_a"].as_f64().unwrap_or(0.0) * 100.0,
                    sum["mean_margin"].as_f64().unwrap_or(0.0),
                );
            }
        }
    }
}

pub fn run_arena_bridge(args: &[String]) {
    let url = parse_str(args, "--url")
        .unwrap_or("http://127.0.0.1:3000")
        .trim_end_matches('/');
    let Some(token) = parse_str(args, "--token") else {
        eprintln!("Missing --token <stars_...>");
        std::process::exit(2);
    };
    let Some(cmd) = parse_str(args, "--cmd") else {
        eprintln!(
            "Usage: sim_cli arena-bridge --url <url> --token <stars_...> (--bot-id <id> | --series-id <id>) --cmd \"<bot>\" [--tier silver] [--max-turns 500] [--pairs N]"
        );
        std::process::exit(2);
    };
    let auth_hdr = format!("Bearer {}", token);
    let resume_series_id = parse_u64(args, "--series-id");

    let mut cur: Value = if let Some(sid) = resume_series_id {
        match fetch_resume_turn(url, &auth_hdr, sid as i64) {
            Ok(v) => v,
            Err((Some(code), body)) => {
                eprintln!("Resume series #{} failed (HTTP {}): {}", sid, code, body);
                std::process::exit(1);
            }
            Err((None, err)) => {
                eprintln!("Resume series #{} network error: {}", sid, err);
                std::process::exit(1);
            }
        }
    } else {
        let Some(bot_id) = parse_u64(args, "--bot-id") else {
            eprintln!("Missing --bot-id <id> (or pass --series-id <id> to resume)");
            std::process::exit(2);
        };
        let mut start_body = json!({ "bot_id": bot_id as i64 });
        if let Some(tier) = parse_str(args, "--tier") {
            start_body["tier"] = json!(tier);
        }
        if let Some(mt) = parse_u64(args, "--max-turns") {
            start_body["max_turns"] = json!(mt as u32);
        }
        if let Some(p) = parse_u64(args, "--pairs") {
            start_body["practice_pairs"] = json!(p as usize);
        }
        let start_resp = ureq::post(&format!("{}/api/arena/v1/runs", url))
            .set("Authorization", &auth_hdr)
            .send_json(start_body);
        match start_resp {
            Ok(r) => r.into_json().expect("parse start run response"),
            Err(ureq::Error::Status(code, r)) => {
                eprintln!("Start run failed (HTTP {}): {}", code, r.into_string().unwrap_or_default());
                std::process::exit(1);
            }
            Err(e) => {
                eprintln!("Start run network error: {}", e);
                std::process::exit(1);
            }
        }
    };

    let series_id = cur["series_id"].as_i64().expect("series_id");
    let total_games = cur["total_games"].as_u64().unwrap_or(0);
    if resume_series_id.is_some() {
        println!(
            "Resumed Arena series #{} at G{}/{} Yr {}",
            series_id,
            cur["game_index"].as_u64().unwrap_or(0) + 1,
            total_games,
            cur["turn_request"]["year"].as_u64().unwrap_or(0),
        );
    } else {
        println!(
            "Started Arena series #{} (tier={}, ranked={}, total_games={})",
            series_id,
            cur["tier"].as_str().unwrap_or("?"),
            cur["ranked"].as_bool().unwrap_or(false),
            total_games
        );
    }

    let mut bot = match StdioBot::spawn(cmd) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{}", e);
            let _ = ureq::post(&format!("{}/api/arena/v1/runs/{}/abandon", url, series_id))
                .set("Authorization", &auth_hdr)
                .call();
            std::process::exit(1);
        }
    };

    loop {
        let req_val = &cur["turn_request"];
        let req_json = serde_json::to_string(req_val).expect("serialize turn_request");
        let (orders, bot_state, fault) = match bot.call_turn(&req_json) {
            Ok(resp) => (resp.orders, resp.bot_state, false),
            Err(e) => {
                eprintln!(
                    "  [G{} Yr {}] Bot fault: {}",
                    req_val["game_index"].as_u64().unwrap_or(0) + 1,
                    req_val["year"].as_u64().unwrap_or(0),
                    e
                );
                (EmpireOrders::default(), None, true)
            }
        };
        let step_body = json!({
            "game_index": req_val["game_index"],
            "year": req_val["year"],
            "orders": orders,
            "bot_state": bot_state,
            "fault": fault,
        });
        let mut retries_429 = 0u32;
        let mut recovery_attempts = 0u32;
        let mut resumed_turn = false;
        cur = loop {
            let step_resp = ureq::post(&format!("{}/api/arena/v1/runs/{}/step", url, series_id))
                .set("Authorization", &auth_hdr)
                .send_json(step_body.clone());
            match step_resp {
                Ok(r) => break r.into_json().expect("parse step response"),
                Err(ureq::Error::Status(429, _)) if retries_429 < 20 => {
                    retries_429 += 1;
                    std::thread::sleep(std::time::Duration::from_millis(150));
                }
                Err(ureq::Error::Status(409, r)) => {
                    let body = r.into_string().unwrap_or_default();
                    match fetch_resume_turn(url, &auth_hdr, series_id) {
                        Ok(next) => {
                            eprintln!(
                                "  [recover] 409 ({}), resumed series #{} at G{} Yr {}",
                                body,
                                series_id,
                                next["game_index"].as_u64().unwrap_or(0) + 1,
                                next["turn_request"]["year"].as_u64().unwrap_or(0),
                            );
                            resumed_turn = true;
                            break next;
                        }
                        Err((Some(409), _)) => {
                            print_completed_series_summary(url, series_id);
                            return;
                        }
                        Err((_, err)) => {
                            eprintln!("Step 409 ({}) and resume failed: {}", body, err);
                            std::process::exit(1);
                        }
                    }
                }
                Err(ureq::Error::Status(code, r)) => {
                    eprintln!("Step failed (HTTP {}): {}", code, r.into_string().unwrap_or_default());
                    std::process::exit(1);
                }
                Err(e) if recovery_attempts < 3 => {
                    recovery_attempts += 1;
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    match fetch_resume_turn(url, &auth_hdr, series_id) {
                        Ok(next) => {
                            eprintln!(
                                "  [recover] transient error ({}), resumed series #{} at G{} Yr {}",
                                e,
                                series_id,
                                next["game_index"].as_u64().unwrap_or(0) + 1,
                                next["turn_request"]["year"].as_u64().unwrap_or(0),
                            );
                            resumed_turn = true;
                            break next;
                        }
                        Err((Some(409), _)) => {
                            print_completed_series_summary(url, series_id);
                            return;
                        }
                        Err((_, err)) => {
                            eprintln!("Step network error ({}) and resume failed: {}", e, err);
                            if recovery_attempts >= 3 {
                                std::process::exit(1);
                            }
                        }
                    }
                }
                Err(e) => {
                    eprintln!("Step network error: {}", e);
                    std::process::exit(1);
                }
            }
        };
        if resumed_turn {
            continue;
        }

        let status = cur["status"].as_str().unwrap_or("playing");
        if status == "next_game" || status == "completed" {
            if let Some(cg) = cur.get("completed_game") {
                let gi = cg["game_index"].as_u64().unwrap_or(0);
                let bot_eid = cg["bot_empire_id"].as_u64().unwrap_or(1);
                let win = cg["winner_empire"].as_u64();
                let res_lbl = match win {
                    Some(w) if w == bot_eid => "WIN",
                    Some(_) => "LOSS",
                    None => "DRAW",
                };
                println!(
                    "  G{}/{} vs {:20} => {:4} | Yr {} | {} vs {} | faults={}",
                    gi + 1,
                    total_games,
                    cg["opp_label"].as_str().unwrap_or("?"),
                    res_lbl,
                    cg["final_year"].as_u64().unwrap_or(0),
                    cg["bot_score"].as_u64().unwrap_or(0),
                    cg["opp_score"].as_u64().unwrap_or(0),
                    cg["fault_count"].as_u64().unwrap_or(0),
                );
            }
        }
        if status == "completed" {
            if let Some(sum) = cur.get("series_summary") {
                println!(
                    "=== SERIES #{} COMPLETE: W={} L={} D={} | Score={:.1}% | Margin={:+.3} ===",
                    series_id,
                    sum["bot_wins"].as_u64().unwrap_or(0),
                    sum["bot_losses"].as_u64().unwrap_or(0),
                    sum["draws"].as_u64().unwrap_or(0),
                    sum["score_a"].as_f64().unwrap_or(0.0) * 100.0,
                    sum["mean_margin"].as_f64().unwrap_or(0.0),
                );
            }
            if let Some(p) = cur["promoted_to"].as_str() {
                println!("  >>> PROMOTED to {}!", p);
            } else if let Some(d) = cur["demoted_to"].as_str() {
                println!("  >>> DEMOTED to {}.", d);
            }
            break;
        }
    }
}
