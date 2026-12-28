# Arena bots

Six WASM arena bots, each with its own way of playing. `RESULTS.md` has their scores and known weak
spots. `PROPOSALS.md` has the original plan and the bar they were measured against.

| Folder | What it is |
| :--- | :--- |
| `warcaster`, `verdant`, `magpie`, `gatecrasher`, `locust`, `tripwire` | The bots. All the logic is in `src/lib.rs` (`plan`) and its modules. |
| `kit` | Shared code: the turn loop, saved memory, plain Expert orders, enemy sightings, knobs. |
| `lab` | Plays bots natively, many games at once, and compares them with plain Expert. |

This is a separate Cargo workspace, so the main workspace and its CI do not build it. Run everything
from this folder.

## Measure a change

```bash
cargo run --profile lab -p lab -- score magpie --reps 3
```

This plays the bot and plain Expert, for the same race, on the same maps. The `GAIN` line is the one to
read: the difference and its standard error. A gain under twice its error may be luck. One rep of
Platinum is 8 map pairs; 3 reps take about 30 seconds on 4 cores.

- `--suite gold` or `--suite all` changes the opponents.
- `--final` uses seeds that are kept for the last check. Do not tune against them.
- `duel <bot> <bot>` and `league` play the bots against each other.
- `KNOB_NAME=0.7 cargo run ...` overrides a `bot_kit::knob("NAME", ...)` without a rebuild.

Only one lab run happens at a time on a machine. Others wait their turn.

## Check a bot in the real sandbox

```bash
./check.sh magpie
```

This builds the WASM file, validates it, and plays full games under the arena's limits. It fails on any
fault and prints peak fuel. It plays at most 8 pairs, one per house AI, so use `lab` to measure strength.
