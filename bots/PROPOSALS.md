# WASM bot proposals

Status: all six bots are built, including both reserves. See `RESULTS.md` for how they scored. The text
below is the original plan; several bots ended up working differently.

The aim is a small set of WASM arena bots that play differently from each other and from the house
AIs, each strong enough to hold a place in the league. Each bot is built by its own agent.

## Recommendation

Build four: **Warcaster**, **Verdant**, **Magpie** and **Gatecrasher**. Upload the best two.

An account can only have two live WASM bot lineages (`MAX_WASM_LINEAGES_PER_USER` in
`crates/server/src/arena_db.rs`), so four candidates compete for two places. The other two can still
be used as local sparring partners, or swapped in later by retiring a live one.

## What was measured

A test bot that embeds the house Expert AI (`sim_ai` compiled to WASM) was run through the real
sandbox.

- **It fits.** The module is 1.7 MB (limit 4 MB) and passes validation. Across 1,344 full games
  (840 on `main`, 504 here) it had no faults. Peak fuel was 33% of the limit for `Ar` and at most 17% for every other race.
- **So nobody starts from zero.** Each bot can call Expert for a full set of orders, then replace the
  parts its strategy cares about.
- **There is room to think.** At least 80% of the per-turn budget is unused outside `Ar`.

Score of the plain Expert copy by race, as average pair score (50% is even). Each figure covers three
seeds: 18 mirrored pairs for Gold and 24 for Platinum, so treat gaps under about 10 to 15 points as
noise.

| Race | Gold, `main` | Platinum, `main` | Gold, this branch | Platinum, this branch |
| :--- | ---: | ---: | ---: | ---: |
| `Ca` | 74 | 72 | 75 | 45 |
| `Wm` | 83 | 59 | 86 | 62 |
| `Ss` | 86 | 56 | 82 | 73 |
| `He` | 74 | 50 | 74 | 49 |
| `Ar` | 38 | 49 | not run | not run |
| `It` | 75 | 48 | 74 | 62 |
| `Sd` | 54 | 34 | 64 | 23 |
| `Pp` | 46 | 24 | not run | not run |
| `Is` | 46 | 23 | not run | not run |
| `Joat` | 29 | 20 | not run | not run |

This branch starts from `claude/quirky-lamport-jjegpn`, whose stronger Expert is also the opponent
here. **These are the numbers to beat**: a bot that only matches its race's row has added nothing.

The two columns differ enough to matter: `Ca` looked like the best race on `main` and is average here,
while `Ss` went from good to best.

On this branch, 54% of the 504 games ended by the 10x resource rule (ten straight years at ten times
the opponent's resources) and 46% by elimination. On `main` it was 79% by the 10x rule. Growth still
decides many games, but the stronger Expert now finishes off a beaten opponent, so a bot also has to
survive.

## Gaps in the house AI the bots can use

- **It has no memory.** It plans each turn from the current view alone. Bots get 64 KB of saved state
  per turn, so they can remember enemy fleets that left scanner range, routes, and past losses.
- **It mostly judges battles by a power estimate.** Only `Ar` simulates battles before fighting
  (`ar_vcr.rs`). The real combat code (`sim_core::combat`) can be linked into a bot.
- **Its raiders take the nearest target.** They do not weigh value, escorts or previous visits.
- **It never uses patrol orders.**

## The proposals

### 1. Warcaster (`Wm`): only takes fights it expects to win

- **Idea:** before committing a fleet, run the real combat code against the enemy ships it can see or
  remembers, and compare attack, wait, merge or retreat. Choose new warship designs the same way,
  against the enemy designs it has seen.
- **Different from:** Frigate Rush, which attacks early on a fixed plan.
- **First test:** replace only the attack-or-wait decision.
- **Main risk:** hidden ships and starbases make forecasts wrong, so it needs a safety margin.

### 2. Verdant (`Ca`): wins by the 10x rule

- **Idea:** plan expansion several years ahead, using this race's free terraforming to claim worlds
  others cannot use. Spend on ships only what is needed to hold its worlds, then hit the enemy's
  highest-income planets to finish.
- **Different from:** Eco Turtle, which sits behind defences.
- **First test:** choose colony targets by projected income over 30 years instead of current quality.
- **Main risk:** being overrun. Plain Expert's `Ca` score fell sharply against the stronger house AI, so
  this bot has the most room to improve and the most to prove.

### 3. Magpie (`Ss`): starves the opponent

- **Idea:** hunt colony ships and freighters with cloaked raiders, steal minerals, and avoid real
  battles. It remembers enemy routes and which targets were guarded.
- **Different from:** every current house bot. None is built around raiding.
- **First test:** choose raid targets by value and risk instead of distance.
- **Main risk:** raiding may cost more than it takes, and its baseline of 73 is the highest of any race,
  so it has the hardest score to beat.

### 4. Gatecrasher (`It`): one large fleet, anywhere next turn

- **Idea:** build a stargate network early and keep one concentrated fleet that jumps to wherever it
  is needed, so it defends everything with fewer ships. Colonists also travel by gate.
- **Different from:** the house AI, which uses gates as occasional shortcuts.
- **First test:** place gates to cover all colonies, and measure response time to attacks.
- **Main risk:** gates have mass and range limits that restrict which ships can jump.

### Reserves

- **Locust (`He`):** many tiny colonies at double growth, spread too widely to stop.
- **Tripwire (`Sd`):** lays mines while moving, lures fleets in, then detonates. Very distinct, but
  its baseline is low and it is close to the house Mine Wall.

### Not recommended

`Joat`, `Is` and `Pp` start too far behind on `main`, and `Pp` would overlap with Packet Spam. `Ar` uses the most
fuel and already has the most specialised house code, so there is less to add.

## How the agents would work

1. **Foundation first, by one agent.** Before anyone else starts:
   - `bots/kit`: reading the turn, saved memory, calling Expert, and falling back to Expert's orders
     when a bot's own planning fails.
   - A bot-versus-bot command. `arena_worker local` only plays the house AIs today.
   - One script that builds a bot, plays a fixed set of seeds and prints its score against the table.
2. **Four agents in parallel**, one per bot, each in its own worktree and only editing `bots/<name>/`.
   Changes to the kit go through the lead session.
3. **One change at a time.** An agent keeps a change only if it improves the score on tuning seeds.
   The final score uses separate seeds the agent never saw, so bots are not tuned to the test.
4. **Playing in turns.** This container has 4 cores and a 42-pair check uses all of them for about a
   minute, so agents share a queue for match runs.

### A bot is accepted when

| Check | Bar |
| :--- | :--- |
| Safe | No faults, and peak fuel under 50% of the limit |
| Stronger | Platinum score at least 10 points above its race's row, over 100 or more unseen pairs |
| Distinct | Its orders clearly differ from plain Expert's for the same race, in fleet mix, colony pace, or where its fleets go |
| Not one-sided | Wins at least a quarter of its pairs against each of the other three |

An agent stops and reports if its first test, plus two follow-ups, shows no gain. A reserve then takes
its place.

## Decisions needed

1. Which bots to build. Default: the four above.
2. Whether to keep the two-lineage limit. Default: keep it, and upload the best two.

Uploading to the live arena is a separate step that needs approval each time.
