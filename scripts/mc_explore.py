#!/usr/bin/env python3
"""
Reusable zero-recompile Monte Carlo + Successive-Halving + Local Hill-Climb
AI policy explorer for Gaseous Orbs! (`sim_cli matrix --ai-params`).

Usage example (AR, 4 GB Raspberry Pi safe):
  python3 scripts/mc_explore.py --prt ar --trials 24 --workers 4 \
      --out /tmp/mc_ar_run1

Works for ANY PRT (`ar`, `he`, `pp`, `it`, `wm`, `ss`, `sd`, `ca`, `is`, `joat`).
Train seeds (--seed-offset 1000 / 2000) are strictly disjoint from canonical
held-out validation seeds (--seed-offset 0, 4 seeds = 72 matches).
"""

import argparse
import json
import os
import random
import subprocess
import sys
import time
from pathlib import Path


# Search space definitions: key -> (type, low, high, step_or_choices)
# Types: "int", "float", "choice"
AR_SEARCH_SPACE = {
    "ar_early_research_pct": ("int", 15, 45, 5),
    "ar_late_research_pct": ("int", 20, 55, 5),
    "energy_tech_bias": ("int", -12, 16, 4),
    "weapons_tech_bias": ("int", -8, 16, 4),
    "construction_tech_bias": ("int", -8, 20, 4),
    "propulsion_tech_bias": ("int", -8, 12, 4),
    "electronics_tech_bias": ("int", -8, 12, 4),
    "ar_unlim_sb_target": ("int", 4, 14, 2),
    "ar_early_freighter_cap": ("int", 2, 10, 2),
    "ar_miner_scale_pct": ("int", 70, 140, 10),
    "ar_ma_iron_thresh": ("int", 45, 180, 15),
    "ar_warship_first_min_sbs": ("choice", [1, 2, 3, 4]),
    "ar_warship_first_min_fr": ("choice", [2, 3, 4, 5]),
    "ar_warship_first_cap": ("int", 12, 40, 4),
    "ar_sb_fortress_pop_min": ("choice", [150_000, 250_000, 400_000, 650_000, 950_000]),
    "ar_habitat_up_pct": ("int", 25, 65, 5),
    "bomber_cap_scale_pct": ("int", 50, 140, 15),
    "aggression_power_ratio": ("float", 0.95, 1.40, 0.05),
    "min_warship_stack_size": ("int", 3, 8, 1),
}

DEFAULT_SEARCH_SPACE = {
    "research_boom_years": ("int", 2, 12, 2),
    "base_research_pct": ("int", 18, 42, 4),
    "catchup_research_pct": ("int", 26, 62, 4),
    "breeder_ferry_threshold_pct": ("int", 25, 55, 5),
    "colonizer_target_ratio": ("float", 1.05, 1.95, 0.15),
    "freighter_target_ratio": ("float", 0.70, 1.40, 0.10),
    "energy_tech_bias": ("int", -12, 16, 4),
    "weapons_tech_bias": ("int", -12, 16, 4),
    "construction_tech_bias": ("int", -12, 16, 4),
    "propulsion_tech_bias": ("int", -12, 16, 4),
    "electronics_tech_bias": ("int", -12, 16, 4),
    "bio_tech_bias": ("int", -12, 12, 4),
    "bomber_cap_scale_pct": ("int", 60, 160, 20),
    "aggression_power_ratio": ("float", 0.85, 1.40, 0.05),
    "min_warship_stack_size": ("int", 3, 10, 1),
}


def sample_value(spec, rng):
    kind = spec[0]
    if kind == "choice":
        return rng.choice(spec[1])
    if kind == "int":
        _, lo, hi, step = spec
        steps = list(range(lo, hi + 1, step))
        return rng.choice(steps)
    if kind == "float":
        _, lo, hi, step = spec
        n = int(round((hi - lo) / step))
        return round(lo + rng.randint(0, n) * step, 4)
    raise ValueError(f"Unknown spec kind: {kind}")


def sample_latin_hypercube(space, n_samples, rng):
    """Stratified Latin-Hypercube sampling across discrete/continuous knobs."""
    keys = list(space.keys())
    cols = {}
    for k in keys:
        spec = space[k]
        kind = spec[0]
        if kind == "choice":
            vals = list(spec[1])
        elif kind == "int":
            _, lo, hi, step = spec
            vals = list(range(lo, hi + 1, step))
        elif kind == "float":
            _, lo, hi, step = spec
            cnt = int(round((hi - lo) / step))
            vals = [round(lo + i * step, 4) for i in range(cnt + 1)]
        else:
            raise ValueError(f"Unknown spec kind: {kind}")
        col = []
        for idx in range(n_samples):
            # Stratified bucket index into vals
            b = int((idx + rng.random()) / n_samples * len(vals))
            b = min(max(b, 0), len(vals) - 1)
            col.append(vals[b])
        rng.shuffle(col)
        cols[k] = col
    return [{k: cols[k][i] for k in keys} for i in range(n_samples)]


def mutate_params(base_params, space, rng, n_knobs=3):
    """Local neighborhood mutation around a strong candidate."""
    out = dict(base_params)
    keys = rng.sample(list(space.keys()), min(n_knobs, len(space)))
    for k in keys:
        spec = space[k]
        kind = spec[0]
        cur = out.get(k)
        if kind == "choice":
            vals = list(spec[1])
            if cur in vals and len(vals) > 1:
                idx = vals.index(cur)
                delta = rng.choice([-1, 1])
                out[k] = vals[min(max(idx + delta, 0), len(vals) - 1)]
            else:
                out[k] = rng.choice(vals)
        elif kind == "int":
            _, lo, hi, step = spec
            if cur is None:
                out[k] = sample_value(spec, rng)
            else:
                delta = rng.choice([-2, -1, 1, 2]) * step
                out[k] = min(max(int(cur) + delta, lo), hi)
        elif kind == "float":
            _, lo, hi, step = spec
            if cur is None:
                out[k] = sample_value(spec, rng)
            else:
                delta = rng.choice([-2, -1, 1, 2]) * step
                out[k] = round(min(max(float(cur) + delta, lo), hi), 4)
    return out


def composite_score(res):
    """Primary objective: Win Rate, smoothly tie-broken by Elim Rate, K/D, and EndCol."""
    wr = res["win_rate"]
    er = res["elim_wins"] / max(1, res["games"])
    kd = min(res["kd"], 3.0)
    ec = res["end_col"] / 100.0
    return (wr * 100.0) + (er * 12.0) + (kd * 2.5) + (ec * 4.0)


def eval_candidate(bin_path, prt, params, seeds, seed_offset, turns, workers, archetype):
    cmd = [
        str(bin_path),
        "matrix",
        "--mode",
        "prt-round-robin",
        "--prt",
        prt,
        "--champ",
        archetype,
        "--cand",
        archetype,
        "--seeds",
        str(seeds),
        "--seed-offset",
        str(seed_offset),
        "--turns",
        str(turns),
        "--workers",
        str(workers),
        "--json-summary",
    ]
    if params:
        cmd.extend(["--ai-params", json.dumps(params, separators=(",", ":"))])

    t0 = time.time()
    proc = subprocess.run(cmd, capture_output=True, text=True, check=True)
    wall = time.time() - t0
    for line in proc.stdout.splitlines():
        if line.startswith("JSON_SUMMARY: "):
            data = json.loads(line[len("JSON_SUMMARY: ") :])
            data["eval_wall_s"] = round(wall, 2)
            data["score"] = round(composite_score(data), 3)
            return data
    raise RuntimeError(
        f"Missing JSON_SUMMARY line from sim_cli!\nSTDOUT:\n{proc.stdout[-1000:]}\nSTDERR:\n{proc.stderr[-500:]}"
    )


def log_record(jsonl_path, rec):
    with open(jsonl_path, "a", encoding="utf-8") as f:
        f.write(json.dumps(rec, separators=(",", ":")) + "\n")


def fmt_row(tag, res):
    return (
        f"{tag:<14} | Win {res['win_rate']*100:5.1f}% ({res['wins']:2}/{res['games']:<2}) "
        f"| ElimW {res['elim_wins']:2} | K/D {res['kd']:4.2f} | EndCol {res['end_col']:4.1f} "
        f"| Yr30Res {res['yr30_res']:4} | Tech {res['tech']:5.1f} | Score {res['score']:6.2f} "
        f"| {res['eval_wall_s']:4.1f}s"
    )


def main():
    ap = argparse.ArgumentParser(description="Offline Monte Carlo + Successive-Halving AI Explorer")
    ap.add_argument("--prt", required=True, help="Target PRT (ar, he, pp, it, wm, ss, sd, ca, is, joat)")
    ap.add_argument("--bin", default="./target/fast-bench/sim_cli", help="Path to sim_cli binary")
    ap.add_argument("--archetype", default="expert", help="Base AI archetype (default: expert)")
    ap.add_argument("--trials", type=int, default=20, help="Stage-1 Monte Carlo sample count")
    ap.add_argument("--promote", type=int, default=5, help="Top-K promoted to Stage 2")
    ap.add_argument("--neighbors", type=int, default=6, help="Stage-3 local hill-climb mutations")
    ap.add_argument("--stage1-seeds", type=int, default=1, help="Seeds in Stage 1 (x18 games)")
    ap.add_argument("--stage2-seeds", type=int, default=3, help="Seeds in Stage 2/3 (x18 games)")
    ap.add_argument("--val-seeds", type=int, default=4, help="Held-out validation seeds (x18 games)")
    ap.add_argument("--turns", type=int, default=300, help="Turns per game")
    ap.add_argument("--workers", type=int, default=4, help="Parallel worker threads per sim_cli call")
    ap.add_argument("--rng-seed", type=int, default=20261209, help="Explorer RNG seed")
    ap.add_argument("--space", default=None, help="Optional JSON file overriding search space")
    ap.add_argument("--out", required=True, help="Output directory for logs and best_params.json")
    args = ap.parse_args()

    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    jsonl_path = out_dir / "results.jsonl"
    if jsonl_path.exists():
        jsonl_path.unlink()

    if args.space:
        space = json.loads(Path(args.space).read_text(encoding="utf-8"))
    elif args.prt.lower() == "ar":
        space = AR_SEARCH_SPACE
    else:
        space = DEFAULT_SEARCH_SPACE

    rng = random.Random(args.rng_seed)
    t_start = time.time()

    print(
        f"=== MC EXPLORE [{args.prt.upper()}] | trials={args.trials} promote={args.promote} "
        f"neighbors={args.neighbors} | s1={args.stage1_seeds*18}g s2={args.stage2_seeds*18}g "
        f"val={args.val_seeds*18}g | turns={args.turns} workers={args.workers} ===",
        flush=True,
    )

    # ---------------- STAGE 1: Broad Latin-Hypercube Monte Carlo ----------------
    print("\n--- STAGE 1: Monte Carlo Exploration (seed_offset=1000) ---", flush=True)
    s1_pool = [("baseline", {})]
    lhs = sample_latin_hypercube(space, args.trials, rng)
    for i, p in enumerate(lhs, 1):
        s1_pool.append((f"mc_{i:02d}", p))

    s1_results = []
    for tag, params in s1_pool:
        res = eval_candidate(
            args.bin,
            args.prt,
            params,
            seeds=args.stage1_seeds,
            seed_offset=1000,
            turns=args.turns,
            workers=args.workers,
            archetype=args.archetype,
        )
        rec = {"stage": 1, "tag": tag, "params": params, "metrics": res}
        log_record(jsonl_path, rec)
        s1_results.append(rec)
        print("  " + fmt_row(tag, res), flush=True)

    s1_ranked = sorted(
        [r for r in s1_results if r["tag"] != "baseline"],
        key=lambda r: r["metrics"]["score"],
        reverse=True,
    )

    # ---------------- STAGE 2: Successive Halving (Fresh Train Seeds) ----------------
    print(f"\n--- STAGE 2: Successive Halving Top {args.promote} + Baseline (seed_offset=2000) ---", flush=True)
    s2_pool = [("baseline", {})] + [(r["tag"], r["params"]) for r in s1_ranked[: args.promote]]
    s2_results = []
    for tag, params in s2_pool:
        res = eval_candidate(
            args.bin,
            args.prt,
            params,
            seeds=args.stage2_seeds,
            seed_offset=2000,
            turns=args.turns,
            workers=args.workers,
            archetype=args.archetype,
        )
        rec = {"stage": 2, "tag": tag, "params": params, "metrics": res}
        log_record(jsonl_path, rec)
        s2_results.append(rec)
        print("  " + fmt_row(tag, res), flush=True)

    s2_nonbase = sorted(
        [r for r in s2_results if r["tag"] != "baseline"],
        key=lambda r: r["metrics"]["score"],
        reverse=True,
    )

    # ---------------- STAGE 3: Local Hill-Climb Around Top 2 ----------------
    s3_results = []
    if args.neighbors > 0 and s2_nonbase:
        print(f"\n--- STAGE 3: Local Refinement ({args.neighbors} neighbors around Top 2, seed_offset=2000) ---", flush=True)
        parents = s2_nonbase[:2]
        for idx in range(args.neighbors):
            parent = parents[idx % len(parents)]
            mut = mutate_params(parent["params"], space, rng, n_knobs=rng.choice([2, 3, 4]))
            tag = f"nb_{idx+1:02d}_{parent['tag']}"
            res = eval_candidate(
                args.bin,
                args.prt,
                mut,
                seeds=args.stage2_seeds,
                seed_offset=2000,
                turns=args.turns,
                workers=args.workers,
                archetype=args.archetype,
            )
            rec = {"stage": 3, "tag": tag, "parent": parent["tag"], "params": mut, "metrics": res}
            log_record(jsonl_path, rec)
            s3_results.append(rec)
            print("  " + fmt_row(tag, res), flush=True)

    # ---------------- STAGE 4: Strict Held-Out Validation (Canonical offset=0) ----------------
    print(f"\n--- STAGE 4: Held-Out Validation ({args.val_seeds*18} games, canonical seed_offset=0) ---", flush=True)
    all_train_candidates = sorted(
        [r for r in (s2_results + s3_results) if r["tag"] != "baseline"],
        key=lambda r: r["metrics"]["score"],
        reverse=True,
    )
    # Deduplicate params and pick top 2 finalists
    finalists = []
    seen_json = set()
    for r in all_train_candidates:
        pj = json.dumps(r["params"], sort_keys=True)
        if pj not in seen_json:
            seen_json.add(pj)
            finalists.append((r["tag"], r["params"]))
        if len(finalists) >= 2:
            break

    val_pool = [("baseline", {})] + finalists
    val_results = []
    for tag, params in val_pool:
        res = eval_candidate(
            args.bin,
            args.prt,
            params,
            seeds=args.val_seeds,
            seed_offset=0,
            turns=args.turns,
            workers=args.workers,
            archetype=args.archetype,
        )
        rec = {"stage": 4, "tag": tag, "params": params, "metrics": res}
        log_record(jsonl_path, rec)
        val_results.append(rec)
        print("  " + fmt_row(tag, res), flush=True)

    best_val = max(val_results, key=lambda r: r["metrics"]["score"])
    base_val = next(r for r in val_results if r["tag"] == "baseline")
    total_wall = round(time.time() - t_start, 1)

    summary = {
        "prt": args.prt,
        "total_wall_s": total_wall,
        "baseline_val": base_val["metrics"],
        "best_tag": best_val["tag"],
        "best_params": best_val["params"],
        "best_val": best_val["metrics"],
        "val_leaderboard": val_results,
    }
    (out_dir / "best_params.json").write_text(json.dumps(best_val["params"], indent=2) + "\n", encoding="utf-8")
    (out_dir / "summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")

    print(f"\n=== DONE in {total_wall}s | Best Held-Out: {best_val['tag']} ===", flush=True)
    print(f"  Baseline: {fmt_row('baseline', base_val['metrics'])}", flush=True)
    print(f"  Winner  : {fmt_row(best_val['tag'], best_val['metrics'])}", flush=True)
    if best_val["params"]:
        print("  Best Params:", json.dumps(best_val["params"], indent=2), flush=True)


if __name__ == "__main__":
    main()
