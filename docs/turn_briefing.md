# Turn Briefing: One Decision at a Time (TODO)

**Status:** *Planned.* This is a design note for later. Only the new-colony template (§10) is in the game.

The turn briefing replaces "hunt through the panels for what needs doing" with one button that hands
you the next open decision, in plain words, with a suggested answer. When nothing is left, the same
button ends the turn, and can skip ahead through quiet years.

It came out of the phone UX review, where a tappable mock-up of it was the favourite of four
proposals. The other phone work (a readable map, large tap targets, the opened world or fleet first)
is separate and does not depend on it.

## 1. Why this is its own project

The rest of the phone work changes how the game *looks*. This changes how it *plays*:

- **It makes choices for the player.** A suggested answer is advice, and most people take the default.
  Whoever writes the suggestions is partly playing the game.
- **It changes the pace.** Skip ahead turns 10 clicks and 10 looks at the map into one tap.
- **It steers attention.** What the briefing does not mention will be overlooked. A late-game loss to
  something it stayed silent about feels like the game's fault.
- **It meets a core pillar.** *Tactile Economy First, Automation Earned at Scale* (DESIGN.md §1): early
  Germanium shortages are meant to be felt, not smoothed away by an assistant.

So it needs its own decisions (§9), its own playtest, and an off switch.

## 2. What the player sees

### The button
One button at the thumb, where End Turn is now. Its label is always the next useful thing:

| State | Label | A tap |
| --- | --- | --- |
| Open decisions | `5 to do` | Opens the most urgent card |
| Nothing left | `End turn` | Ends the turn |
| Solo, nothing left | `End turn` + smaller `Skip ahead` | See §5 |
| Multiplayer, nothing left | `Submit turn` / `Submitted ✓` | As today |
| Viewing a past year | `Fork turn` | As today; no briefing |

The turn can **always** be ended with decisions open, by a visible "End turn anyway" on the card. The
briefing advises; it never blocks.

### A card
One problem, about four short lines, buttons at least 52px tall. The map pans to the subject behind it.

> **Fuel · 5 to do**
> **Medium Freighter will run out of fuel**
> It is going to Pi Columbae, 8 years away. It has fuel for 5 of them, then crawls at warp 1.
>
> `[ Slow down to warp 4 ]` arrives in 12 years *(suggested)*
> `[ Refuel at Maia first ]` arrives in 10 years
> `[ Show me the fleet ]`
> `Leave it`  ·  `Later`

Rules for a card:

1. **Say what happens, not which rule fired.** "Will run out of fuel", not "runsDry on leg #2".
2. **Give each answer its price** (years, minerals, people), so choosing is informed.
3. **One suggestion at most**, marked by a label as well as by colour. If the options are close, or the
   answer depends on strategy, suggest nothing.
4. **There is always a way to the full panel** and a way to do nothing.
5. **An answer writes ordinary staged orders**, the same ones the panels write. It can be seen and
   changed there. A toast offers `Undo` until the next card or turn.

`Leave it` dismisses the card for as long as the situation stays the same. `Later` moves it to the end
of this turn's list.

### What happened last year
After a turn, the first card is the news: up to five lines, most important first, each tappable.
Everything else stays in the turn log. Nothing important means no news card.

## 3. The cards

Most of the detection exists. `computePreTurnAlerts()` in `web/src/api.js` already finds these cases
and feeds the warnings badge; it knows the problem but has no answers.

| Case | Exists today | Possible answers | Suggest |
| --- | --- | --- | --- |
| Route runs out of fuel | yes | Slow down; refuel on the way; carry on | Fastest option that arrives |
| Repeating route runs dry on lap 2 | yes | Slow down; add a refuel stop; stop repeating | Slow down |
| Stargate jump will fail or destroy ships | yes | Fly instead; pick another gate | Fly instead |
| Stargate overload or lost cargo | yes | Fly instead; jump anyway | None |
| Radiating engine kills colonists aboard | yes | Unload here; carry on | Unload, if on one of your worlds |
| Ship queued with no starbase | yes | Build a starbase first; remove the ship | None |
| Packet with no driver or destination | yes | Choose a destination; remove it | None |
| Packet too fast for the receiver | yes | Lower its speed to the safe limit | Lower it |
| World is full | yes | Move people to a named world; carry on | Move, if a freighter is free |
| Colony ship is waiting | yes | The best 2–3 reachable worlds | The best one (§4) |
| World is building nothing | yes | Factories, mines, defences, or research | See §4; research is a real choice |
| Fleet has no orders | yes, one summary | By role: explore, haul, guard, stay | See §4 |
| Battle to watch | yes | Watch; skip | None: news, not a decision |
| Enemy fleet heading for your world | **no** | Send defenders; build defences | None |
| Research field finished | **no** | Next field | None |
| New part or hull makes a design outdated | **no** | Open the designer | None |
| World just invaded or starbase lost | log only | Show it | None: news |

**Order:** things that will be lost this turn, then things that are blocked, then idle things. Within a
level, larger first (population, ship value).

**Grouping:** late games have hundreds of worlds. Five or more of the same kind become one card: "12
worlds are building nothing", answered with *the same for all*, *one by one*, or *leave them*. Target:
**never more than about 10 cards a turn**.

**No nagging:** an answer lasts. Setting a world to research, or a fleet to guard, is an order, so it is
no longer idle. A dismissed card returns only if the facts change.

## 4. Suggested answers

A wrong suggestion is worse than none. Principles:

- **Only what the player can see.** Suggestions use the fog-of-war view the browser already has. They
  must never hint at something hidden, not even by staying silent.
- **Explain in one line**: "89% habitable, 4 years away".
- **Not the AI's plan.** `sim_ai` plays to win and knows strategies the player may not want. The
  briefing offers housekeeping, not strategy. It does not say where to attack.
- **Deterministic**: the same position gives the same suggestion.

First versions, kept simple on purpose:

- **Colony ship:** score = habitability after terraforming, minus travel time; skip worlds that are
  taken, already targeted by another of your ships, or out of fuel range. Offer the top three.
- **Building nothing:** factories until the population can no longer run more, then mines, then
  defences on worlds near an enemy. If Germanium is what is short, say so and suggest nothing: this is
  the shortage the pillar wants the player to solve.
- **Idle fleet:** scouts to the nearest unexplored star no other scout is going to; freighters to the
  largest surplus; warships get no suggestion.
- **Out of fuel:** try each lower warp in `simulateFleetRouteFuel()` and take the fastest that arrives;
  compare with a stop at each own starbase near the route.

**Where the code goes:** a new `web/src/briefing.js` with pure functions (`gameState` in, cards out),
like `map_touch.js`, so it can be unit-tested without a browser. No rule changes in `sim_core`.

## 5. Skip ahead

Ends turns repeatedly until something needs the player. **Solo games only.**

- Offered only when no cards are open.
- Plays up to 10 years, one normal `POST /api/games/:id/turn` at a time. Every year is a normal entry in
  the turn history, so nothing is lost: the player can go back to any of them and branch.
- A `Stop` button stays on screen, and the year counts up.
- It ends with one news card covering all the years.

**It stops after any year in which:**

- a new danger or warning card appears, or a world becomes idle;
- any battle, invasion, bombardment or packet strike involved the player;
- a fleet was lost, stalled, or hit a minefield;
- an enemy fleet not seen before appears in scanner range of an own world;
- a colony was founded or died, a starbase was finished, or a research level was reached;
- a wormhole or Mystery Trader event involved the player;
- the victory state changed.

Most of these arrive as typed `TurnEvent`s (`BattleSummary`, `OutOfFuel`, `Colonized`,
`PlanetFellToInvasion`, `ResearchComplete`…), so the rule is a list of event types, not text matching.
**Unknown event types stop the skip**, so an event added later is safe by default. New enemy sightings
have no event and need a comparison of two views.

**Too cautious is the right way to be wrong.** Stopping needlessly costs a tap; skipping over an
invasion costs the game.

## 6. Multiplayer

- Cards and suggestions work the same; everyone sees only their own view.
- No skip ahead: others are waiting, and the turn resolves only when all have submitted.
- Suggestions are an equal-access aid, but a host may not want them. Add a lobby option
  (*Suggestions: on / off*), shown to everyone before joining. Off still leaves the cards.
- Submitting early with cards open shows the count once ("3 left. Submit anyway?").

## 7. Settings

| Setting | Values | Default |
| --- | --- | --- |
| Turn briefing | Off / Cards only / Cards with suggestions | Phone: cards only. Desktop: off |
| Skip ahead stops for | Everything in §5 / Only dangers | Everything |
| Kinds of card | On or off for each kind | All on |

*Cards only* is the suggested default because it helps on a small screen without playing for anyone.

## 8. Building it in steps

Each step is useful alone, and we can stop after any of them.

1. **Cards without suggestions.** `briefing.js` turns today's alerts into plain-word cards; the button
   shows the count; `Leave it`, `Later`, `Show me`. No automation. *Playtest here before going on.*
2. **News card** from the turn log.
3. **Answers for mechanical problems**: fuel, stargates, packet speed. There is a right answer.
4. **Skip ahead**, solo only.
5. **Suggestions that involve judgement**: colony targets, build queues, idle fleets. Behind the setting.
6. **New detections**: approaching enemies, finished research, outdated designs.

**Tests:** unit tests per card (facts in, wording and orders out); a check that every answer's orders are
accepted by the server; a check that suggestions do not change when hidden information does; a skip that
stops for each event in §5; a year-2450 save that yields at most 10 cards; the 44px and overflow checks
of `ui_mobile_test.mjs`.

**Balance check before step 5:** let a scripted player that accepts every suggestion play the standard AI
levels. It should do about as well as a careful beginner. If it beats *Standard*, the suggestions are
playing the game, and should be cut back.

## 9. Open questions

1. **How much should it decide?** Is *cards only* already enough?
2. **Early game:** should suggestions stay off for the first 20–30 years, when each choice matters most and
   there are few? That would be "automation earned at scale", literally.
3. **Desktop:** the same button, or keep the warnings list there?
4. **Memory:** should "always do this" exist beyond the new-colony template (§10)?
5. **Skip length:** is 10 years right, or should it run until something happens?
6. **New players:** should the cards double as the tutorial?

## 10. What exists so far

**New-colony template** (`web/src/colony_template.js`). The player saves any build queue with *Use for new
colonies*. When colonies have nothing built or queued, a card on the map offers it: use for all, choose,
or not now. It is never applied unasked, and each colony is offered it once. It is kept in the browser
(`localStorage`), per account and game, so it does not follow the player to another device; the server and
the save format know nothing of it. A new game starts from the last template, without ship designs.

## 11. Idle fleets by role (proposed)

"Idle" means different things: an idle warship is waste, a parked freighter is fine, and a tanker beside
the fleet it serves is doing its job. `fleetShipType()` already tells them apart.

- **Warships and bombers:** always named one by one when idle.
- **Freighters:** a *Reserve* state, apart from *Guard*, that leaves the idle count and the idle markers.
- **Front line:** a list of the player's warships and tankers by place, with fuel, damage and enemies near.
