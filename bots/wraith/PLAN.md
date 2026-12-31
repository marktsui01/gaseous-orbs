# Wraith: plan for a Super-Stealth bot

Status: finished, and accepted on held-out seeds. Scouting (5) and ambushes (7) did not help and were
dropped, apart from a veto on bad attacks. `../RESULTS.md` has the final scores.

## Results so far

Pair score in %. Every table plays all its versions on the same maps, which were not used to choose the
settings. The error is about 5 points on an average of both columns.

| Version | Verdant | Gatecrasher |
| :--- | ---: | ---: |
| Magpie | 32 | 12 |
| Magpie with Haul | 65 | 42 |
| Haul and armed raiders | 67 | 42 |
| Haul and cloaked warships | 66 | 47 |
| Haul, raiders and cloaks | 80 | 61 |

Another 48 pairs, for Heist:

| Version | Verdant | Gatecrasher |
| :--- | ---: | ---: |
| Magpie | 32 | 10 |
| Haul, raiders and cloaks | 80 | 50 |
| **With Heist** | **91** | **61** |

| Opponent | Magpie | Wraith |
| :--- | ---: | ---: |
| `expert:ar` | 58 | 81 |
| Tripwire | 65 | 75 |
| Locust | 85 | 100 |
| Warcaster | 100 | 100 |
| Platinum | 86 | 89 |

- **Haul is worth 31 ± 5 points.** It works as well as the magic freight test below promised.
- **Raiders and cloaks need each other.** Alone, each gained little. Together they gained 18 ± 5, and 25 ± 5
  on another 48 pairs.
- **Heist is worth 11 ± 4 points,** and 15 ± 4 on the maps used to choose the number of convoys. One convoy
  gained less than three, and six no more than three.
- **A convoy brings home about 300 kT a year** in full loads of 5,000 kT, and lives about 95 years.
- **How well convoys are cloaked made no difference here.** 98%, 93% and the bare 75% all scored within 3
  points, probably because no bot hunts lone convoys. They keep 98% for opponents that might.
- **Eyes was built, tested and dropped.** Two scouts sent to the far side found an enemy world by year 35 in
  6 of 12 games, up from none, and by year 50 in 11, up from 6. The score did not follow: -5 ± 5 with two
  spies, -13 ± 6 with four, and -3 ± 3 when Expert kept four scouts first.
- **Ambush became a veto.** The battle forecast calls off attacks the war fleet should lose, and picks its
  tactic. That gained 17 ± 5 and 7 ± 5 on two sets of 48 pairs. Also sending idle fleets to attack bases
  the forecast says they would beat added nothing: +5 ± 5 against +17 for the veto alone on the first set,
  +6 against +7 on the second with stricter limits.
- **A separate strike fleet was built, worked, and was dropped.** Cloaked warships with four or five Rogues
  carrying 150,000 troops each waited in the dark, broke bases and landed the same year. It won 77% of its
  strikes, and under 4% were seen coming. It still cost 9 to 23 points: Expert saw a smaller navy and
  built more warships instead of growing. Fewer ships or fewer troops did not fix it.
- **Veil hides every attack instead.** Expert keeps command, but an armed fleet bound for an enemy world
  first stops one jump away, out of sight. It may cost a few points: -6 ± 3 on its own, and -2 ± 3
  together with bigger holds for the convoys. It is kept because being unseen is the point of this bot.
- **Bigger mineral raids work.** Six convoys that also count what the enemy loses gained 9 ± 3, 5 ± 3 and
  7 ± 4 on three sets of 48 pairs. Ten convoys, a stronger bonus, larger stocks at home or rushing the
  Robber Baron did not help further.
- **Corsairs rob freighters in flight.** There is one for each enemy freighter under way, from 12 to 36. A
  fixed 24 did as well against Expert and Verdant. Against Gatecrasher and Magpie, which fly fewer
  freighters, it added little and took shipyard time from raiders and convoys.
- **Enemies that haul more get robbed more.** Expert with our own Haul on top had twice the cargo in flight.
  Twelve corsairs robbed it no more often than plain Expert, a crew that grows 84 times a game against 50.
  Haul also made Expert stronger: 75% ± 9 against plain Expert at the same pace, over 8 pairs.
- **Limits of corsairs.** Keeping them away from minefields or starbases saved few and gained
  nothing. Riding along with an empty freighter stole about as much as hit-and-run, and suits the bot better.
- **Ride at warp 6.** Our race has Cheap Engines, which fail one year in ten above that. It was the main
  reason freighters slipped away.
- **`heading_dx` and `heading_dy` are last year's whole move,** not a direction. Do not multiply them by speed.
- **Spies come after convoys.** Eight cloaked Frigates sit in empty space, where they see further than they
  are seen. Built before the first convoys they cost up to half the convoy thefts, and points too. Built
  after 12 convoy ships are out (or from year 150) they did no harm we could measure. The earliest spy a
  tech allows would be noticed before it saw anything, so the bot waits for a better one.
- **Haul settings:** leaving only 40 kT behind (200 at a base) beat keeping more. More barges, or feeding 3
  or 8 yards instead of 5, did not help. Avoiding a guarded world for 8 years did as well as 25.

The rest of this file is the plan. Its numbers come from a throwaway prototype, on tuning seeds.

**Idea:** the enemy never sees it coming. Wraith keeps its own shipyards fed, robs the enemy's stockpiles
with cloaked freighters, and lands troops from cloaked ships that carry their own guns. Later, a cloaked
main fleet strikes only where the real combat code says it wins, then disappears.

Wraith plays `Ss`, like Magpie, and starts from Magpie's code. Magpie is the bot to beat.

## What the rules allow

- **Cloaks are nearly free for `Ss`.** Every ship starts at 300 cloak points (75%). Points are added per
  design and are not divided by hull mass, so one part does as much for a battleship as for a scout.
  This matches the original Stars!.
- **Transport Cloaks do nothing on armed ships**, as in the original game.
  Use Stealth, Super-Stealth and Ultra-Stealth Cloaks.
- **Only `Is` can counter it.** Tachyon Detectors need that race.
- **House AIs react only to fleets they can see.** That covers scrambles, emergency designs and alarms.
- **Orbit is not hidden.** An enemy planet always sees fleets orbiting it. Stealth buys a surprise
  arrival, not a safe stay.
- **Combat comes before invasion in the same year.** A ship that breaks a base can land troops at once,
  if no armed enemy ship is left in orbit.
- **A Rogue can do both jobs.** It holds 500 kT, and its General slots take beam weapons.
- **A thief is safe over a starbase if it is unarmed.** Bases ignore unarmed fleets, but one armed ship in
  the fleet starts a battle. Any armed enemy ship in orbit kills thieves before they steal.
- **Only the Robber Baron robs planets** (Energy 10, Electronics 15, Biotech 10: about year 100). One in the
  fleet is enough, and it fills every hold there.
- **Thieves take Ironium first,** then Boranium, then Germanium. They cannot choose.
- **Gate forts are weak.** Gatecrasher's have 100 armour and no guns. Any base at all stops Magpie.

## What the prototype showed

Pair score over 24 pairs, all versions on the same maps:

| Version | Against Verdant | Against Gatecrasher |
| :--- | ---: | ---: |
| Magpie | 29 ± 8 | 23 ± 8 |
| Light cloaks on warships | 47 ± 8 | 14 ± 5 |
| Light cloaks and armed raiders | 58 ± 9 | 29 ± 7 |
| Armed raiders, no cloaks | 41 ± 7 | 17 ± 6 |
| **Armed raiders, no Transport Cloaks on armed ships** | **51 ± 8** | 27 ± 7 |

The last row is the one to build. The rows above it with light cloaks used Transport Cloaks.

**Minerals are the larger lever.** This test moved minerals by magic to our five busiest worlds, on top of
the last row above and under the new cloak rules. It shows the most that perfect freight could be worth:

| Moved each year | From year | Against Verdant | Against Gatecrasher |
| :--- | ---: | ---: | ---: |
| Nothing | | 51 ± 8 | 20 ± 5 |
| 3,000 kT of our own | 60 | **77 ± 6** | **70 ± 8** |
| 1,000 kT of our own | 110 | 57 ± 8 | 37 ± 6 |
| 3,000 kT of our own | 110 | 72 ± 8 | 44 ± 6 |
| 10,000 kT of our own | 110 | 77 ± 7 | 60 ± 6 |
| 1,000 kT stolen | 110 | 68 ± 9 | 47 ± 6 |
| 3,000 kT stolen | 110 | **81 ± 7** | **79 ± 5** |
| 3,000 kT destroyed, not kept | 110 | 55 ± 7 | 35 ± 6 |

- **Both sides have plenty, in the wrong places.** We hold about 130,000 kT after year 100, yet our busiest
  worlds are often short of Ironium (about 30% of the time) or Germanium (36%), and rarely Boranium (6%).
- **Haul first.** It is safe, needs no special tech and starts 50 years before stealing can.
- **Then steal.** For the same tonnage from year 110, stolen minerals beat our own, clearly so against
  Gatecrasher (79 to 44).
- **Real freight will do worse.** Ships take years, some are lost, and enemies may start to guard.

- **Verdant:** a large gain. **Gatecrasher:** not solved; that difference is within the noise.
- **Light cloaks beat full ones.** 600 points is 87.5% cloak. A 500 ly scanner then sees 62 ly, less than
  the 81 ly a warp 9 fleet covers in a year. Full cloaking (1,380 points) replaces targeting computers.
  Over 12 pairs it scored 25 against Verdant, where light cloaks scored 48.
- **Cloaks do hide the fleet.** Share of our warships in deep space that Verdant saw after year 150:
  74% with none, 33% light, 6% full (4 pairs).
- **Separate escorts did not work.** Small warships sent ahead broke up to 20 bases in a game, but troops
  never arrived the same year. Taking 14 warships for it scored 0% against Gatecrasher.
- **It starts blind.** In 79 of 96 logged games it knew of no enemy world at year 50.

Not tested: the house AIs, except `Ar` over 12 pairs (52 for Magpie, 71 with light cloaks), and the
WASM sandbox.

## Design

| Part | What it does |
| :--- | :--- |
| **Raider** | Magpie's thief with beams in its first General slot. May target worlds with a base when their population is under 250,000. |
| **Shroud** | Adds cloak to each new warship design, up to 600 points where the tech allows. |
| **Haul** | Freighters that carry spare Ironium and Germanium to our busiest worlds, from about year 50. |
| **Heist** | A cloaked Rogue with a Robber Baron, leading Large Freighters that rob rich, unguarded worlds. |
| **Veil** | Sends attacks by way of a dark spot one jump from the target. |
| **Caution** | Warcaster's battle forecast, now in `bot_kit`. Calls off attacks the main fleet should lose. |
| **Corsair** | Cloaked Rogues with a Pick Pocket scanner that rob enemy freighters in flight. |
| **Spies** | Cloaked Frigates with penetrating scanners that watch enemy worlds from the dark. |
| Eyes (dropped) | Early scouts that find enemy colonies and keep watching them. |
| Ambush (dropped) | Sends the main fleet from out of sight, only into fights it wins. |

**Code layout**

- `bots/wraith/src/`: `lib.rs` (`plan`), `heist.rs`, `corsair.rs`, `spies.rs`, `shroud.rs`,
  `veil.rs`, `freight.rs`.
- Magpie's `raid` and `thief` become public and take a `Style`. Magpie's own style must keep today's
  behaviour exactly, so there is one copy of the raiding code.
- `bot_kit::forecast` and `bot_kit::caution` came from Warcaster, which still uses them.

**Haul**

Haul now lives in `crates/sim_ai/src/barges.rs`, and the house Expert uses it too.

- Send minerals to the five worlds with the most factories. Take them from the others, leaving each enough
  for its own queue. Load the mineral the target lacks; skip Boranium unless it is short.
- Give each freighter one repeating route (`Transport` load, then `UnloadAll`), and change it only when the
  source runs dry or the target is full. That costs one action, not one a year.
- Expert already moves some minerals. Hide Wraith's freighters from it, as with the thieves.

**Heist**

- **Fleet:** one Rogue with a Robber Baron, two Ultra-Stealth Cloaks and cargo pods, plus four Large
  Freighters with two Ultra-Stealth Cloaks each. It holds over 5,000 kT at 98% cloak. Six fleets.
- **Do not save money on cloaks.** Transport Cloaks reach only 93%, so a 500 ly scanner sees the fleet at
  35 ly instead of 10. Ultra-Stealth needs no tech beyond the Robber Baron's and costs about 44 more
  resources a freighter.
- **No guns anywhere in it,** or bases open fire.
- **Target:** the most Ironium and Germanium per year of travel, on a world with no armed ship seen in orbit.
  Never send two fleets to one world. After a loss, avoid that world for 25 years.
- **Route:** `StealCargo`, then `UnloadAll` at a busy world, with `repeat_orders` on. Re-aim only when the
  target is empty or guarded.
- **Before an attack:** rob a world the year troops land, so it cannot rebuild.

**Details that are easy to get wrong**

- **Repeated designs.** Expert proposes its own version of a design again every year, because it never
  sees it built. Skip a new design when its cloaked form matches one we already have.
- **Mixed fleets.** Fleet cloak is averaged by mass, so old uncloaked ships expose the rest.
- **Shroud slots, in order:** empty slots, then scanners, then jammers and other electronics. Never
  replace weapons, engines, shields, armour or computers.
- **Unknown bases.** The view only says that a base exists. Treat low-population bases as forts. If the
  raider dies or the base survives, avoid that world for 25 years.
- **Expert must not see raiders,** as with Magpie's `without_thieves`, or it will scrap or merge them.
- **Pacing comes last.** Every order goes through `rhythm::pace` once.

## Steps

Do them in order, one commit each. Compare every step with the previous one on the same maps.

1. **Lab support.** Add the crate and register it in `lab` and `check.sh`. Add `duel --against <bot>`,
   which plays a second bot on the same maps and prints `GAIN`. Add `--eyes` for the share of warships
   seen. *Done when:* Wraith with nothing switched on gains exactly 0.0 over Magpie.
2. **Haul.** *Done when:* it gains against both Verdant and Gatecrasher. If it does, offer it to the other
   bots and the house AI, since nothing in it is special to `Ss`.
3. **Raider.** *Done when:* it gains against Verdant, and Magpie still plays exactly as before.
4. **Shroud at 600 points.** Try 450 and 840 as well. Check the drop against Gatecrasher (23 to 14 in the
   prototype), and leave cloaks off if step 3 alone does better across the panel.
5. **Eyes.** Try two or three scouts by year 20 that stay near enemy space. *Done when:* most games know an
   enemy world by year 35, and the score does not drop.
6. **Heist.** Log kT stolen a year, thieves lost and trips finished. Aim for 1,000 kT a year first, then
   3,000. Build more fleets only while each one still adds to the haul. *Done when:* it gains on top of Haul.
7. **Ambush.** The hardest step. It matters most against `Ar`, which has no surface colonies to invade.
   - Wait outside detection range but within one year's flight of the target.
   - Strike only if the forecast wins with under 30% losses.
   - Leave the next year unless another good target is in reach.
   - Keep enough warships at home. Do not take ships until there is a target.
8. **Finish.** Run `check.sh`, the held-out seeds and a full league. Update `RESULTS.md` and `README.md`.

**Try later, if time allows:** a gun Rogue with four sweepers and four minelayers, an old favourite of `Ss`
players. It clears enemy fields and leaves its own behind enemy lines.

## Measuring

- **Panel:** Verdant, Gatecrasher, Tripwire, `expert:ar` and the Platinum suite.
- **Use 24 pairs or more to decide.** At 8 to 12 pairs the error is about 10 to 16 points, which
  misled the prototype more than once. Read the margin too, as it is less noisy.
- **Keep a step only if** its gain across the panel is at least twice its error. After two failed tries,
  drop it and move on.
- **Use `--final` seeds only in step 8.**

Wraith is accepted when, on held-out seeds:

| Check | Bar | Result |
| :--- | :--- | :--- |
| Stronger than Magpie | At least 10 points better against both Verdant and Gatecrasher, 48 pairs each | Yes: +69 and +45 |
| No worse elsewhere | Platinum score not below Magpie's by more than the error | Yes: 96 to 84 |
| Not one-sided | Wins at least 25% against every other bot | Yes: 69 or more |
| Human pace | Stays within the `rhythm` allowance | Yes |
| Safe | No faults, and peak fuel under 50% | Yes: 30% |

## Risks

- **The first table is from the old rules.** Cloaks, detection and stealing now follow the original game more
  closely. Measure Magpie again before step 2.
- **Freight costs actions.** Haul, Heist and Expert share one `rhythm` allowance. If orders get dropped, use
  fewer, larger fleets.
- **The house AI is changing.** `claude/house-ladder` rebuilds Expert, which Wraith builds on, and moves
  `rhythm`. Build on `main`, then merge and rerun step 8 once that lands. More forts in the house AI would
  hurt Magpie and suit Wraith's raiders.
- **Armed bases kill raiders.** If losses are high, lower the population limit first.
- **Gatecrasher may stay out of reach.** It wins on economy, by the 10x rule, which is what Haul and
  Heist attack. If they do not help, accept Wraith on the other checks and say so in the results.

## Left out

- **Cloaked bases.** They only hide that a base exists, not the planet.
- **Stealth Bombers.** Troops take the colony instead of ruining it. Revisit if well-defended worlds hold
  out.
