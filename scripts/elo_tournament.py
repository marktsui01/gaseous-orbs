#!/usr/bin/env python3
import argparse
import json
import math
import os
import random
import subprocess
import time
from collections import defaultdict

PRTS = ["He", "Ss", "Wm", "Ca", "Is", "Sd", "Pp", "It", "Ar", "Joat"]


def fit_bradley_terry(names, wins_mat, games_mat, anchor_name, prior_w=0.25, iters=300):
    n = len(names)
    s = [1.0] * n
    for _ in range(iters):
        new_s = [0.0] * n
        for i in range(n):
            w_i = prior_w
            d_i = (2.0 * prior_w) / (s[i] + 1.0)
            for j in range(n):
                if i == j or games_mat[i][j] == 0:
                    continue
                w_i += wins_mat[i][j]
                d_i += games_mat[i][j] / (s[i] + s[j])
            new_s[i] = max(1e-9, w_i / max(1e-12, d_i))
        max_diff = max(abs(new_s[i] - s[i]) / max(1e-9, s[i]) for i in range(n))
        s = new_s
        if max_diff < 1e-8:
            break

    scale = 400.0 / math.log(10.0)
    raw = [scale * math.log(val) for val in s]
    anchor_idx = names.index(anchor_name) if anchor_name in names else 0
    shift = 1000.0 - raw[anchor_idx]
    return [r + shift for r in raw]


def compute_bootstrap_cis(names, pair_outcomes, anchor_name, resamples=350):
    rng = random.Random(20261210)
    n = len(names)
    idx_of = {name: i for i, name in enumerate(names)}
    pair_lists = list(pair_outcomes.items())
    samples = [[] for _ in range(n)]

    for _ in range(resamples):
        w_mat = [[0.0] * n for _ in range(n)]
        g_mat = [[0.0] * n for _ in range(n)]
        for (a, b), outcomes in pair_lists:
            i, j = idx_of[a], idx_of[b]
            k = len(outcomes)
            if k == 0:
                continue
            wins_a = sum(outcomes[rng.randrange(k)] for _ in range(k))
            w_mat[i][j] += wins_a
            w_mat[j][i] += k - wins_a
            g_mat[i][j] += k
            g_mat[j][i] += k
        elos = fit_bradley_terry(names, w_mat, g_mat, anchor_name, prior_w=0.25, iters=120)
        for i in range(n):
            samples[i].append(elos[i])

    cis = []
    for i in range(n):
        arr = sorted(samples[i])
        lo = arr[max(0, int(0.025 * len(arr)))]
        hi = arr[min(len(arr) - 1, int(0.975 * len(arr)))]
        cis.append((lo, hi))
    return cis


def run_pair(sim_cli, size, seeds, turns, workers, pair_dir, a, b):
    key = f"{a['name']}__vs__{b['name']}"
    done_marker = os.path.join(pair_dir, f"{key}.done")
    final_jsonl = os.path.join(pair_dir, f"{key}.jsonl")
    tmp_jsonl = os.path.join(pair_dir, f"{key}.tmp.jsonl")

    if os.path.exists(done_marker) and os.path.exists(final_jsonl):
        return final_jsonl, True

    if os.path.exists(tmp_jsonl):
        os.remove(tmp_jsonl)

    cmd = [
        sim_cli,
        "matrix",
        "--mode",
        "mirror-duels",
        "--size",
        size,
        "--seeds",
        str(seeds),
        "--turns",
        str(turns),
        "--workers",
        str(workers),
        "--champ",
        a.get("archetype", "expert"),
        "--champ-bin",
        a["bin"],
        "--cand",
        b.get("archetype", "expert"),
        "--cand-bin",
        b["bin"],
        "--summary-jsonl",
        tmp_jsonl,
        "--json-summary",
    ]
    t0 = time.time()
    proc = subprocess.run(cmd, check=True, text=True, capture_output=True)
    expected = len(PRTS) * seeds * 2
    with open(tmp_jsonl) as fh:
        lines = [ln for ln in fh if ln.strip()]
    if len(lines) != expected:
        raise RuntimeError(
            f"Pair {key} wrote {len(lines)} lines, expected {expected}. stderr:\n{proc.stderr}"
        )
    os.replace(tmp_jsonl, final_jsonl)
    with open(done_marker, "w") as fh:
        fh.write(f"ok {len(lines)} wall={time.time() - t0:.2f}s\n")
    return final_jsonl, False


def main():
    ap = argparse.ArgumentParser(description="Resumable Cross-Era Bradley-Terry Elo Tournament")
    ap.add_argument("--manifest", required=True)
    ap.add_argument("--sim-cli", default="./target/fast-bench/sim_cli")
    ap.add_argument("--size", default="small")
    ap.add_argument("--seeds", type=int, default=2)
    ap.add_argument("--turns", type=int, default=300)
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--out-dir", required=True)
    ap.add_argument("--only-anchors", default="")
    ap.add_argument("--resume", action="store_true")
    args = ap.parse_args()

    with open(args.manifest) as fh:
        anchors = json.load(fh)
    if args.only_anchors.strip():
        wanted = [x.strip() for x in args.only_anchors.split(",") if x.strip()]
        by_name = {a["name"]: a for a in anchors}
        anchors = [by_name[w] for w in wanted]

    os.makedirs(args.out_dir, exist_ok=True)
    pair_dir = os.path.join(args.out_dir, "pairs")
    os.makedirs(pair_dir, exist_ok=True)

    pairs = []
    for i in range(len(anchors)):
        for j in range(i + 1, len(anchors)):
            pairs.append((anchors[i], anchors[j]))

    print(
        f"=== ELO TOURNAMENT | size={args.size} | anchors={len(anchors)} | pairs={len(pairs)} | seeds={args.seeds} turns={args.turns} ===",
        flush=True,
    )

    pair_files = []
    for idx, (a, b) in enumerate(pairs, 1):
        key = f"{a['name']}__vs__{b['name']}"
        if not args.resume:
            done_m = os.path.join(pair_dir, f"{key}.done")
            if os.path.exists(done_m):
                os.remove(done_m)
        t0 = time.time()
        pf, cached = run_pair(
            args.sim_cli, args.size, args.seeds, args.turns, args.workers, pair_dir, a, b
        )
        pair_files.append((a["name"], b["name"], pf))
        status = "CACHED" if cached else f"{time.time() - t0:.1f}s"
        print(f"  [{idx:>2}/{len(pairs)}] {a['name']} vs {b['name']} -> {status}", flush=True)

    names = [a["name"] for a in anchors]
    idx_of = {name: i for i, name in enumerate(names)}
    n = len(names)
    base_anchor = "v0_legacy" if "v0_legacy" in idx_of else names[0]

    wins_mat = [[0.0] * n for _ in range(n)]
    games_mat = [[0.0] * n for _ in range(n)]
    pair_outcomes = defaultdict(list)

    prt_wins = {p: [[0.0] * n for _ in range(n)] for p in PRTS}
    prt_games = {p: [[0.0] * n for _ in range(n)] for p in PRTS}

    blunder_agg = defaultdict(lambda: defaultdict(lambda: defaultdict(float)))
    blunder_cnt = defaultdict(lambda: defaultdict(int))
    outcome_agg = defaultdict(lambda: defaultdict(float))
    outcome_cnt = defaultdict(int)

    matches_path = os.path.join(args.out_dir, "matches.jsonl")
    with open(matches_path, "w") as mfh:
        for a_name, b_name, pf in pair_files:
            ia, ib = idx_of[a_name], idx_of[b_name]
            with open(pf) as pfh:
                for ln in pfh:
                    if not ln.strip():
                        continue
                    rec = json.loads(ln)
                    prt = rec["cand_prt"]
                    b_won = bool(rec["cand_won"])
                    a_won = not b_won

                    games_mat[ia][ib] += 1.0
                    games_mat[ib][ia] += 1.0
                    wins_mat[ia][ib] += 1.0 if a_won else 0.0
                    wins_mat[ib][ia] += 1.0 if b_won else 0.0
                    pair_outcomes[(a_name, b_name)].append(1 if a_won else 0)

                    prt_games[prt][ia][ib] += 1.0
                    prt_games[prt][ib][ia] += 1.0
                    prt_wins[prt][ia][ib] += 1.0 if a_won else 0.0
                    prt_wins[prt][ib][ia] += 1.0 if b_won else 0.0

                    # Record match row cleanly
                    norm = {
                        "anchor_a": a_name,
                        "anchor_b": b_name,
                        "prt": prt,
                        "seed": rec["seed"],
                        "mirror": rec["mirror"],
                        "a_won": a_won,
                        "ended_by_elim": rec["ended_by_elim"],
                        "end_turn": rec["end_turn"],
                        "a_end_col": rec["champ_end_col"],
                        "b_end_col": rec["cand_end_col"],
                        "a_tech": rec["champ_tech"],
                        "b_tech": rec["cand_tech"],
                        "a_kills": rec["cand_losses"],
                        "b_kills": rec["cand_kills"],
                        "a_sb_losses": rec.get("champ_sb_losses", 0),
                        "a_open_losses": rec.get("champ_open_losses", 0),
                        "b_sb_losses": rec.get("cand_sb_losses", 0),
                        "b_open_losses": rec.get("cand_open_losses", 0),
                        "a_yr2480": rec.get("champ_yr2480"),
                        "b_yr2480": rec.get("cand_yr2480"),
                        "a_yr2550": rec.get("champ_yr2550"),
                        "b_yr2550": rec.get("cand_yr2550"),
                        "a_final": rec.get("champ_final"),
                        "b_final": rec.get("cand_final"),
                    }
                    mfh.write(json.dumps(norm) + "\n")

                    for side_name, won, col, tech, kills, losses, sbl, opl, yr2480 in [
                        (
                            a_name,
                            a_won,
                            rec["champ_end_col"],
                            rec["champ_tech"],
                            rec["cand_losses"],
                            rec["cand_kills"],
                            rec.get("champ_sb_losses", 0),
                            rec.get("champ_open_losses", 0),
                            rec.get("champ_yr2480"),
                        ),
                        (
                            b_name,
                            b_won,
                            rec["cand_end_col"],
                            rec["cand_tech"],
                            rec["cand_kills"],
                            rec["cand_losses"],
                            rec.get("cand_sb_losses", 0),
                            rec.get("cand_open_losses", 0),
                            rec.get("cand_yr2480"),
                        ),
                    ]:
                        outcome_cnt[side_name] += 1
                        outcome_agg[side_name]["wins"] += 1.0 if won else 0.0
                        outcome_agg[side_name]["elims"] += (
                            1.0 if (won and rec["ended_by_elim"]) else 0.0
                        )
                        outcome_agg[side_name]["end_col"] += col
                        outcome_agg[side_name]["tech"] += tech
                        outcome_agg[side_name]["kills"] += kills
                        outcome_agg[side_name]["losses"] += losses
                        outcome_agg[side_name]["sb_losses"] += sbl
                        outcome_agg[side_name]["open_losses"] += opl

                        blunder_agg[(side_name, prt)]["outcome"]["games"] += 1.0
                        blunder_agg[(side_name, prt)]["outcome"]["wins"] += 1.0 if won else 0.0
                        blunder_agg[(side_name, prt)]["outcome"]["end_col"] += col
                        blunder_agg[(side_name, prt)]["outcome"]["tech"] += tech
                        blunder_agg[(side_name, prt)]["outcome"]["kills"] += kills
                        blunder_agg[(side_name, prt)]["outcome"]["losses"] += losses
                        blunder_agg[(side_name, prt)]["outcome"]["sb_losses"] += sbl
                        blunder_agg[(side_name, prt)]["outcome"]["open_losses"] += opl

                        if yr2480:
                            blunder_cnt[side_name][prt] += 1
                            b_row = blunder_agg[(side_name, prt)]["2480"]
                            for fld in [
                                "warships",
                                "bombers",
                                "miners",
                                "col_ships",
                                "idle_loaded_colships",
                                "crawl_fleets",
                                "sb_orb",
                                "sb_ultra",
                                "starved_yards",
                                "yard_med_fe",
                                "pkts_own",
                                "pkts_enemy_sb",
                                "pkts_enemy_open",
                                "minefields",
                            ]:
                                b_row[fld] += float(yr2480.get(fld, 0))
                            b_row["surv_pct"] += float(yr2480.get("surveyed_pct_x10", 0)) / 10.0
                            b_row["wpn_req"] += (
                                float(yr2480.get("avg_warship_wpn_req_x10", 0)) / 10.0
                            )
                            b_row["weapons_tech"] += float(yr2480.get("weapons_tech", 0))
                            b_row["elec_tech"] += float(yr2480.get("elec_tech", 0))
                            b_row["tach"] += 1.0 if yr2480.get("tach_deployed") else 0.0

    overall_elos = fit_bradley_terry(names, wins_mat, games_mat, base_anchor, prior_w=0.25)
    cis = compute_bootstrap_cis(names, pair_outcomes, base_anchor)

    per_prt_elos = {}
    for p in PRTS:
        per_prt_elos[p] = fit_bradley_terry(
            names, prt_wins[p], prt_games[p], base_anchor, prior_w=0.35
        )

    v6_name = "v6_0266506" if "v6_0266506" in idx_of else names[-1]
    v6_idx = idx_of[v6_name]

    rows = []
    for i, name in enumerate(names):
        g = max(1, outcome_cnt[name])
        wr = 100.0 * outcome_agg[name]["wins"] / g
        prt_vals = [(p, per_prt_elos[p][i]) for p in PRTS]
        min_prt, min_elo = min(prt_vals, key=lambda kv: kv[1])
        bot3_mean = sum(v for _, v in sorted(prt_vals, key=lambda kv: kv[1])[:3]) / 3.0
        vs_v6_wr = (
            100.0 * wins_mat[i][v6_idx] / games_mat[i][v6_idx]
            if i != v6_idx and games_mat[i][v6_idx] > 0
            else 50.0
        )
        vs_v6_min_prt_wr = (
            min(
                100.0 * prt_wins[p][i][v6_idx] / max(1.0, prt_games[p][i][v6_idx])
                for p in PRTS
            )
            if i != v6_idx
            else 50.0
        )
        kd = outcome_agg[name]["kills"] / max(1.0, outcome_agg[name]["losses"])
        rows.append(
            {
                "name": name,
                "elo": round(overall_elos[i], 1),
                "ci_low": round(cis[i][0], 1),
                "ci_high": round(cis[i][1], 1),
                "wr_pct": round(wr, 2),
                "games": g,
                "min_prt": min_prt,
                "min_prt_elo": round(min_elo, 1),
                "bot3_elo": round(bot3_mean, 1),
                "vs_v6_wr_pct": round(vs_v6_wr, 1),
                "vs_v6_min_prt_wr_pct": round(vs_v6_min_prt_wr, 1),
                "kd": round(kd, 2),
                "avg_end_col": round(outcome_agg[name]["end_col"] / g, 1),
                "avg_tech": round(outcome_agg[name]["tech"] / g, 1),
                "per_prt_elo": {p: round(per_prt_elos[p][i], 1) for p in PRTS},
            }
        )

    rows_sorted = sorted(rows, key=lambda r: -r["elo"])
    pairwise = {
        names[i]: {
            names[j]: (
                round(100.0 * wins_mat[i][j] / games_mat[i][j], 1)
                if i != j and games_mat[i][j] > 0
                else None
            )
            for j in range(n)
        }
        for i in range(n)
    }

    lb_json = {
        "size": args.size,
        "seeds": args.seeds,
        "turns": args.turns,
        "total_matches": int(sum(games_mat[i][j] for i in range(n) for j in range(i + 1, n))),
        "base_anchor": base_anchor,
        "leaderboard": rows_sorted,
        "pairwise_wr_pct": pairwise,
    }
    with open(os.path.join(args.out_dir, "leaderboard.json"), "w") as fh:
        json.dump(lb_json, fh, indent=2)

    md = []
    md.append(f"# Elo Leaderboard ({args.size}, seeds={args.seeds}, turns={args.turns})")
    md.append("")
    md.append("## Overall Leaderboard (Bradley-Terry, 95% Stratified Bootstrap CI)")
    md.append("")
    md.append(
        "| Rank | Era | Elo | 95% CI | Win% | MinPRT | MinPRT Elo | Bot3 Elo | vs v6% | K/D | EndCol | Tech |"
    )
    md.append("| :-: | :--- | ---: | :---: | ---: | :---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for rank, r in enumerate(rows_sorted, 1):
        md.append(
            f"| {rank} | `{r['name']}` | **{r['elo']:.1f}** | [{r['ci_low']:.1f}, {r['ci_high']:.1f}] | {r['wr_pct']:.1f}% | {r['min_prt']} | {r['min_prt_elo']:.1f} | {r['bot3_elo']:.1f} | {r['vs_v6_wr_pct']:.1f}% | {r['kd']:.2f} | {r['avg_end_col']:.1f} | {r['avg_tech']:.1f} |"
        )

    md.append("")
    md.append("## Pairwise Row-vs-Col Win Rate (%)")
    md.append("")
    md.append("| Era | " + " | ".join(names) + " |")
    md.append("| :--- | " + " | ".join(["---:"] * len(names)) + " |")
    for a_name in names:
        cells = []
        for b_name in names:
            v = pairwise[a_name][b_name]
            cells.append("-" if v is None else f"{v:.1f}%")
        md.append(f"| `{a_name}` | " + " | ".join(cells) + " |")

    md.append("")
    md.append("## Per-PRT Bradley-Terry Elo (`v0_legacy`[PRT] = 1000.0)")
    md.append("")
    md.append("| Era | " + " | ".join(PRTS) + " | MinPRT | Spread |")
    md.append("| :--- | " + " | ".join(["---:"] * len(PRTS)) + " | :---: | ---: |")
    for name in names:
        r = next(x for x in rows if x["name"] == name)
        vals = [r["per_prt_elo"][p] for p in PRTS]
        spread = max(vals) - min(vals)
        md.append(
            f"| `{name}` | "
            + " | ".join(f"{r['per_prt_elo'][p]:.0f}" for p in PRTS)
            + f" | {r['min_prt']} ({r['min_prt_elo']:.0f}) | {spread:.0f} |"
        )

    md.append("")
    md.append(f"## `{v6_name}` Per-PRT Telemetry & Battle Losses ({args.size})")
    md.append("")
    md.append(
        "| PRT | Win% | EndCol | Tech | K/D | SB Loss / Open Loss | 2480 War | 2480 WpnReq | 2480 Surv% | StarvY | MedFe | Crawl | IdleCS | Ultra |"
    )
    md.append("| :--- | ---: | ---: | ---: | ---: | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for p in PRTS:
        o = blunder_agg[(v6_name, p)]["outcome"]
        g = max(1.0, o["games"])
        n24 = max(1, blunder_cnt[v6_name][p])
        b = blunder_agg[(v6_name, p)]["2480"]
        md.append(
            f"| {p} | {100.0*o['wins']/g:.1f}% | {o['end_col']/g:.1f} | {o['tech']/g:.1f} | {o['kills']/max(1.0,o['losses']):.2f} | {o['sb_losses']/g:.1f} / {o['open_losses']/g:.1f} | {b['warships']/n24:.1f} | {b['wpn_req']/n24:.1f} | {b['surv_pct']/n24:.1f}% | {b['starved_yards']/n24:.2f} | {b['yard_med_fe']/n24:.0f} | {b['crawl_fleets']/n24:.2f} | {b['idle_loaded_colships']/n24:.2f} | {b['sb_ultra']/n24:.2f} |"
        )

    md_text = "\n".join(md) + "\n"
    with open(os.path.join(args.out_dir, "leaderboard.md"), "w") as fh:
        fh.write(md_text)
    print("\n" + md_text, flush=True)


if __name__ == "__main__":
    main()
