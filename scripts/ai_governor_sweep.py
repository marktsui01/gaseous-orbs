#!/usr/bin/env python3
"""100-Campaign Governor-Assisted Audit Sweep (~30s Pre-Commit & Wave Gate)."""

import argparse
import concurrent.futures
import json
import re
import subprocess
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
CLI = REPO / "target" / "release" / "sim_cli"
PRTS = ["joat", "wm", "he", "ss", "ca", "is", "sd", "pp", "it", "ar"]


def build_matrix(pilot_override=None):
    jobs = []
    idx = 0
    tiers = [(pilot_override, pilot_override)] * 2 if pilot_override else [("hard", "hard"), ("expert", "expert")]
    # 1. 60 PRT x Size matrix (10 PRTs x 3 sizes x 2 seeds/tiers)
    for size, turns in [("small", 90), ("medium", 90), ("large", 120)]:
        for p_i, prt in enumerate(PRTS):
            opp_prt = PRTS[(p_i + 3) % len(PRTS)]
            for pilot, opp in tiers:
                idx += 1
                seed = 31_000 + idx * 37
                jobs.append({
                    "id": f"m_{size}_{prt}_{pilot}_{idx:03d}",
                    "group": f"matrix_{size}",
                    "size": size,
                    "turns": turns,
                    "prt": prt,
                    "pilot": pilot,
                    "opp": opp,
                    "opp_prt": opp_prt,
                    "seed": seed,
                })
    # 2. 20 Tiny 90t (10 PRTs x 2 seeds/tiers)
    for p_i, prt in enumerate(PRTS):
        for pilot, opp in tiers:
            idx += 1
            seed = 35_000 + idx * 41
            jobs.append({
                "id": f"tiny_{prt}_{pilot}_{idx:03d}",
                "group": "tiny_prt",
                "size": "tiny",
                "turns": 90,
                "prt": prt,
                "pilot": pilot,
                "opp": opp,
                "opp_prt": PRTS[(p_i + 5) % len(PRTS)],
                "seed": seed,
            })
    # 3. 12 Anti-Cheese runs (joat, wm, he vs 4 cheeses)
    cheese_specs = [
        ("frigate-cheese", "joat"),
        ("eco-turtle", "joat"),
        ("packet-cheese", "pp"),
        ("mine-cheese", "sd"),
    ]
    for p_i, prt in enumerate(["joat", "wm", "he"]):
        for c_i, (opp, opp_prt) in enumerate(cheese_specs):
            idx += 1
            seed = 38_000 + idx * 53
            size = "tiny" if (p_i + c_i) % 2 == 0 else "small"
            pilot = pilot_override or ("hard" if c_i % 2 == 0 else "expert")
            jobs.append({
                "id": f"cheese_{prt}_{opp}_{idx:03d}",
                "group": "anti_cheese",
                "size": size,
                "turns": 90,
                "prt": prt,
                "pilot": pilot,
                "opp": opp,
                "opp_prt": opp_prt,
                "seed": seed,
            })
    # 4. 8 Huge 90t runs
    huge_prts = ["joat", "wm", "he", "ss", "ar", "it", "pp", "ca"]
    for h_i, prt in enumerate(huge_prts):
        idx += 1
        seed = 41_000 + idx * 67
        pilot = pilot_override or ("hard" if h_i % 2 == 0 else "expert")
        jobs.append({
            "id": f"huge_{prt}_{pilot}_{idx:03d}",
            "group": "huge_macro",
            "size": "huge",
            "turns": 90,
            "prt": prt,
            "pilot": pilot,
            "opp": pilot,
            "opp_prt": PRTS[(h_i + 4) % len(PRTS)],
            "seed": seed,
        })
    assert len(jobs) == 100, f"Expected 100 jobs, got {len(jobs)}"
    return jobs


def run_cli(args):
    p = subprocess.run([str(CLI)] + args, cwd=str(REPO), capture_output=True, text=True)
    if p.returncode != 0:
        raise RuntimeError(f"CLI failed ({p.returncode}): {' '.join(args)}\n{p.stderr}\n{p.stdout}")
    return p.stdout


def parse_audit(text):
    res = {
        "fac_pct": 0.0,
        "mine_pct": 0.0,
        "stranded_spokes": 0,
        "stranded_kt": 0,
        "starved_sbs": 0,
        "uncol_hab35": 0,
        "colonizers": 0,
        "fleets_per_col": 0.0,
        "one_ship_pct": 0.0,
        "obsolete_excess": 0,
        "mature_no_sb": 0,
        "low_def": 0,
        "tech_sum": 0,
        "gross_res": 0,
    }
    m = re.search(r"Fac \d+/\d+ \(([\d.]+)% op cap\) \| Mines \d+/\d+ \(([\d.]+)% op cap\)", text)
    if m:
        res["fac_pct"] = float(m.group(1))
        res["mine_pct"] = float(m.group(2))
    m = re.search(r"Stranded Spokes\(>200kT\)=(\d+) \((\d+) kT\) \| Starved Shipyards\(<40kT\)=(\d+)", text)
    if m:
        res["stranded_spokes"] = int(m.group(1))
        res["stranded_kt"] = int(m.group(2))
        res["starved_sbs"] = int(m.group(3))
    m = re.search(r"Uncolonized Hab>=35%=(\d+) \(Colonizers=(\d+)\)", text)
    if m:
        res["uncol_hab35"] = int(m.group(1))
        res["colonizers"] = int(m.group(2))
    m = re.search(r"Fleets/Col=([\d.]+) \(\d+/\d+\) \| 1-ship Combat=([\d.]+)% .*? Obsolete/Excess=(\d+)", text)
    if m:
        res["fleets_per_col"] = float(m.group(1))
        res["one_ship_pct"] = float(m.group(2))
        res["obsolete_excess"] = int(m.group(3))
    m = re.search(r"Mature\(>=20f\) No-Starbase=(\d+) \| Low-Defense\(<15\)=(\d+)", text)
    if m:
        res["mature_no_sb"] = int(m.group(1))
        res["low_def"] = int(m.group(2))
    m = re.search(r"TechSum=(\d+) GrossRes=(\d+)", text)
    if m:
        res["tech_sum"] = int(m.group(1))
        res["gross_res"] = int(m.group(2))
    return res


def parse_status(text):
    out = {
        "surveyed": 0,
        "total_planets": 1,
        "surveyed_pct": 0.0,
        "low_fuel": 0,
        "warships": 0,
        "bombers": 0,
        "scouts": 0,
        "freighters": 0,
    }
    m = re.search(r"Map \d+x\d+ \((\d+) planets, (\d+) surveyed\)", text)
    if m:
        tp = max(1, int(m.group(1)))
        sv = int(m.group(2))
        out["total_planets"] = tp
        out["surveyed"] = sv
        out["surveyed_pct"] = round(100.0 * sv / tp, 1)
    m = re.search(r"LowFuelFleets=(\d+)", text)
    if m:
        out["low_fuel"] = int(m.group(1))
    m = re.search(r"Fleet Roster: Warships (\d+) .*?\| Bombers (\d+) \| Scouts (\d+) \| Colonizers \d+ \| Freighters (\d+)", text)
    if m:
        out["warships"] = int(m.group(1))
        out["bombers"] = int(m.group(2))
        out["scouts"] = int(m.group(3))
        out["freighters"] = int(m.group(4))
    return out


def parse_battles(text):
    solo_fleeing_bombers = 0
    zero_dmg_battles = 0
    total_battles = 0
    for block in text.split("[Battle #")[1:]:
        total_battles += 1
        if "Beam dmg=0shd/0arm" in block and "Torp 0/0" in block and "Dis=1" in block:
            zero_dmg_battles += 1
        if "Bomber" in block and ",fled)" in block and "Destroyer" not in block.split("Stacks:")[-1] and "Cruiser" not in block.split("Stacks:")[-1] and "Battleship" not in block.split("Stacks:")[-1]:
            if re.search(r"Stacks:\s*E1:[^\n]*Bomber[^\n]*fled", block):
                solo_fleeing_bombers += 1
    return {
        "total_battles": total_battles,
        "zero_dmg_battles": zero_dmg_battles,
        "solo_fleeing_bombers": solo_fleeing_bombers,
    }


def score_from_universe(u, emp_id):
    emp = u["empires"].get(str(emp_id))
    if not emp:
        return 0, 0, 0, 0
    cols = [p for p in u["planets"] if p.get("owner") == emp_id]
    pop = sum(p["population"] for p in cols)
    cpr = max(1, emp["race"]["colonists_per_res"])
    fout = emp["race"]["factory_output"]
    fop = emp["race"]["factory_operable"]
    res = 0
    is_ar_emp = emp["race"].get("prt") == "Ar"
    en = max(1, emp["tech"].get("energy", 1))
    for p in cols:
        if is_ar_emp and p.get("is_orbital_colony", False):
            res += max(1, round((p["population"] * (en ** 0.5)) / max(100, cpr)))
        else:
            res += max(1, p["population"] // max(100, cpr))
            if not p.get("is_orbital_colony", False):
                fcap = max(1, (p["population"] * fop) // 10000)
                res += (min(p["factories"], fcap) * fout) // 10
    tech = sum(emp["tech"].values())
    ships = sum(sum(f["ships"].values()) for f in u["fleets"].values() if f["owner"] == emp_id)
    score = len(cols) * 2000 + pop // 500 + res + tech * 150 + ships * 40
    return score, len(cols), pop, ships


def run_job(job, sess_dir):
    sess = sess_dir / (job["id"] + ".json")
    t0 = time.time()
    run_cli([
        "play", "new",
        "--session", str(sess),
        "--seed", str(job["seed"]),
        "--size", job["size"],
        "--prt", job["prt"],
        "--opp", job["opp"],
        "--opp-prt", job["opp_prt"],
    ])
    run_cli(["play", "cmd", "--session", str(sess), "gov", "--mode", "auto"])
    half = job["turns"] // 2
    rem = job["turns"] - half
    run_cli(["play", "step", str(half), "--session", str(sess), "--pilot-ai", job["pilot"]])
    mid_audit = parse_audit(run_cli(["play", "audit-gov", "--session", str(sess)]))
    run_cli(["play", "step", str(rem), "--session", str(sess), "--pilot-ai", job["pilot"]])
    end_audit = parse_audit(run_cli(["play", "audit-gov", "--session", str(sess)]))
    end_status = parse_status(run_cli(["play", "status", "--session", str(sess)]))
    bat_out = run_cli(["battle-lab", "inspect", "--session", str(sess)])
    battles = parse_battles(bat_out)

    with open(sess) as fh:
        data = json.load(fh)
    u = data["universe"]
    s1, cols1, pop1, ships1 = score_from_universe(u, 1)
    s2, cols2, pop2, ships2 = score_from_universe(u, 2)
    win = 1 if s1 > s2 else 0
    score_ratio = round(s1 / max(1, s2), 3)

    badness = 0.0
    if not win:
        badness += 40.0 + max(0.0, (1.0 - score_ratio) * 50.0)
    badness += end_audit["starved_sbs"] * 2.5
    badness += end_audit["stranded_spokes"] * 2.0
    badness += end_audit["mature_no_sb"] * 5.0
    badness += end_audit["low_def"] * 1.5
    badness += end_audit["one_ship_pct"] / 10.0
    badness += end_status["low_fuel"] * 0.8
    badness += max(0.0, 45.0 - end_status["surveyed_pct"]) * 0.5
    badness += battles["solo_fleeing_bombers"] * 4.0
    if cols1 == 0:
        badness += 120.0
    if end_status["warships"] == 0:
        badness += 60.0

    return {
        **job,
        "session_path": str(sess),
        "elapsed_s": round(time.time() - t0, 2),
        "win": win,
        "s1": s1,
        "s2": s2,
        "score_ratio": score_ratio,
        "cols1": cols1,
        "cols2": cols2,
        "pop1": pop1,
        "pop2": pop2,
        "ships1": ships1,
        "ships2": ships2,
        "mid_audit": mid_audit,
        "end_audit": end_audit,
        "end_status": end_status,
        "battles": battles,
        "badness": round(badness, 2),
    }


def summarize_bucket(rows):
    n = max(1, len(rows))
    non_ar = [r for r in rows if r["prt"] != "ar"]
    na = max(1, len(non_ar))
    return {
        "n": len(rows),
        "wr_pct": round(100.0 * sum(r["win"] for r in rows) / n, 1),
        "avg_ratio": round(sum(r["score_ratio"] for r in rows) / n, 3),
        "fac_pct": round(sum(r["end_audit"]["fac_pct"] for r in non_ar) / na, 1),
        "mine_pct": round(sum(r["end_audit"]["mine_pct"] for r in non_ar) / na, 1),
        "starved_sbs": round(sum(r["end_audit"]["starved_sbs"] for r in rows) / n, 2),
        "stranded_spokes": round(sum(r["end_audit"]["stranded_spokes"] for r in rows) / n, 2),
        "stranded_kt": round(sum(r["end_audit"]["stranded_kt"] for r in rows) / n, 0),
        "one_ship_pct": round(sum(r["end_audit"]["one_ship_pct"] for r in rows) / n, 1),
        "low_def": round(sum(r["end_audit"]["low_def"] for r in non_ar) / na, 2),
        "mature_no_sb": round(sum(r["end_audit"]["mature_no_sb"] for r in rows) / n, 2),
        "low_fuel": round(sum(r["end_status"]["low_fuel"] for r in rows) / n, 2),
        "surveyed_pct": round(sum(r["end_status"]["surveyed_pct"] for r in rows) / n, 1),
        "solo_bombers": sum(r["battles"]["solo_fleeing_bombers"] for r in rows),
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--wave", type=int, default=1)
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--out-dir", type=Path, default=Path("/tmp/stars_gov_sweep"))
    ap.add_argument("--pilot-tier", choices=["hard", "expert"], default=None)
    args = ap.parse_args()

    if not CLI.exists():
        raise SystemExit(f"Missing release binary {CLI}; run: cargo build --release --bin sim_cli")

    wave_dir = args.out_dir / f"wave{args.wave}"
    sess_dir = wave_dir / "sessions"
    sess_dir.mkdir(parents=True, exist_ok=True)
    jobs = build_matrix(args.pilot_tier)
    t0 = time.time()
    results = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as ex:
        futs = [ex.submit(run_job, j, sess_dir) for j in jobs]
        for fut in concurrent.futures.as_completed(futs):
            results.append(fut.result())

    results.sort(key=lambda r: r["id"])
    outliers = sorted(results, key=lambda r: (-r["badness"], r["id"]))[:12]
    keep_paths = {r["session_path"] for r in outliers}
    for r in results:
        sp = Path(r["session_path"])
        if r["session_path"] not in keep_paths and sp.exists():
            sp.unlink()
            r["session_path"] = None

    overall = summarize_bucket(results)
    by_size = {sz: summarize_bucket([r for r in results if r["size"] == sz]) for sz in ["tiny", "small", "medium", "large", "huge"]}
    by_prt = {p: summarize_bucket([r for r in results if r["prt"] == p]) for p in PRTS}
    by_group = {g: summarize_bucket([r for r in results if r["group"] == g]) for g in ["matrix_small", "matrix_medium", "matrix_large", "tiny_prt", "anti_cheese", "huge_macro"]}

    summary = {
        "wave": args.wave,
        "wall_s": round(time.time() - t0, 1),
        "overall": overall,
        "by_size": by_size,
        "by_prt": by_prt,
        "by_group": by_group,
        "outliers": outliers,
        "campaigns": results,
    }
    json_path = wave_dir / f"wave{args.wave}_sweep.json"
    with open(json_path, "w") as f:
        json.dump(summary, f, indent=2)

    lines = [
        f"# Wave {args.wave} Automated Governor Audit Sweep (100 Campaigns, {summary['wall_s']}s)",
        "",
        "## Overall Aggregate",
        f"- Win Rate: **{overall['wr_pct']}%** (`{sum(r['win'] for r in results)}/{len(results)}`), Avg Score Ratio: **{overall['avg_ratio']}**",
        f"- Eco Util: Fac `{overall['fac_pct']}%` / Mines `{overall['mine_pct']}%` | Starved SBs: `{overall['starved_sbs']}` | Stranded Spokes: `{overall['stranded_spokes']}` (`{int(overall['stranded_kt'])} kT`)",
        f"- Hygiene & Survey: 1-ship `{overall['one_ship_pct']}%` | Mature No-SB `{overall['mature_no_sb']}` | Low-Def `{overall['low_def']}` | LowFuel `{overall['low_fuel']}` | Surveyed `{overall['surveyed_pct']}%` | SoloBombers `{overall['solo_bombers']}`",
        "",
        "## By Map Size",
        "| Size | N | Win% | Ratio | Fac% | StarvedSB | Stranded | 1-ship% | LowDef | LowFuel | Survey% | SoloBmb |",
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    for sz, b in by_size.items():
        lines.append(f"| {sz} | {b['n']} | {b['wr_pct']}% | {b['avg_ratio']} | {b['fac_pct']}% | {b['starved_sbs']} | {b['stranded_spokes']} ({int(b['stranded_kt'])}kT) | {b['one_ship_pct']}% | {b['low_def']} | {b['low_fuel']} | {b['surveyed_pct']}% | {b['solo_bombers']} |")

    lines += [
        "",
        "## By PRT",
        "| PRT | N | Win% | Ratio | StarvedSB | Stranded | 1-ship% | LowDef | LowFuel | Survey% | SoloBmb |",
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    for prt, b in by_prt.items():
        lines.append(f"| {prt} | {b['n']} | {b['wr_pct']}% | {b['avg_ratio']} | {b['starved_sbs']} | {b['stranded_spokes']} | {b['one_ship_pct']}% | {b['low_def']} | {b['low_fuel']} | {b['surveyed_pct']}% | {b['solo_bombers']} |")

    lines += [
        "",
        "## Top 12 Worst Outliers (Saved for Inspection)",
        "| # | ID | Matchup | Cols | Score Ratio | StarvedSB | Stranded | LowFuel | Survey% | Badness |",
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    for i, r in enumerate(outliers, 1):
        lines.append(
            f"| {i} | `{r['id']}` | `{r['prt']}({r['pilot']}) vs {r['opp']}/{r['opp_prt']} ({r['size']})` | `{r['cols1']} vs {r['cols2']}` | `{r['score_ratio']}` | `{r['end_audit']['starved_sbs']}` | `{r['end_audit']['stranded_spokes']}` | `{r['end_status']['low_fuel']}` | `{r['end_status']['surveyed_pct']}%` | `{r['badness']}` |"
        )
    md_path = wave_dir / f"wave{args.wave}_sweep.md"
    with open(md_path, "w") as f:
        f.write("\n".join(lines) + "\n")
    print(f"WAVE_{args.wave}_SWEEP_OK wall={summary['wall_s']}s wr={overall['wr_pct']}% md={md_path}")


if __name__ == "__main__":
    main()
