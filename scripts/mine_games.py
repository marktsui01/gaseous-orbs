#!/usr/bin/env python3
"""Reusable post-benchmark game miner & behavioral anomaly detector for Gaseous Orbs!.

Usage:
    python3 scripts/mine_games.py <fork_dir> [--prt Ss] [--top 8]

Reads `<fork_dir>/summary.jsonl` and `*.fork.json` checkpoints to report:
1. Per-PRT win rates, elimination vs timeout rates, K/D vs Win% divergence flags
2. Fleet & design pathology scan across final & mid-game forks:
   - Idle large combat fleets (>=12 ships with no waypoints)
   - Single mega-stack concentration (>65% of empire warships in 1 fleet)
   - Support DD / Chaff spam (>20% of empire fleet)
   - Stale Bombard/None targeting unowned planets
   - Bombers or warships hijacked into StealCargo
   - Ship design slot pressure (>=18 ship designs)
3. Mid-game progression curves (Yr 2440/2480/2520/2580/final): colonies, ships, tech, minefields
"""

import argparse
import collections
import glob
import json
import os
import sys


def load_summary(fork_dir):
    path = os.path.join(fork_dir, "summary.jsonl")
    if not os.path.exists(path):
        return []
    rows = []
    with open(path) as f:
        for line in f:
            line = line.strip()
            if line:
                rows.append(json.loads(line))
    return rows


def print_summary_table(rows, focus_prt=None):
    if not rows:
        print("(No summary.jsonl found; scanning .fork.json files directly.)")
        return
    total = len(rows)
    elims = sum(1 for r in rows if r.get("ended_by_elim"))
    avg_t = sum(r.get("end_turn", 0) for r in rows) / max(1, total)
    peak_slots = max(
        max(r.get("cand_peak_ship_slots", 0), r.get("champ_peak_ship_slots", 0))
        for r in rows
    )
    print(
        f"=== SUMMARY ({total} matches) | Elims {elims}/{total} ({100.0*elims/total:.1f}%) "
        f"| AvgEndTurn {avg_t:.1f} | PeakShipSlots {peak_slots} ==="
    )

    if focus_prt:
        fp = focus_prt.lower()
        by_opp = collections.defaultdict(list)
        for r in rows:
            c_prt = r["cand_prt"]
            ch_prt = r["champ_prt"]
            if c_prt.lower() == fp:
                opp = ch_prt
                won = bool(r["cand_won"])
                k, l = r["cand_kills"], r["cand_losses"]
                col, opp_col = r["cand_end_col"], r["champ_end_col"]
                pk = r.get("cand_peak_ship_slots", 0)
            elif ch_prt.lower() == fp:
                opp = c_prt
                won = not bool(r["cand_won"])
                k, l = r["cand_losses"], r["cand_kills"]
                col, opp_col = r["champ_end_col"], r["cand_end_col"]
                pk = r.get("champ_peak_ship_slots", 0)
            else:
                continue
            by_opp[opp].append((won, r["ended_by_elim"], r["end_turn"], k, l, col, opp_col, pk))

        print(f"\n  Focus PRT: {focus_prt}")
        print(
            f"  {'Opp':<5} {'Win':>7} {'Elims(W/L/TO)':>14} {'AvgT':>6} {'Col(Us/Op)':>11} {'K/D':>13} {'Ratio':>6}  Flag"
        )
        for opp in sorted(by_opp):
            xs = by_opp[opp]
            n = len(xs)
            w = sum(1 for x in xs if x[0])
            we = sum(1 for x in xs if x[0] and x[1])
            le = sum(1 for x in xs if (not x[0]) and x[1])
            to = sum(1 for x in xs if not x[1])
            at = sum(x[2] for x in xs) / n
            tk = sum(x[3] for x in xs)
            tl = sum(x[4] for x in xs)
            uc = sum(x[5] for x in xs) / n
            oc = sum(x[6] for x in xs) / n
            ratio = tk / max(1, tl)
            flags = []
            if ratio >= 1.20 and w * 2 < n:
                flags.append("KD_WIN_DIVERGENCE")
            if to * 3 >= n and to >= 2:
                flags.append("STALL_PRONE")
            print(
                f"  {opp:<5} {w:>2}/{n:<2}   {we:>2}/{le:<2}/{to:<2}        {at:>5.1f}  "
                f"{uc:>4.1f}/{oc:<4.1f}  {tk:>5}/{tl:<5} {ratio:>5.2f}x  {', '.join(flags)}"
            )


def classify_design_quick(d):
    hull = d["hull"]
    name = d["name"]
    is_sb = hull in ("OrbitalFort", "SpaceDock", "OrbitalStarbase", "UltraStation", "DeathStar")
    comps = [s["component"] for s in d.get("slots", []) if s.get("count", 0) > 0]
    has_bomb = any("Bomb" in c or c == "HushABoom" for c in comps)
    has_steal = any(c in ("PickPocketScanner", "RobberBaronScanner") for c in comps)
    is_support = name.startswith("Support DD ") or name.startswith("Chaff ")
    has_weap = any(
        any(
            tok in c
            for tok in (
                "Laser",
                "Phaser",
                "Blaster",
                "Disruptor",
                "Cannon",
                "Pulverizer",
                "Torpedo",
                "Missile",
                "Blackjack",
                "Sapper",
                "Gatling",
            )
        )
        for c in comps
    )
    return {
        "is_sb": is_sb,
        "has_bomb": has_bomb,
        "has_steal": has_steal,
        "is_support": is_support,
        "has_weap": has_weap and not is_sb,
        "hull": hull,
        "name": name,
    }


def scan_forks(fork_dir, focus_prt=None, top_n=8):
    final_forks = sorted(glob.glob(os.path.join(fork_dir, "*_final.fork.json")))
    all_forks = sorted(glob.glob(os.path.join(fork_dir, "*.fork.json")))
    if not all_forks:
        print("\n(No .fork.json files found.)")
        return

    anomalies = collections.Counter()
    examples = collections.defaultdict(list)
    by_year_prt = collections.defaultdict(lambda: collections.defaultdict(list))

    # Sample mid-game progression curves by year bucket
    for path in all_forks:
        base = os.path.basename(path)
        if "_final.fork.json" in base:
            bucket = "final"
        else:
            parts = base.split("_yr")
            if len(parts) < 2:
                continue
            bucket = "yr" + parts[1].split(".")[0]
        try:
            u = json.load(open(path))
        except Exception:
            continue
        planets = u["planets"]
        owner_by_pid = {p["id"]: p["owner"] for p in planets}
        emps = list(u["empires"].values()) if isinstance(u["empires"], dict) else u["empires"]
        fleets = list(u["fleets"].values()) if isinstance(u["fleets"], dict) else u["fleets"]
        minefields = (
            list(u["minefields"].values())
            if isinstance(u["minefields"], dict)
            else u["minefields"]
        )

        for emp in emps:
            prt = emp["race"]["prt"]
            if focus_prt and prt.lower() != focus_prt.lower():
                continue
            eid = emp["id"]
            cols = sum(1 for p in planets if p["owner"] == eid)
            tech_sum = sum(emp["tech"].values())
            dmap = {d["id"]: classify_design_quick(d) for d in emp["designs"]}
            ship_slots = sum(1 for m in dmap.values() if not m["is_sb"])

            efleets = [f for f in fleets if f["owner"] == eid]
            total_ships = 0
            warship_ships = 0
            bomber_ships = 0
            support_ships = 0
            max_warship_stack = 0

            for f in efleets:
                f_ships = 0
                f_war = 0
                f_bmb = 0
                f_sup = 0
                for did_s, cnt in f["ships"].items():
                    if cnt <= 0:
                        continue
                    meta = dmap.get(int(did_s))
                    f_ships += cnt
                    if not meta:
                        continue
                    if meta["is_support"]:
                        f_sup += cnt
                    if meta["has_weap"]:
                        f_war += cnt
                    if meta["has_bomb"]:
                        f_bmb += cnt
                total_ships += f_ships
                warship_ships += f_war
                bomber_ships += f_bmb
                support_ships += f_sup
                if f_war > max_warship_stack:
                    max_warship_stack = f_war

                if bucket == "final":
                    wps = f.get("waypoints", [])
                    if f_war >= 12 and not wps and cols > 0:
                        anomalies["idle_combat_stack>=12"] += 1
                        if len(examples["idle_combat_stack>=12"]) < top_n:
                            examples["idle_combat_stack>=12"].append(
                                f"{base} {prt} flt={f['id']} war={f_war}"
                            )
                    if wps:
                        last_wp = wps[-1]
                        task = last_wp.get("task")
                        pid = last_wp.get("planet_id")
                        if task == "StealCargo" and (f_bmb > 0 or f_war > 0):
                            anomalies["combat_or_bomber_hijacked_stealcargo"] += 1
                            if len(examples["combat_or_bomber_hijacked_stealcargo"]) < top_n:
                                examples["combat_or_bomber_hijacked_stealcargo"].append(
                                    f"{base} {prt} flt={f['id']} war={f_war} bmb={f_bmb}"
                                )
                        if task == "Bombard" and pid is not None and owner_by_pid.get(pid) is None:
                            anomalies["stale_bombard_unowned"] += 1
                            if len(examples["stale_bombard_unowned"]) < top_n:
                                examples["stale_bombard_unowned"].append(
                                    f"{base} {prt} flt={f['id']} pid={pid}"
                                )

            if bucket == "final":
                if warship_ships >= 30 and max_warship_stack * 100 >= warship_ships * 65:
                    anomalies["mega_blob>=65pct"] += 1
                    if len(examples["mega_blob>=65pct"]) < top_n:
                        examples["mega_blob>=65pct"].append(
                            f"{base} {prt} max={max_warship_stack}/{warship_ships}"
                        )
                if total_ships >= 25 and support_ships * 100 >= total_ships * 20:
                    anomalies["support_dd_spam>=20pct"] += 1
                    if len(examples["support_dd_spam>=20pct"]) < top_n:
                        examples["support_dd_spam>=20pct"].append(
                            f"{base} {prt} sup={support_ships}/{total_ships}"
                        )
                if ship_slots >= 18:
                    anomalies["high_ship_slots>=18"] += 1
                    if len(examples["high_ship_slots>=18"]) < top_n:
                        examples["high_ship_slots>=18"].append(
                            f"{base} {prt} ship_slots={ship_slots}"
                        )

            own_mfs = sum(1 for m in minefields if m["owner"] == eid)
            by_year_prt[bucket][prt].append(
                (cols, tech_sum, warship_ships, bomber_ships, support_ships, ship_slots, own_mfs)
            )

    print(f"\n=== ANOMALY SCAN ({len(final_forks)} final forks) ===")
    if not anomalies:
        print("  (No major fleet/design anomalies triggered!)")
    for k, cnt in anomalies.most_common():
        print(f"  {k:<38s}: {cnt:>4d}  e.g. {', '.join(examples[k][:3])}")

    print("\n=== PROGRESSION CURVES (avg Col / Tech / Warships / Bombers / SupDD / ShipSlots) ===")
    ordered_buckets = sorted(b for b in by_year_prt if b != "final") + (
        ["final"] if "final" in by_year_prt else []
    )
    for b in ordered_buckets:
        for prt in sorted(by_year_prt[b]):
            xs = by_year_prt[b][prt]
            n = len(xs)
            avg = [sum(x[i] for x in xs) / n for i in range(7)]
            print(
                f"  {b:<6s} {prt:<4s} (n={n:>2d}): "
                f"Col={avg[0]:4.1f} Tech={avg[1]:5.1f} War={avg[2]:5.1f} "
                f"Bmb={avg[3]:4.1f} Sup={avg[4]:4.1f} Slots={avg[5]:4.1f} MF={avg[6]:3.1f}"
            )


def main():
    ap = argparse.ArgumentParser(description="Mine Gaseous Orbs! matrix archives.")
    ap.add_argument("fork_dir", help="Directory containing summary.jsonl and *.fork.json")
    ap.add_argument("--prt", default=None, help="Optional PRT filter (e.g., Ss, Sd, Ar)")
    ap.add_argument("--top", type=int, default=6, help="Max example entries per anomaly")
    args = ap.parse_args()

    rows = load_summary(args.fork_dir)
    print_summary_table(rows, focus_prt=args.prt)
    scan_forks(args.fork_dir, focus_prt=args.prt, top_n=args.top)


if __name__ == "__main__":
    main()
