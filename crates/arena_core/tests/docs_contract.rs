use arena_core::{
    spawn_arena_universe, validate_bot_state, validate_orders_strings, BotTurnRequest,
    BotTurnResponse, SeatSpawnSpec, WorkerLimits, ARENA_PROTOCOL_VERSION, DEFAULT_TIME_BUDGET_MS,
};
use serde::Serialize;
use serde_json::Value;
use sim_core::rules::validate_design_strict_for_empire;
use sim_core::state::{
    AiDifficulty, ComponentId, HullId, Lrt, Prt, TechField, WaypointTask, MAX_FLEET_WAYPOINTS,
    MAX_ORDER_DELETE_DESIGNS, MAX_ORDER_DETONATE_MINEFIELDS, MAX_ORDER_FLEET_ENTRIES,
    MAX_ORDER_FLEET_OPS, MAX_ORDER_NEW_DESIGNS, MAX_ORDER_PLANET_ENTRIES, MAX_PLANET_QUEUE_ITEMS,
};
use sim_core::visibility::build_player_view;
use std::collections::{BTreeSet, HashSet};
use std::mem::discriminant;

const EXAMPLE_REQUEST_JSON: &str = include_str!("../../../docs/examples/bot_turn_request.json");
const EXAMPLE_RESPONSE_JSON: &str = include_str!("../../../docs/examples/bot_turn_response.json");
const SCHEMA_JSON: &str = include_str!("../../../docs/bot_protocol.schema.json");

fn serialized_enum_set<T: Serialize + Copy>(items: &[T]) -> BTreeSet<String> {
    items
        .iter()
        .map(|item| {
            serde_json::to_value(item)
                .expect("serialize enum variant")
                .as_str()
                .expect("unit enum serializes as string")
                .to_string()
        })
        .collect()
}

fn schema_enum_set(schema: &Value, def_name: &str) -> BTreeSet<String> {
    schema["$defs"][def_name]["enum"]
        .as_array()
        .unwrap_or_else(|| panic!("missing $defs.{def_name}.enum in bot_protocol.schema.json"))
        .iter()
        .map(|v| {
            v.as_str()
                .unwrap_or_else(|| panic!("non-string enum value in $defs.{def_name}"))
                .to_string()
        })
        .collect()
}

#[test]
fn example_bot_turn_request_deserializes_and_round_trips() {
    let req: BotTurnRequest =
        serde_json::from_str(EXAMPLE_REQUEST_JSON).expect("valid example BotTurnRequest");
    let limits = WorkerLimits::default();
    assert_eq!(req.protocol_version, ARENA_PROTOCOL_VERSION);
    assert_eq!(req.year, 2400 + req.turn_index);
    assert_eq!(req.time_budget_ms, limits.wall_ms_per_turn);
    assert_eq!(req.fuel_budget, Some(limits.fuel_per_turn));
    validate_bot_state(&req.bot_state).expect("valid example request bot_state");
    assert!(!req.view.owned_planets.is_empty());
    assert!(!req.view.planet_reports.is_empty());
    assert!(!req.view.owned_fleets.is_empty());
    assert!(!req.view.scanned_fleets.is_empty());
    assert!(!req.view.visible_minefields.is_empty());
    assert!(!req.view.visible_packets.is_empty());
    assert!(!req.view.visible_salvage.is_empty());
    assert!(!req.view.turn_log.is_empty());

    let compact = serde_json::to_string(&req).expect("re-serialize BotTurnRequest");
    assert!(!compact.contains('\n'));
    let _round_trip: BotTurnRequest =
        serde_json::from_str(&compact).expect("round-trip BotTurnRequest");
}

#[test]
fn example_bot_turn_response_deserializes_validates_and_covers_all_orders() {
    let req: BotTurnRequest =
        serde_json::from_str(EXAMPLE_REQUEST_JSON).expect("valid example BotTurnRequest");
    let resp: BotTurnResponse =
        serde_json::from_str(EXAMPLE_RESPONSE_JSON).expect("valid example BotTurnResponse");

    validate_bot_state(&resp.bot_state).expect("valid example response bot_state");
    validate_orders_strings(&resp.orders).expect("valid example order strings");

    let ord = &resp.orders;
    assert!(ord.research_field.is_some());
    assert!(ord.research_pct.is_some());
    assert!(ord.next_research.is_some());
    assert!(!ord.planet_queues.is_empty());
    assert!(!ord.fleet_waypoints.is_empty());
    assert!(!ord.fleet_battle_plans.is_empty());
    assert!(!ord.fleet_repeat_orders.is_empty());
    assert!(!ord.fleet_ops.is_empty());
    assert!(!ord.fleet_renames.is_empty());
    assert!(!ord.planet_routes.is_empty());
    assert!(!ord.planet_packet_orders.is_empty());
    assert!(!ord.new_designs.is_empty());
    assert!(!ord.delete_designs.is_empty());
    assert!(!ord.detonate_minefields.is_empty());

    validate_design_strict_for_empire(&ord.new_designs[0], &req.view.empire)
        .expect("example new_designs[0] must be valid for the example empire");

    let queue_kinds: HashSet<_> = ord
        .planet_queues
        .values()
        .flatten()
        .map(|item| discriminant(&item.kind))
        .collect();
    assert_eq!(
        queue_kinds.len(),
        20,
        "example bot_turn_response.json should cover all 20 QueueItemKind variants"
    );

    let wp_tasks: HashSet<_> = ord
        .fleet_waypoints
        .values()
        .flatten()
        .map(|wp| discriminant(&wp.task))
        .collect();
    assert_eq!(
        wp_tasks.len(),
        17,
        "example bot_turn_response.json should cover all 17 WaypointTask variants"
    );

    let cargo_actions: HashSet<_> = ord
        .fleet_waypoints
        .values()
        .flatten()
        .filter_map(|wp| match wp.task {
            WaypointTask::Transport(t) => Some([
                discriminant(&t.ironium),
                discriminant(&t.boranium),
                discriminant(&t.germanium),
                discriminant(&t.colonists),
                discriminant(&t.fuel),
            ]),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        cargo_actions.len(),
        11,
        "example bot_turn_response.json should cover all 11 CargoAction variants"
    );

    let fleet_ops: HashSet<_> = ord.fleet_ops.iter().map(discriminant).collect();
    assert_eq!(
        fleet_ops.len(),
        5,
        "example bot_turn_response.json should cover all 5 FleetOp variants"
    );
}

#[test]
fn json_schema_enums_stay_in_sync_with_sim_core() {
    let schema: Value =
        serde_json::from_str(SCHEMA_JSON).expect("docs/bot_protocol.schema.json is valid JSON");

    for required_def in [
        "BotTurnRequest",
        "BotTurnResponse",
        "PlayerView",
        "EmpireOrders",
    ] {
        assert!(
            schema["$defs"].get(required_def).is_some(),
            "missing $defs.{required_def} in bot_protocol.schema.json"
        );
    }

    assert_eq!(schema_enum_set(&schema, "Prt"), serialized_enum_set(&Prt::ALL));
    assert_eq!(schema_enum_set(&schema, "Lrt"), serialized_enum_set(&Lrt::ALL));
    assert_eq!(
        schema_enum_set(&schema, "TechField"),
        serialized_enum_set(&TechField::ALL)
    );
    assert_eq!(
        schema_enum_set(&schema, "HullId"),
        serialized_enum_set(&HullId::ALL)
    );
    assert_eq!(
        schema_enum_set(&schema, "ComponentId"),
        serialized_enum_set(&ComponentId::ALL)
    );

    let order_props = &schema["$defs"]["EmpireOrders"]["properties"];
    assert_eq!(
        order_props["planet_queues"]["maxProperties"].as_u64(),
        Some(MAX_ORDER_PLANET_ENTRIES as u64)
    );
    assert_eq!(
        order_props["planet_queues"]["additionalProperties"]["maxItems"].as_u64(),
        Some(MAX_PLANET_QUEUE_ITEMS as u64)
    );
    assert_eq!(
        order_props["fleet_waypoints"]["maxProperties"].as_u64(),
        Some(MAX_ORDER_FLEET_ENTRIES as u64)
    );
    assert_eq!(
        order_props["fleet_waypoints"]["additionalProperties"]["maxItems"].as_u64(),
        Some(MAX_FLEET_WAYPOINTS as u64)
    );
    assert_eq!(
        order_props["fleet_battle_plans"]["maxProperties"].as_u64(),
        Some(MAX_ORDER_FLEET_ENTRIES as u64)
    );
    assert_eq!(
        order_props["fleet_repeat_orders"]["maxProperties"].as_u64(),
        Some(MAX_ORDER_FLEET_ENTRIES as u64)
    );
    assert_eq!(
        order_props["fleet_renames"]["maxProperties"].as_u64(),
        Some(MAX_ORDER_FLEET_ENTRIES as u64)
    );
    assert_eq!(
        order_props["planet_routes"]["maxProperties"].as_u64(),
        Some(MAX_ORDER_PLANET_ENTRIES as u64)
    );
    assert_eq!(
        order_props["planet_packet_orders"]["maxProperties"].as_u64(),
        Some(MAX_ORDER_PLANET_ENTRIES as u64)
    );
    assert_eq!(
        order_props["fleet_ops"]["maxItems"].as_u64(),
        Some(MAX_ORDER_FLEET_OPS as u64)
    );
    assert_eq!(
        order_props["new_designs"]["maxItems"].as_u64(),
        Some(MAX_ORDER_NEW_DESIGNS as u64)
    );
    assert_eq!(
        order_props["delete_designs"]["maxItems"].as_u64(),
        Some(MAX_ORDER_DELETE_DESIGNS as u64)
    );
    assert_eq!(
        order_props["detonate_minefields"]["maxItems"].as_u64(),
        Some(MAX_ORDER_DETONATE_MINEFIELDS as u64)
    );
}

#[test]
fn live_arena_turn_request_serializes_as_single_line_ndjson() {
    let u = spawn_arena_universe(
        42,
        36,
        "small",
        SeatSpawnSpec {
            empire_id: 1,
            name: "BotA",
            prt: Prt::Joat,
            difficulty: AiDifficulty::Standard,
            cheese: None,
        },
        SeatSpawnSpec {
            empire_id: 2,
            name: "BotB",
            prt: Prt::Wm,
            difficulty: AiDifficulty::Hard,
            cheese: None,
        },
    );
    let view = build_player_view(&u, 1).expect("player view for empire 1");
    let req = BotTurnRequest {
        protocol_version: ARENA_PROTOCOL_VERSION,
        match_id: "arn_1_0".to_string(),
        game_index: 0,
        total_games: 2,
        turn_index: 0,
        year: u.year,
        time_budget_ms: DEFAULT_TIME_BUDGET_MS,
        fuel_budget: None,
        bot_state: None,
        view,
    };
    let line = serde_json::to_string(&req).expect("serialize live BotTurnRequest");
    assert!(!line.contains('\n'));
    let decoded: BotTurnRequest =
        serde_json::from_str(&line).expect("deserialize live BotTurnRequest");
    assert_eq!(decoded.year, 2400);
    assert_eq!(decoded.view.empire.id, 1);
}
