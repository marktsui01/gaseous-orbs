use crate::chunks::ArenaScorePoint;
use crate::protocol::GameResultSummary;
use serde::{Deserialize, Serialize};
use sim_core::rules::compute_empire_turn_stats;
use sim_core::state::{EmpireId, UniverseState};
use std::collections::{BTreeMap, BTreeSet};

pub const EARLY_VICTORY_RES_RATIO: u64 = 10;
pub const EARLY_VICTORY_CONSECUTIVE_TURNS: usize = 10;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SeriesScoreSummary {
    pub games_completed: usize,
    pub bot_wins: u32,
    pub bot_losses: u32,
    pub draws: u32,
    pub score_a: f64,
    pub mean_margin: f64,
}

pub fn normalized_margin(bot_score: u64, opp_score: u64) -> f64 {
    let b = bot_score as f64;
    let o = opp_score as f64;
    (b - o) / (b + o + 1.0)
}

fn game_outcome_score(g: &GameResultSummary) -> f64 {
    match g.winner_empire {
        Some(w) if w == g.bot_empire_id => 1.0,
        Some(_) => 0.0,
        None => 0.5,
    }
}

/// Computes mirrored pair score (`0.0`, `0.25`, `0.5`, `0.75`, or `1.0`).
/// A `1-1` split awards `0.75 / 0.25` when combined normalized score margin reaches `+-0.25`.
pub fn mirrored_pair_score(g1: &GameResultSummary, g2: &GameResultSummary) -> f64 {
    let w1 = g1.winner_empire == Some(g1.bot_empire_id);
    let w2 = g2.winner_empire == Some(g2.bot_empire_id);
    let l1 = g1.winner_empire.is_some() && !w1;
    let l2 = g2.winner_empire.is_some() && !w2;
    if w1 && w2 {
        return 1.0;
    }
    if l1 && l2 {
        return 0.0;
    }
    if (w1 && l2) || (l1 && w2) {
        if g1.forfeited || g2.forfeited {
            return 0.5;
        }
        let comb_bot = g1.bot_score.saturating_add(g2.bot_score);
        let comb_opp = g1.opp_score.saturating_add(g2.opp_score);
        let m = normalized_margin(comb_bot, comb_opp);
        if m >= 0.25 {
            return 0.75;
        }
        if m <= -0.25 {
            return 0.25;
        }
        return 0.5;
    }
    0.5 * (game_outcome_score(g1) + game_outcome_score(g2))
}

/// Summarizes a full or partial set of completed games in a mirrored series.
/// Completed pairs have weight `1.0`; a trailing single game has weight `0.5`.
pub fn summarize_series_games(games: &[GameResultSummary]) -> SeriesScoreSummary {
    if games.is_empty() {
        return SeriesScoreSummary::default();
    }
    let mut bot_wins = 0u32;
    let mut bot_losses = 0u32;
    let mut draws = 0u32;
    let mut margin_sum = 0.0;
    let mut by_pair: BTreeMap<usize, Vec<&GameResultSummary>> = BTreeMap::new();

    for g in games {
        match g.winner_empire {
            Some(w) if w == g.bot_empire_id => bot_wins += 1,
            Some(_) => bot_losses += 1,
            None => draws += 1,
        }
        margin_sum += normalized_margin(g.bot_score, g.opp_score);
        by_pair.entry(g.pair_index).or_default().push(g);
    }

    let mut weighted_points = 0.0;
    let mut total_weight = 0.0;
    for pair in by_pair.values() {
        if pair.len() >= 2 {
            weighted_points += mirrored_pair_score(pair[0], pair[1]);
            total_weight += 1.0;
        } else if let Some(single) = pair.first() {
            weighted_points += 0.5 * game_outcome_score(single);
            total_weight += 0.5;
        }
    }

    SeriesScoreSummary {
        games_completed: games.len(),
        bot_wins,
        bot_losses,
        draws,
        score_a: if total_weight > 0.0 {
            weighted_points / total_weight
        } else {
            0.0
        },
        mean_margin: margin_sum / (games.len() as f64),
    }
}

/// Returns `Some(winner)` if one empire held `>= 10x` the opponent's `annual_resources`
/// (with strictly positive resources) for `10` consecutive turns at the tail of `score_curve`.
pub fn resource_dominance_winner(score_curve: &[ArenaScorePoint]) -> Option<EmpireId> {
    if score_curve.len() < EARLY_VICTORY_CONSECUTIVE_TURNS {
        return None;
    }
    let window = &score_curve[score_curve.len() - EARLY_VICTORY_CONSECUTIVE_TURNS..];
    for pair in window.windows(2) {
        if pair[1].year != pair[0].year.saturating_add(1) {
            return None;
        }
    }
    let mut leader: Option<EmpireId> = None;
    for pt in window {
        let r1 = pt
            .stats
            .iter()
            .find(|s| s.empire_id == 1)
            .map(|s| s.annual_resources as u64)
            .unwrap_or(0);
        let r2 = pt
            .stats
            .iter()
            .find(|s| s.empire_id == 2)
            .map(|s| s.annual_resources as u64)
            .unwrap_or(0);
        let turn_leader = if r1 > 0 && r1 >= r2.saturating_mul(EARLY_VICTORY_RES_RATIO) {
            Some(1)
        } else if r2 > 0 && r2 >= r1.saturating_mul(EARLY_VICTORY_RES_RATIO) {
            Some(2)
        } else {
            None
        }?;
        match leader {
            None => leader = Some(turn_leader),
            Some(prev) if prev == turn_leader => {}
            Some(_) => return None,
        }
    }
    leader
}

/// Checks whether a 1v1 Arena match has concluded.
/// Returns `Some((winner_empire, score_e1, score_e2))` when finished via:
/// 1. Total planet elimination,
/// 2. Early resource dominance (`>= 10x` annual resources for `10` consecutive turns), or
/// 3. Turn cap (`year >= 2400 + max_turns`, higher score wins; tie = draw).
pub fn evaluate_arena_game_over(
    u: &UniverseState,
    max_turns: u32,
    score_curve: &[ArenaScorePoint],
) -> Option<(Option<EmpireId>, u64, u64)> {
    let stats = compute_empire_turn_stats(u);
    let score_e1 = stats
        .iter()
        .find(|s| s.empire_id == 1)
        .map(|s| s.score as u64)
        .unwrap_or(0);
    let score_e2 = stats
        .iter()
        .find(|s| s.empire_id == 2)
        .map(|s| s.score as u64)
        .unwrap_or(0);

    let alive: BTreeSet<EmpireId> = u.planets.iter().filter_map(|p| p.owner).collect();
    if alive.len() == 1 {
        let winner = alive.into_iter().next();
        return Some((winner, score_e1, score_e2));
    }
    if alive.is_empty() {
        return Some((None, score_e1, score_e2));
    }
    if let Some(winner) = resource_dominance_winner(score_curve) {
        return Some((Some(winner), score_e1, score_e2));
    }
    if u.year >= 2400u32.saturating_add(max_turns) {
        let winner = if score_e1 > score_e2 {
            Some(1)
        } else if score_e2 > score_e1 {
            Some(2)
        } else {
            None
        };
        return Some((winner, score_e1, score_e2));
    }
    None
}

/// Glicko-2 rating parameters (ready for Stage 2 League matchmaking).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Glicko2Rating {
    pub rating: f64,
    pub rd: f64,
    pub vol: f64,
}

impl Default for Glicko2Rating {
    fn default() -> Self {
        Self::default_new()
    }
}

impl Glicko2Rating {
    pub const SCALE: f64 = 173.7178;
    pub const TAU: f64 = 0.5;

    pub fn default_new() -> Self {
        Self {
            rating: 1500.0,
            rd: 350.0,
            vol: 0.06,
        }
    }

    pub fn update(&mut self, results: &[(Glicko2Rating, f64)]) {
        if results.is_empty() {
            // Rating deviation expands during inactivity.
            let phi = self.rd / Self::SCALE;
            let phi_star = (phi * phi + self.vol * self.vol).sqrt();
            self.rd = (phi_star * Self::SCALE).min(350.0);
            return;
        }
        let mu = (self.rating - 1500.0) / Self::SCALE;
        let phi = self.rd / Self::SCALE;
        let sigma = self.vol;

        let g = |phi_j: f64| -> f64 {
            1.0 / (1.0 + 3.0 * phi_j * phi_j / (std::f64::consts::PI * std::f64::consts::PI)).sqrt()
        };
        let e_fn = |mu_i: f64, mu_j: f64, phi_j: f64| -> f64 {
            1.0 / (1.0 + (-g(phi_j) * (mu_i - mu_j)).exp())
        };

        let mut v_inv = 0.0;
        let mut delta_sum = 0.0;
        for &(opp, score) in results {
            let mu_j = (opp.rating - 1500.0) / Self::SCALE;
            let phi_j = opp.rd / Self::SCALE;
            let gj = g(phi_j);
            let ej = e_fn(mu, mu_j, phi_j);
            v_inv += gj * gj * ej * (1.0 - ej);
            delta_sum += gj * (score - ej);
        }
        if v_inv <= 1e-12 {
            return;
        }
        let v = 1.0 / v_inv;
        let delta = v * delta_sum;

        // Solve volatility via Illinois algorithm (Glickman 2012, step 5).
        let a = (sigma * sigma).ln();
        let tau2 = Self::TAU * Self::TAU;
        let phi2 = phi * phi;
        let delta2 = delta * delta;
        let f = |x: f64| -> f64 {
            let ex = x.exp();
            let num = ex * (delta2 - phi2 - v - ex);
            let den = 2.0 * (phi2 + v + ex).powi(2);
            num / den - (x - a) / tau2
        };

        let mut low = a;
        let mut high = if delta2 > phi2 + v {
            (delta2 - phi2 - v).ln()
        } else {
            let mut k = 1.0;
            while f(a - k * Self::TAU) < 0.0 && k < 100.0 {
                k += 1.0;
            }
            a - k * Self::TAU
        };
        let mut f_low = f(low);
        let mut f_high = f(high);
        if low > high {
            std::mem::swap(&mut low, &mut high);
            std::mem::swap(&mut f_low, &mut f_high);
        }
        for _ in 0..60 {
            if (high - low).abs() <= 1e-6 {
                break;
            }
            let c = low + (low - high) * f_low / (f_high - f_low);
            let fc = f(c);
            if fc * f_high <= 0.0 {
                low = high;
                f_low = f_high;
            } else {
                f_low *= 0.5;
            }
            high = c;
            f_high = fc;
        }
        let sigma_prime = (low / 2.0).exp();
        let phi_star = (phi2 + sigma_prime * sigma_prime).sqrt();
        let phi_prime = 1.0 / ((1.0 / (phi_star * phi_star)) + (1.0 / v)).sqrt();
        let mu_prime = mu + phi_prime * phi_prime * delta_sum;

        self.rating = 1500.0 + Self::SCALE * mu_prime;
        self.rd = (Self::SCALE * phi_prime).clamp(30.0, 350.0);
        self.vol = sigma_prime;
    }
}
