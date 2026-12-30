# PORT-FINDINGS

Pattern-level lessons learned from porting Jill of the Jungle to Rust.
Every reviewer-flagged issue that points at a recurring pattern, an
engine invariant, a data-file quirk, or a Java-reference bug lands here
together with its resolution, so the same mistake is not made twice.

This file is **not** a changelog and **not** a per-function todo list.
Entries are about *patterns* (or about the use of a specific function /
trait method that is easy to misuse). If a finding only applies to one
local fix and teaches nothing reusable, do not add it.

## How to use this file

- **Before starting non-trivial gameplay, parser, or engine work**, skim
  the relevant section so any prior finding shapes the new code from the
  start.
- **After a PR review**, fold every reviewer-flagged finding into the
  matching section (or create a new one) with: symptom, root cause,
  resolution, applies-to, reference (PR / commit / file).
- **When a Java reference behaviour turns out to be a bug** (flipped
  coordinates, off-by-one, accidental mutation), record it here so the
  Rust port does not faithfully reproduce it.

Findings are grouped by area, not chronology, and link back to the
`docs/port/*.md` sub-plans where the topic is already covered.

---

## Gameplay engine

### Enemy patrol must skip gap-detection during airborne phases

- **Symptom**: `FrogEntity` jumps straight up instead of arcing forward. Any
  enemy with a jumping mechanic reverses horizontal direction on every airborne
  tick if it applies `floor_under_next` unconditionally.
- **Root cause**: `floor_under_next` probes for a solid cell immediately below
  the entity's *next* horizontal position. When the entity is airborne its feet
  are not adjacent to any floor cell, so `floor_under_next` always returns
  `false`, triggering direction reversal every tick. The result is zero net
  horizontal displacement and a purely vertical arc.
- **Resolution**: gate the gap-detection probe on the grounded state. When
  `y_speed == 0` (grounded), apply the full `blocked_ahead && floor_under_next`
  check. When `y_speed != 0` (airborne), use only `blocked_ahead` for wall
  bouncing. The Java `FrogManager` implicitly encodes this structure by entering
  a separate `stateOnJump` code path that calls only `moveObjectRight` /
  `moveObjectLeft` with no gap check.
- **Applies to**: any `ObjectEntity` that patrols on the floor and has a jump
  or gravity mechanic. Floor-aware probes are only valid when the entity is
  grounded.
- **Reference**: discovered during episode-1 playthrough verification; fixed
  after PR #95.

### Hazard kills must arm `player.on_kill`, not dispatch `DieRestartLevel`

- **Symptom**: a hazard touch starts the level-transition message-box
  overlay on the touch frame and hides the player's die animation.
- **Root cause**: `PlayerEntity::tick_die` already dispatches
  `MessageType::DieRestartLevel` after `STATECOUNT_MAX_TO_RESTART_GAME`
  ticks once the player enters its `Die` sub-state. Any handler that
  sends `DieRestartLevel` directly (in addition to, or instead of,
  arming the player) duplicates the message and triggers the transition
  before the animation runs.
- **Resolution**: hazard touch handlers must only call
  `player.on_kill(damage, DeathKind::...)`. The player drives the
  restart timing; do not send `DieRestartLevel` from a hazard.
- **Applies to**: every `BackgroundEntity::on_player_touch` and every
  `ObjectEntity::on_touch` that represents a lethal hazard. Also applies
  to enemies and projectiles when they kill the player.
- **Reference**: PR #90 review comments
  [r3292585152](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585152),
  [r3292585161](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585161),
  [r3292585165](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585165),
  [r3292585167](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585167);
  fix in commit `e2753c1`.

### Object hazards reach the player via `take_player_kill`, not via the message bus

- **Symptom**: an `ObjectEntity` hazard wants to kill the player but
  `on_touch(&mut self, state, dispatcher)` does not expose a player
  reference. Sending `DieRestartLevel` from `on_touch` (the obvious
  workaround) hits the bug recorded above.
- **Root cause**: the touch dispatch loop in
  `LevelScreen::dispatch_player_touches` calls `obj.on_touch(...)` with
  no `&mut dyn ObjectEntity` for the player; only `BackgroundEntity` has
  the symmetric `on_player_touch(&mut dyn ObjectEntity, ...)` signature.
- **Resolution**: hazards stash a pending `DeathKind` in an internal
  field during `on_touch` and override
  `ObjectEntity::take_player_kill() -> Option<DeathKind>` (default
  `None`) to drain it. `LevelScreen::dispatch_player_touches` collects
  the first pending kill across the touch pass and applies
  `player.on_kill(1, kind)` once, after which the player's `Die`
  sub-state drives the restart per the finding above.
- **Applies to**: every `ObjectEntity` implementation that kills or
  damages the player on contact (hazards, enemies, hostile
  projectiles).
- **Reference**: PR #90 review comments
  [r3292585170](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585170),
  [r3292585178](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585178),
  [r3292585185](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585185),
  [r3292585189](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585189);
  fix in commit `e2753c1`.

### Enemy hit must deduct health, not kill the player outright

- **Symptom**: touching any enemy immediately kills the player and restarts
  the level, regardless of remaining health. The health bar never decrements.
- **Root cause**: `dispatch_player_touches` called `player.on_kill(1, kind)`
  directly. `PlayerEntity::on_kill` ignores the `_damage: i32` argument and
  immediately arms the `Die` sub-state. No health deduction occurred anywhere
  in the path.
- **Resolution**: `dispatch_player_touches` now takes `&mut RuntimeState`.
  On a pending kill it decrements `state.health` by 1 and calls
  `player.on_kill(1, kind)` only when `state.health` reaches zero. This
  mirrors Java's `AbstractHitPlayerObjectEntity.hitPlayer()` flow:
  `INVENTORY_LIFE(-1)` reduces the health bar, then `isPlayerDead()` is
  checked before `killPlayer()` is invoked.
- **Applies to**: any future code path that wants to damage the player. Never
  call `player.on_kill` directly from a touch handler; always route through
  `state.health` first.
- **Reference**: bug found during episode-1 playthrough verification; fixed
  after PR #95.

### Counters that gate damage must stop at zero

- **Symptom**: no enemy could hurt Jill any more, while every unit test passed.
- **Root cause**: `invincibility_ticks` was decremented without a lower limit,
  and hits count only when it `== 0`. After the first tick it was -1 for good.
- **Resolution**: the counter stops at zero.
- **Applies to**: every countdown compared with `==`. Test it after some ticks,
  not only on a fresh state (`enemies_hurt_after_the_first_tick`).

### A tile that does not exist draws nothing and says nothing

- **Symptom**: bees were invisible but still hurt; hives showed Jill's sprite.
- **Root cause**: guessed tile numbers. The renderer skips missing tiles.
- **Resolution**: tileset and tile come from `object_conf.json`, and
  `every_object_sprite_exists_in_the_tileset` checks every authored object.
- **Applies to**: every new sprite constant.

### `CreateObject` needs a payload, and `spawn_objects` must know the type

- **Symptom**: the coloured balls of Jill's death never appeared. Other unknown
  types became knives.
- **Root cause**: messages without a payload are dropped, and the spawn code
  treated every unknown type as a knife.
- **Resolution**: each spawnable type has its own arm; unknown ones are reported.

### A thrown knife must survive walls, map edges and leaving the screen

- **Symptom**: a knife thrown at a wall or near the map edge was lost for good.
- **Root cause**: `BulletEntity` removed itself on the first wall contact, map
  edge or landing, and it stood still off-screen because `always_active()` was
  `false`.
- **Resolution**: walls and edges only stop it; the tick count alone moves it
  from launch to return to fall. On the floor it waits as a pickup. A throw takes
  the knife out of the inventory, a catch puts it back.
- **Applies to**: every projectile whose life depends on a tick counter.

### Enemies that burst on contact must remove themselves

- **Finding**: Java enemies based on `AbstractFireHitPlayerObject` call
  `killMe()` after hurting the player. Without it, one contact hits again and
  again. The 30 ticks of immunity cover the other enemies.

### Draw order is the reverse of the object list

- **Finding**: Java draws objects from last to first. Jill is first in the file,
  so she ends up in front. Update order stays first to last.

### Hint numbers count only the texts that are not empty

- **Finding**: an apple with `state != 0` opens text `(state - 2) & 15`. The
  number is the position among the non-empty VCL texts, not the table slot.

### One Java class moves twice per tick

- **Finding**: `PlayerManager` moves a player dying on spikes in `msgUpdate` and
  again in `msgDraw`. The port does both steps in `tick_die`. Look for state
  changes in `msgDraw` before porting an animation.

### Pickups are smaller than a tile

- **Symptom**: apples (12x12), knives (10x10) and red keys (16x8) were picked up
  from up to eight pixels too far away.
- **Root cause**: `width.max(BLOCK_SIZE)` was meant as a fallback for records
  without a size, but also grew every small object.
- **Resolution**: these three use the size in the file. Use `max` only for types
  that really have records of size zero (type 26).

### Deliberate differences from the Java reference

- A blade pauses for one tick when it breaks a wall.
- Each torch runs its own clock.
- The text box scrolls to the very last line and also closes with jump or throw.
- Any key leaves the noisemaker screen (Java: only Escape).
- A death or explosion always throws eight balls on fixed paths (Java: a
  configured number on random ones).
- The panel names the weapon that a throw would use now (Java: the item picked
  up last).
- F1 opens the instructions. Java only promises it ("Press F1 for help").
- `G` toggles the port's god mode on every press and, as in Java, gives a gem on
  every third one.
- An empty name in the high-score table is stored as "JILL" (Java: not at all).
- A locked door names its key on every try (Java: once per door type).
- Each hit gives 30 ticks of immunity, and falling out of the map restarts the
  level.

### Inventory and health must be restored from a level-entry snapshot on restart

- **Symptom**: items picked up during a failed run persist across death and
  respawn. After one death the player already has all items from the failed
  attempt; after two deaths duplicates accumulate without limit.
- **Root cause**: `GameOrchestrator::apply_transition(RestartLevel)` recreated
  the `LevelScreen` from the cached JN bytes but never touched `self.state`.
  `RuntimeState` is orthogonal to the level data; pickups are appended to
  `state.inventory` via `StatusUpdate::Item` messages and those changes survive
  any number of level reloads.
- **Resolution**: the orchestrator now stores a `level_entry_state:
  Option<RuntimeState>` snapshot the moment a `Level` transition succeeds
  (i.e. when the player first enters the level). On `RestartLevel` it restores
  `state.health`, `state.inventory`, and `state.score` to the snapshot values.
  Restarts are unlimited, as in Java and the game's own help text; the port once
  had a hidden limit of three. The score is restored because the Java
  reference does so (`loadRestartLevel`); earlier versions of the port kept it.
- **Applies to**: any future state that should reset on death but not on level
  exit (e.g. a rage-meter, a per-level power-up). Anything that should be
  preserved beyond a death belongs in `RuntimeState`; anything that should
  reset belongs in the snapshot-restore path.
- **Reference**: bug found during episode-1 playthrough verification; fixed
  after PR #95.

### Saving a game erased water, lava, spikes, and trees

- **Symptom**: after a restore, hazard and one-way-floor cells were open air
  (182 cells in `1.JN1`); the world map also lost them on every level visit.
- **Root cause**: `BackgroundEntity::dma_map_code` defaults to `None`, which the
  snapshot writes as code 0, and only `StdBackgroundEntity` overrode it.
- **Resolution**: every background entity returns its map code.
- **Applies to**: any new `BackgroundEntity`; the test
  `snapshot_keeps_every_background_cell` covers all original levels.

### Checkpoint numbers are not file names

- **Finding**: a checkpoint's `counter` is the level number, and its JN string
  names the file. One file can hold several levels (`3.jn1` holds 3 and 20), so
  the player must be placed at the checkpoint of the entered level.
- **Resolution**: `CheckPointEntity` reads the string, and
  `place_player_at_checkpoint` moves the player on level entry.
- **Deviation**: the Java reference deletes a switch once it moved a wall. The
  port keeps the switch, so walls can be moved back (see "Java reference bugs"). In-level save-point
  checkpoints (`state == 1`) only mark a start in the port.

---

## Renderer

_No findings yet._

---

## Player physics

### `FLAG_NOT_STAIR` is an opt-out bit - most tiles are stairs by default

- **Symptom**: player on MAP.JN1 is in suspended animation - can run, climb,
  and jump in place but never falls. Decorative shade tiles (BLSHADE1-8, map
  codes 65-72) block all movement despite being marked passthrough.
- **Root cause**: DMA `FLAG_NOT_STAIR = 0x02` is an opt-out flag. Tiles that
  do not set this bit are stairs by default. BLSHADE tiles have `flags=0x0201`
  (`FLAG_PLAYER_THRU | FLAG_STAIR_DEFAULT`), so `is_stair()` returns `true`
  for them. All three collision probes (`has_floor_below`, `collides_vertical`,
  `collides_horizontal`) had `|| cell.is_stair()` which made passthrough stair
  tiles solid, overriding the passthrough flag.
- **Resolution**: remove `|| cell.is_stair()` from all collision probes.
  `cell.blocks_vertical(dy)` already encodes the correct semantics (passthrough
  overrides stair); `is_stair()` must never be used standalone as a collision
  predicate.
- **Applies to**: every collision probe that tests `is_stair()` directly.
  Use `blocks_vertical(dy)` / `is_passthrough()` instead.
- **Reference**: map physics fix, commit after PR #95.

### Vertical movement must snap to floor, not all-or-nothing

- **Symptom**: run-fall-run-fall oscillation. When falling at speed > one
  tile per tick, `try_move_vertical` rejects the whole step on collision and
  leaves the player 1-15 px above the floor. `has_floor_below` probes at the
  current feet position (not at the actual floor), so it returns `false`,
  transitioning to Jumping. Sub-state resets to 0, gravity builds again, the
  same collision fires, repeat.
- **Root cause**: all-or-nothing vertical movement cannot land when the step
  overshoots the floor. Java's `moveObjectDown` (in `UtilityObjectEntity`)
  scans rows from current feet to destination feet and snaps
  `y = blocking_row * BLOCK_SIZE - height` on the first solid row.
- **Resolution**: `try_move_vertical` now uses a row-scan-and-snap approach
  for downward motion (`dy > 0`). Upward motion (`dy < 0`) retains the
  all-or-nothing check (matching Java `moveObjectUp` semantics where the snap
  is to ceiling bottom, which is rarely reached).
- **Applies to**: any physics step that moves an entity downward by more than
  one pixel per tick. The same pattern is needed for enemy entities that use
  gravity.
- **Reference**: run-fall oscillation fix, commit after PR #95.

---

## Data files (DMA, SHA, JN, MAC, CFG, VCL, CMF)

See [`docs/port/00-format-reference.md`](docs/port/00-format-reference.md)
and the `jill-data-formats` skill for the canonical byte-layout
reference; record only deviations / reviewer-flagged surprises here.

### SHA tileset indices in `object_conf.json` are header-table indices, not sequential counts

- **Symptom**: enemy entities render the wrong sprite. Examples before the fix:
  a gator looked like a giant ant, a firebird enemy looked like a blue flag, a
  snake rendered as a different enemy. All shared the same root cause: their
  `TILESET_INDEX` constant was derived from a sequential SHA dump rather than
  from the header table.
- **Root cause**: the SHA file starts with a 128-entry header table (128 x u32
  offsets + 128 x u16 sizes = 768 bytes). Entry 0 is conventionally invalid;
  valid tilesets begin at index 1. A one-off dump script that enumerated only
  valid entries and numbered them 0, 1, 2, ... produced `seq k = header index
  k+1`. Any entity constant derived from that script is off by at least one
  position. `object_conf.json` always stores the true header entry index (e.g.
  `"tileSet": 39` reads from `offsets[39]`).
- **Resolution**: treat `object_conf.json` `"tileSet"` values as the ground
  truth header index; do not derive them from sequential SHA dumps. The
  `openjill-data` SHA parser is correct (it uses the header table); the bug was
  in a one-off inspection script. Confirmed corrections for all episode-1
  entities: FirebirdEnemy 5->11, Gator 10->39, GiantAnt 6->10, Crab 9->38,
  Ghost 12->50, Skull 11->47, Bees 8->37, Snake 7->15, Eyes 13->62.
- **Applies to**: every entity that hard-codes a `TILESET_INDEX` constant. When
  porting a new entity, always cross-check the constant against
  `object_conf.json` (not a sequential SHA dump).
- **Reference**: discovered during episode-1 playthrough verification; fixed
  after PR #95.

---

## Java reference bugs

Use this section for behaviours in the Java OpenJill reference that
turn out to be bugs (flipped coordinates, off-by-one, accidental
mutation, etc.) so the Rust port does not faithfully reproduce them.

### Spikes and ceilings delete whatever triggered anything

- **Java**: `FallingSpikeManager` removes the sender of *every* trigger message,
  even when the trigger number is not its own. In a level with a spike, any
  switch disappears after its first use.
- **Port**: `FallingSpikeEntity` and `CollapsingCeilingEntity` react only to
  their own number, and never remove the sender.

### Gems double on the way back to the map

- **Java**: `loadMapFromLevel` adds the gems of the map file to the carried ones.
- **Port**: `GameOrchestrator::begin_level` counts them once.

---

## Tooling and CI

_No findings yet._

---

## Reverse-engineered constants

### Tag DOS-EXE-derived constants with `REVERSE-ENGINEERED` for future externalisation

- **Symptom**: gameplay constants (tile-to-entity assignments, jump speeds,
  gravity, point rewards, layout positions) were inlined into Rust source
  with brief origin comments. Some originated from the Java reference's
  `object_conf.json` / `status_bar_vga.json` / `jill_const.properties`,
  some from direct DOS EXE reverse-engineering, and some were Rust-port
  hand-tuned. Distinguishing them later (to swap to a runtime engine
  config file) required re-reading each call site.
- **Root cause**: no uniform marker separating values that *cannot* be
  derived from the loaded game files (SHA / JN / DMA / VCL / CFG) from
  values that *are* in the game files. Tile dimensions and tile counts
  are SHA-derivable at runtime via `AssetCache::tile_dims` /
  `AssetCache::tile_count`; behavior parameters (gravity, jump period,
  point rewards) are not in any data file and originate from the DOS EXE
  via the Java reference's JSON resources or hand-tuning.
- **Resolution**: every DOS-EXE-derived constant carries a doc comment
  beginning with `REVERSE-ENGINEERED:` plus the upstream reference
  (`object_conf.json` field, Java class, or "DOS EXE / hand-tuned").
  Animation-subset constants (`NUMBER_TILE_SET`, `FRAME_COUNT`) are
  bounds-checked at construction by
  `AssetCache::assert_tile_subset(tileset_index, frame_count, label)`
  which skips when the SHA tileset is absent (synthetic test fixtures).
  Future work: surface these constants through a single engine config
  file loaded at startup so episode 2/3 or modder forks can override
  them without recompiling.
- **Applies to**: per-entity `TILESET_INDEX`, `TILE_BASE`,
  `NUMBER_TILE_SET`, `FRAME_COUNT`, behavior tunables (jump period,
  fall speed, score values), and screen-layout offsets that are not
  derivable from the loaded game files.
- **Reference**: `AGENTS.md` "Reverse-engineered constants" section;
  search the codebase for `REVERSE-ENGINEERED:` to enumerate all
  current entries.

---

## Open issues (unresolved - observed during playthrough)

These are observed deviations from original game behaviour that have not
yet been investigated or fixed. Move each entry to the appropriate
resolved section once root cause and resolution are known.

_None at the moment._ What the port leaves out on purpose or for now is listed
under "Known limitations" in `README.md`.
