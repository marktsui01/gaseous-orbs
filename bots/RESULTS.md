# Results

**Wraith** (`Ss`), the seventh bot, is the strongest: it wins most of its games against each of the others.
Its results come first. The rest of this file is about the first six.

## Wraith

All at a human pace, on held-out seeds, with no faults. "Magpie" played the same maps.

| Opponent | Pairs | Magpie | First version | Second version |
| :--- | ---: | ---: | ---: | ---: |
| Verdant | 48 | 27.1% | 91.1% | 95.8% ± 2.0 |
| Gatecrasher | 48 | 25.0% | 63.5% | 69.8% ± 4.6 |
| Platinum house AIs | 48 | 83.9% | 97.9% | 96.4% ± 2.1 |
| Magpie | 24 | | 83.3% | 84.4% ± 4.7 |
| Tripwire | 24 | | 66.7% | 68.8% ± 8.4 |
| Locust | 24 | | 97.9% | 94.8% ± 3.0 |
| Warcaster | 24 | | 100.0% | 100.0% |

The third version, below, plays about as well. The first had three convoys and did not hide its attacks. No single change between the two versions
is clearly outside the error. Tuning never used these seeds, but both versions were checked on them.

How often the enemy could see a fleet the year before it reached one of their worlds, over 36 pairs against
Verdant, Gatecrasher and Tripwire:

| Fleet | First version | Second version |
| :--- | ---: | ---: |
| War fleet | 66% | 19% |
| Colony raiders | 25% | 8% |
| Mineral convoys | 10% | 14% |

A fleet moving on from one enemy world to the next is always seen, and is left out. That is about a quarter
of the war fleet's attacks. Counting them, 39% are seen, down from 75%.

- **Mineral raids:** thefts bring in about 142,000 kT a game in those matches, up from 89,000.
- **Weakest house AI:** `Ar`, at 71% over 6 pairs. The first version scored 92% there, on too few pairs to
  call it a drop.
- **In the real sandbox** (fourth version): 16 of 16 games won, no faults, peak fuel 29.5%.
- **Pace:** 25.8 actions a year on average, median 15, never over 90 (second version).
- **What it does:** armed, cloaked raiders take colonies, which is worth the most (37 ± 6 points when switched
  off in the first version). Barges keep the five busiest shipyards supplied. Cloaked convoys steal
  minerals. The war fleet is cloaked, attacks out of the dark, and skips fights that the battle forecast
  says it would lose. `wraith/PLAN.md` has what each part gained and what failed.
- **Newer rules:** these games use the corrected cloaking and stealing rules. The six-bot tables below are
  older and were not rerun.

### Third version: freighter robbery and spies

This version is about character, not strength. Corsairs ride along unseen with enemy freighters and empty them
in flight, and eight spies watch enemy worlds from the dark between them. Both versions played the same new
maps, 8 games a row:

| Opponent | Thefts a game | Of those, freighters robbed | Minerals stolen, kT a game | Enemy minerals watched after year 150 |
| :--- | ---: | ---: | ---: | ---: |
| Verdant | 56 → 116 | 68 | 184,000 → 207,000 | 86% → 97% |
| Gatecrasher | 132 → 194 | 30 | 272,000 → 328,000 | 81% → 93% |
| `expert:he` | 6 → 47 | 38 | 20,000 → 28,000 | 75% → 75% |
| `expert:is` | 9 → 23 | 20 | 34,000 → 21,000 | 74% → 89% |

"Watched" is the share of the enemy's surface minerals on worlds Wraith has looked at in the last ten years.
Spies on station went unseen 91 to 98% of the time.

| Opponent | Pairs | Second version | Third version |
| :--- | ---: | ---: | ---: |
| Gatecrasher | 24 | 68.8% ± 6.6 | 62.5% ± 8.6 |
| Magpie | 22 | 87.5% | 77.3% |
| Verdant | 6 | 83.3% | 83.3% |
| Tripwire | 6 | 66.7% | 66.7% |
| Locust, Warcaster, `expert:he`, `:is`, `:ar` | 6 each | 100% | 100% |

It may cost some points against Gatecrasher and Magpie. Neither drop is clearly outside the error.

### Fourth version: a crew that grows with the traffic

The third version always had 12 corsairs. Now there is one for each enemy freighter under way, up to 36. Both
versions played the same maps:

| Opponent | Pairs | Freighters robbed a game | Score |
| :--- | ---: | ---: | ---: |
| `expert:he` | 6 | 36 → 68 | 100% → 100% |
| `expert:is` | 6 | 26 → 55 | 100% → 100% |
| Expert that hauls more (lab only) | 8 | 32 → 84 | 100% → 100% |
| Verdant | 10 | 72 → 103 | 70% → 80% |
| Magpie | 10 | 35 → 51 | 82.5% → 72.5% |
| Gatecrasher | 10 | 34 → 43 | 72.5% → 70% |
| Tripwire | 10 | 18 → 16 | 70% → 65% |

The error on the scores below 100% is 7 to 15 points, so none of the changes is clear.

## The first six

All six bots beat plain Expert for their race by the required 10 points. Only **Verdant** and
**Tripwire** also win at least a quarter of their pairs against every other bot, which was the last
check in `PROPOSALS.md`.

| Bot | Beats Expert by 10 points | Holds up against the other bots |
| :--- | :--- | :--- |
| Verdant (`Ca`) | Yes | Yes |
| Tripwire (`Sd`) | Yes | Yes, barely: 26% against Verdant |
| Gatecrasher (`It`) | Yes | No: 11% against Tripwire |
| Magpie (`Ss`) | Yes | No: under 20% against Verdant, Tripwire and Gatecrasher |
| Locust (`He`) | Yes | No: 24% or less against Verdant, Tripwire and Gatecrasher |
| Warcaster (`Wm`) | Yes, narrowly | No: under 20% against all but Locust |

Every score here is on seeds that were kept back while the bots were being tuned, except the sandbox
check.

## Against the Platinum house AIs

Average pair score, 50% is even. "Expert" is the plain house Expert playing the same race on the same
maps. The gain is followed by its standard error.

| Bot | Pairs | Bot | Expert | Gain | Weakest opponent |
| :--- | ---: | ---: | ---: | ---: | :--- |
| Tripwire | 104 | 97.6% | 31.7% | +65.9 ± 3.6 | `He` 88% |
| Verdant | 104 | 97.8% | 55.5% | +42.3 ± 3.5 | `He`, `Ss` 92% |
| Gatecrasher | 104 | 97.1% | 58.2% | +38.9 ± 3.4 | `He` 88% |
| Locust | 104 | 79.1% | 53.1% | +26.0 ± 3.2 | `Ca` 54% |
| Magpie | 104 | 87.0% | 65.6% | +21.4 ± 2.8 | `Ar` 31% |
| Warcaster | 208 | 69.6% | 57.3% | +12.3 ± 2.1 | `Ss` 32% |

Warcaster's true gain could be slightly under 10 points.

### On the newer maps

The scores above and the league below are from before `main` evened out starting positions in generated
maps (`fa6a3c8`). A quick rerun on the new maps, 24 pairs each, with no faults:

| Bot | Bot | Expert | Gain |
| :--- | ---: | ---: | ---: |
| Tripwire | 100.0% | 31.2% | +68.8 ± 7.9 |
| Verdant | 100.0% | 55.2% | +44.8 ± 8.0 |
| Gatecrasher | 100.0% | 55.2% | +44.8 ± 7.7 |
| Locust | 81.2% | 41.7% | +39.6 ± 6.7 |
| Magpie | 90.6% | 56.2% | +34.4 ± 7.8 |
| Warcaster | 59.4% | 54.2% | +5.2 ± 6.7 |

Warcaster's gain is too uncertain to call at this sample size. The league has not been rerun.

## Against each other

The row's pair score against the column, over 24 pairs per matchup. The standard error is up to about
10 points, so Tripwire's 26 and Locust's 24 could each fall on the other side of the bar.

| | Verdant | Tripwire | Gatecrasher | Magpie | Locust | Warcaster | Average |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Verdant | - | 74 | 70 | 85 | 92 | 82 | 81 |
| Tripwire | 26 | - | 89 | 94 | 76 | 100 | 77 |
| Gatecrasher | 30 | 11 | - | 81 | 80 | 97 | 60 |
| Magpie | 15 | 6 | 19 | - | 69 | 93 | 40 |
| Locust | 8 | 24 | 20 | 31 | - | 42 | 25 |
| Warcaster | 18 | 0 | 7 | 7 | 58 | - | 17 |

## In the real sandbox

`check.sh` on the merged bots, 8 pairs each against Platinum. All six pass validation and had no faults.
This checks safety; 8 pairs are too few to judge strength.

| Bot | Games won | Peak fuel (limit for us: 50%) |
| :--- | ---: | ---: |
| Tripwire | 16 of 16 | 17.8% |
| Gatecrasher | 16 of 16 | 27.4% |
| Verdant | 15 of 16 | 34.6% |
| Magpie | 14 of 16 | 14.4% |
| Warcaster | 11 of 16 | 32.3% |
| Locust | 9 of 16 | 13.4% |

Each WASM file is 1.7 to 1.8 MB (limit 4 MB).

## How each bot plays

Numbers compare the bot with plain Expert in the Platinum games above that were still running that year.

- **Tripwire** parks small mine layers beside enemy shipyards and colonies and detonates their fields
  every year, so new ships die where they are built. At year 150 it has 70 planets against 43. The plan
  was to lure fleets into minefields; it does not do that.
- **Verdant** settles by projected income, ships colonists from full worlds to young ones, and builds
  beam battleships that need far less ironium than Expert's missile ships. At year 100 it has 35% more
  income and nearly twice the capital ships. It does not target the enemy's best planets.
- **Gatecrasher** builds a cheap gate fort at every colony it can and sends every fleet through the
  gates. At year 100 it has 34 bases against 15 and 63 planets against 46. Its waiting strike fleet made
  no measurable difference against house AIs.
- **Magpie** invades young colonies with cloaked troop ships. At year 100 it has 49 planets against 39.
  It steals colonies, not minerals, because both sides have minerals to spare. It cannot raid `Ar`.
- **Locust** builds colony ships in batches and ferries settlers to new worlds. At year 60 it has 37
  planets against 28. The planned flood of warships lowered its score and was dropped, so it is the bot
  closest in style to another one (Verdant).
- **Warcaster** forecasts attacks with the real combat code, calls off bad ones, and tests ship designs
  against enemy designs it has seen. Its economy matches Expert's. It has far more escorts (50 against 3
  at year 100) and 128 capital ships against 79 at year 150.

## Worth a look in the game itself

- **Detonation may be too strong.** Each one does at least 500 damage to every ship design in a fleet
  it catches and can be repeated yearly, and the field shrinks out of the starbase's reach before
  sweeping happens.
- **Expert's battleships for `Ca` may cost too much.** They need about 1,000 kT of ironium each, which
  mined-out worlds cannot supply. With its growth plan switched off, Verdant still scored 83% on its
  tuning maps.

## All six at a human pace

Everything above was played without a limit on actions. All six bots now have a yearly allowance
(`kit/src/rhythm.rs`): 90 actions every fifth year and 15 in the years between, or 40 until year 120.
An action is an order that changes something; rewriting a build queue counts as one.

Held-out seeds on the newer maps, Platinum, 48 pairs. The house AIs had no limit. No faults.

| Bot | No limit | Paced | Gain over Expert, paced | Mean actions, no limit | Mean, paced | Median, paced |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| Gatecrasher | 100.0% | 96.9% | +42.2 ± 5.2 | 48.2 | 27.5 | 15 |
| Verdant | 100.0% | 94.8% | +40.1 ± 6.3 | 55.5 | 28.3 | 16 |
| Magpie | 87.0% | 85.4% | +26.0 ± 5.5 | 38.8 | 24.8 | 15 |
| Locust | 86.5% | 80.2% | +37.0 ± 5.3 | 53.7 | 27.9 | 15 |
| Tripwire | 100.0% | 78.6% | +45.3 ± 5.6 | 70.1 | 25.8 | 15 |
| Warcaster | 70.8% | 60.4% | +5.7 ± 4.6 | 35.6 | 21.3 | 15 |

The league again, paced, on the newer maps, 24 pairs per matchup:

| | Gatecrasher | Verdant | Magpie | Tripwire | Locust | Warcaster | Average |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Gatecrasher | - | 58 | 88 | 66 | 88 | 98 | 79 |
| Verdant | 42 | - | 65 | 91 | 92 | 64 | 70 |
| Magpie | 12 | 35 | - | 48 | 75 | 98 | 54 |
| Tripwire | 34 | 9 | 52 | - | 46 | 100 | 48 |
| Locust | 12 | 8 | 25 | 54 | - | 56 | 31 |
| Warcaster | 2 | 36 | 2 | 0 | 44 | - | 17 |

Paced, only Gatecrasher and Verdant win a quarter of their pairs against every other bot, and
Warcaster no longer clears 10 points over Expert. Allowances of 60, 10 and 25 cost the four strongest
of the other bots 15 to 30 points each.

## Tripwire at a human pace

Tripwire now has an allowance of actions: 90 every fifth year and 15 in the years between, or 40 until
year 120. An action is an order that changes something; rewriting a build queue counts as one. Minefields
grow back over three years instead of being refilled every year. Held-out seeds, Platinum, 48 pairs:

| Version | Mean | Median | Max | Pair score |
| :--- | ---: | ---: | ---: | ---: |
| No limit | 70.1 | 71 | 253 | 100.0% |
| **Paced** | 25.8 | 15 | 90 | 78.6% ± 5.2 |
| Old version, orders cut to one busy year in five (90/15) | 23.3 | 15 | 90 | 57.3% ± 6.1 |
| Plain Expert, no limit | 31.7 | 30 | 129 | 33.3% ± 5.4 |

What did not work: longer build queues (yards full of warships stop building colony ships), leaving out
mineral packets, and holding small warship groups back.

## The house AI ladder

Every house level now shares the same logic and differs in ship design, colonist ferrying and yearly
actions (`DESIGN.md` 5.4 lists the values). Pair scores averaged over all ten races, same race on both
sides, held-out seeds. Four pairs per race for the first four rows, two for the rest, so a single race's score is
only a rough guide. No faults.

| Match | Pair score | Weakest races |
| :--- | ---: | :--- |
| Expert against Hard | 77% | Ar 50, He 56 |
| Hard against Standard | 71% | Sd 50, He, Is and Pp 56 |
| Standard against Easy | 100% | - |
| Expert against its 2026-12 version, which had no limit | 78% | Ar 25, Ss and Wm 62 |
| Hard against its 2026-12 version | 52% | Joat 12, Ar 25 |
| Standard against its 2026-12 version | 61% | Ca 12, Ar 25 |
| Easy against its 2026-12 version | 65% | Ar 38 |
| Easy against the 2026-12 Standard | 2% | - |

Mean actions a year: Easy 8, Standard 14, Hard 16, Expert 23.

`Ar` lost ground at every level. The likely cause is the action limit: on practice maps Expert without
one scored 45% against the old Expert, and 25-30% with one.

### Barges for Expert

Expert now flies the barges Wraith started with (`crates/sim_ai/src/barges.rs`). The table above is from before that.
Same race on both sides. No faults.

| Race | Expert against itself without barges (8 pairs) | Expert against Hard (4 pairs) |
| :--- | ---: | ---: |
| He | 62.5% | 75% |
| Ss | 71.9% | 100% |
| Wm | 62.5% | 75% |
| Ca | 71.9% | 100% |
| Is | 75.0% | 100% |
| Sd | 75.0% | 100% |
| Pp | 75.0% | 100% |
| It | 62.5% | 100% |
| Joat | 81.2% | 100% |
| Ar | 50.0%, never flies them | 100% |

A single race's score can be off by 8 to 14 points. The other levels are unchanged: Hard against Standard gave the
same scores before and after on four races.

Expert's fuller lanes also give Wraith more to rob. Robberies a game, over 6 pairs each: 218 to 296 against `He`,
and 78 to 150 against `Is`. Wraith still wins: 100% and 91.7%.

## Battle royales

All seven bots and some house Experts on one map, everyone for themselves, for 500 years (`lab royale`). Every game
ran to the end and there were no faults. An even split would be 12.5% of the score with 8 players and 8.3% with 12.

| Player | Medium, 8 players: wins of 16 | Share | Large, 8 players: wins of 24 | Share | Huge, 12 players: wins of 12 | Share |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| Wraith | 12 | 32% | 6 | 17% | 3 | 13% |
| Gatecrasher | 0 | 12% | 4 | 17% | 0 | 9% |
| Warcaster | 2 | 10% | 7 | 12% | 2 | 7% |
| Verdant | 0 | 9% | 4 | 15% | 1 | 9% |
| Tripwire | 1 | 8% | 1 | 10% | 0 | 4% |
| Magpie | 1 | 7% | 1 | 9% | 0 | 3% |
| Locust | 0 | 6% | 0 | 7% | 0 | 5% |
| Expert `Joat` | 0 | 13% | 1 | 13% | 0 | 7% |
| Expert `Ar` | - | - | - | - | 5 | 14% |
| Expert `Is` | - | - | - | - | 0 | 12% |
| Expert `Ca` | - | - | - | - | 1 | 9% |
| Expert `Pp` | - | - | - | - | 0 | 8% |

- Wraith survived all 52 games, and its share grew every century on every map size.
- Verdant leads for the first 200 years, then fades: 25% to 15% on large maps.
- Warcaster is all or nothing. It won the most large games but came 4.8th on average.
- Raiders swap worlds. Wraith and Magpie each took about 160 planets a game from the other on large maps, many of
  them the same ones.
