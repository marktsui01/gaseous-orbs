# Arena bots

Seven WASM arena bots, each with its own way of playing. `RESULTS.md` has their scores and known weak
spots. `PROPOSALS.md` has the original plan for the first six and the bar they were measured against.
`wraith/PLAN.md` has the plan for the seventh, and what each part of it gained.

| Folder | What it is |
| :--- | :--- |
| `warcaster`, `verdant`, `magpie`, `gatecrasher`, `locust`, `tripwire`, `wraith` | The bots. All the logic is in `src/lib.rs` (`plan`) and its modules. |
| `kit` | Shared code: the turn loop, saved memory, plain Expert orders, enemy sightings, battle forecasts, knobs. |
| `house`, `legacy` | The house AIs as bots for any race, and the list of frozen AIs. |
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
- `duel <bot> <bot>` and `league` play the bots against each other. Add `--against <bot>` to a duel to
  compare two bots with the same opponent on the same maps.
- `royale` puts every bot and `--experts joat,pp,...` on one map, everyone for themselves. It prints places,
  shares of the total score, and who took planets from whom. A large game takes about 3 minutes on one core.
- `--eyes` prints the share of a bot's warships in deep space that the opponent saw.
- `KNOB_NAME=0.7 cargo run ...` overrides a `bot_kit::knob("NAME", ...)` without a rebuild.

Only one lab run happens at a time on a machine. Others wait their turn.

## Check a bot in the real sandbox

```bash
./check.sh magpie
```

This builds the WASM file, validates it, and plays full games under the arena's limits. It fails on any
fault and prints peak fuel. It plays at most 8 pairs, one per house AI, so use `lab` to measure strength.

## Play against a frozen AI

`legacy/manifest.json` lists house AIs and bots frozen at a milestone. They never change, so they are a fixed
yardstick while `crates/sim_ai` improves. They play inside the arena sandbox.

```bash
./legacy.sh get
cargo run --profile lab -p lab -- score expert-2026-12:wm
cargo run --profile lab -p lab -- duel magpie expert-2026-12:wm
```

`score` compares the frozen version with today's Expert, so `GAIN` is how much better the old one is.
A negative `GAIN` means the house AI has improved since. Rarely, WASM and native code settle a decision
differently (one turn in four Ar games when this was checked).

- The WASM files are not in git. `legacy.sh get` downloads them from the GitHub release `legacy-<id>` and
  checks the hash. If that fails, it rebuilds the file from its listed commit.
- `./legacy.sh freeze house_expert` freezes the current Expert. Do it just before a big change to the house AI,
  then publish the file as a release on the commit it names.
- A frozen AI also has the rules it was built with. If a rule change makes one fault, take it off the
  list.
