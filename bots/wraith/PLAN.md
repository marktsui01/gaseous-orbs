# Wraith: plan for a Super-Stealth bot

Status: planned, not built. The numbers come from a throwaway prototype, on tuning seeds.

**Idea:** the enemy never sees it coming. Cloaked ships that carry both guns and troops break a colony's
base and take the colony in the same year. Later, a cloaked main fleet strikes only where the real combat
code says it wins, then disappears.

Wraith plays `Ss`, like Magpie, and starts from Magpie's code. Magpie is the bot to beat.

## What the rules allow

- **Cloaks are nearly free for `Ss`.** Every ship starts at 300 cloak points (75%). Points are added per
  design and are not divided by hull mass, so one part does as much for a battleship as for a scout.
  This matches the original Stars!.
- **Do not put Transport Cloaks on armed ships.** Our engine allows it, but in the original game they work
  only on unarmed ships, so this may be fixed. Use Stealth, Super-Stealth and Ultra-Stealth Cloaks.
- **Only `Is` can counter it.** Tachyon Detectors need that race.
- **House AIs react only to fleets they can see.** That covers scrambles, emergency designs and alarms.
- **Orbit is not hidden.** An enemy planet always sees fleets orbiting it. Stealth buys a surprise
  arrival, not a safe stay.
- **Combat comes before invasion in the same year.** A ship that breaks a base can land troops at once,
  if no armed enemy ship is left in orbit.
- **A Rogue can do both jobs.** It holds 500 kT, and its General slots take beam weapons.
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
| **Eyes** | Early scouts that find enemy colonies and keep watching them. |
| **Ambush** | Sends the main fleet from out of sight, only into fights it wins. |

**Code layout**

- `bots/wraith/src/`: `lib.rs` (`plan`), `shroud.rs`, `eyes.rs`, `ambush.rs`.
- Magpie's `raid` and `thief` become public and take a `Style`. Magpie's own style must keep today's
  behaviour exactly, so there is one copy of the raiding code.
- `warcaster/src/forecast.rs` moves to `bot_kit::forecast` when Ambush needs it.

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
2. **Raider.** *Done when:* it gains against Verdant, and Magpie still plays exactly as before.
3. **Shroud at 600 points.** Try 450 and 840 as well. Check the drop against Gatecrasher (23 to 14 in the
   prototype), and leave cloaks off if step 2 alone does better across the panel.
4. **Eyes.** Try two or three scouts by year 20 that stay near enemy space. *Done when:* most games know an
   enemy world by year 35, and the score does not drop.
5. **Ambush.** The hardest step, and the main hope against Gatecrasher and `Ar`, which has no surface
   colonies to invade.
   - Wait outside detection range but within one year's flight of the target.
   - Strike only if the forecast wins with under 30% losses.
   - Leave the next year unless another good target is in reach.
   - Keep enough warships at home. Do not take ships until there is a target.
6. **Finish.** Run `check.sh`, the held-out seeds and a full league. Update `RESULTS.md` and `README.md`.

## Measuring

- **Panel:** Verdant, Gatecrasher, Tripwire, `expert:ar` and the Platinum suite.
- **Use 24 pairs or more to decide.** At 8 to 12 pairs the error is about 10 to 16 points, which
  misled the prototype more than once. Read the margin too, as it is less noisy.
- **Keep a step only if** its gain across the panel is at least twice its error. After two failed tries,
  drop it and move on.
- **Use `--final` seeds only in step 6.**

Wraith is accepted when, on held-out seeds:

| Check | Bar |
| :--- | :--- |
| Stronger than Magpie | At least 10 points better against both Verdant and Gatecrasher, 48 pairs each |
| No worse elsewhere | Platinum score not below Magpie's by more than the error |
| Not one-sided | Wins at least 25% against every other bot |
| Human pace | Stays within the `rhythm` allowance |
| Safe | No faults, and peak fuel under 50% |

## Risks

- **Cloak rules may change.** Fixes to Transport Cloaks, Tachyon Detectors, fleet scanners or minefield
  detection would move every score here. Settle them before step 2, then measure Magpie again.
- **The house AI is changing.** `claude/house-ladder` rebuilds Expert, which Wraith builds on, and moves
  `rhythm`. Build on `main`, then merge and rerun step 6 once that lands. More forts in the house AI would
  hurt Magpie and suit Wraith's raiders.
- **Armed bases kill raiders.** If losses are high, lower the population limit first.
- **Gatecrasher may stay out of reach.** It wins on economy, by the 10x rule. If Ambush does not help,
  accept Wraith on the other checks and say so in the results.

## Left out

- **Stealing minerals.** `RESULTS.md` found both sides have minerals to spare.
- **Cloaked bases.** They only hide that a base exists, not the planet.
- **Stealth Bombers.** Troops take the colony instead of ruining it. Revisit if well-defended worlds hold
  out.
