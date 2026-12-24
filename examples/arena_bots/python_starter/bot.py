#!/usr/bin/env python3
"""Minimal zero-dependency Stage 1 AI Arena starter bot for Gaseous Orbs!"""
import json
import math
import sys


def empty_orders():
    return {
        "research_field": None,
        "research_pct": None,
        "planet_queues": {},
        "fleet_waypoints": {},
        "fleet_battle_plans": {},
        "new_designs": [],
        "delete_designs": [],
    }


def choose_orders(req):
    view = req["view"]
    state = json.loads(req.get("bot_state") or "{}")
    visited = set(state.get("visited", []))

    emp = view["empire"]
    orders = empty_orders()
    orders["research_field"] = "Energy" if (req["turn_index"] % 3 == 0) else "Propulsion"
    orders["research_pct"] = 25

    zero_cost = {
        "resources": 0,
        "minerals": {"ironium": 0, "boranium": 0, "germanium": 0},
    }
    owned_ids = set()
    for p in view.get("owned_planets", []):
        owned_ids.add(p["id"])
        if not p.get("queue"):
            orders["planet_queues"][str(p["id"])] = [
                {"kind": "AutoFactory", "count": 50, "partial_paid": zero_cost},
                {"kind": "AutoMine", "count": 50, "partial_paid": zero_cost},
            ]

    unowned = [
        pr for pr in view.get("planet_reports", [])
        if pr["id"] not in owned_ids
        and (pr.get("intel") is None or pr["intel"].get("owner") is None)
    ]

    for fl in view.get("owned_fleets", []):
        if fl.get("waypoints"):
            continue
        candidates = [p for p in unowned if p["id"] not in visited] or unowned
        if not candidates:
            continue
        target = min(
            candidates,
            key=lambda p: math.hypot(p["x"] - fl["x"], p["y"] - fl["y"]),
        )
        visited.add(target["id"])
        task = "Colonize" if fl.get("cargo_colonists", 0) >= 100 else "None"
        orders["fleet_waypoints"][str(fl["id"])] = [
            {
                "x": target["x"],
                "y": target["y"],
                "planet_id": target["id"],
                "target_fleet_id": None,
                "warp": 5,
                "task": task,
            }
        ]

    state["visited"] = sorted(visited)[-200:]
    state["turns_seen"] = int(state.get("turns_seen", 0)) + 1
    return {"orders": orders, "bot_state": json.dumps(state)}


def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        req = json.loads(line)
        resp = choose_orders(req)
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
