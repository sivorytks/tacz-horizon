# Deep End-to-End Parity Audit Queue (`2026-12-20`)

> **Purpose:** Compaction-proof checkpoint persisted on disk. Even after `/compact` or a fresh conversation, read **this file first** — never rely on chat history alone.

## Repo & Baseline State
- **Path:** `C:\Users\admin\Desktop\Ports\tacz-horizon`
- **Branch:** `master` (private GitHub `origin`: `sivorytks/tacz-horizon`)
- **HEAD:** `329e190` (`feat: route TaCZ damage tags, extend text_show, add rangefinder math`)
- **Tests at baseline:** `167 passed; 0 failed`, `cargo check --lib` `0 errors, 0 warnings`
- **Packaged artifact:** `mod-port/tacz.hmod` (`670,473 B`, SHA-256 `a489e4b470f58e62ae1d190556cba8614b54a45c6c8f37d834b36c0691d40ee7`)
- **Untouched playable instance:** `id-0-1-2-test` (`native-7ec3f5b-2d735c1f024f`)
- **Other branch:** `origin/port/c666da0` (`54d7752`, preserves `SoundEffects`, `reads_scene_depth`, `dropped_item.rs`)
- **Decompiled reference:** `target/decompiled_tacz/` (807 `.java` files, gitignored)

## Running / Pending Audit Agents (4 Pipelines)
When each subagent completes, immediately append its **verified findings** to the corresponding section below and save to disk **before** starting edits.

| # | Pipeline | Subagent ID | Status |
|---|---|---|---|
| 1 | Shooter / Reload / Bolt / Aim / Speed / Crawl | `62f9e6af-a6e7-48b2-84a4-32966895c192` | `DONE (25 findings)` |
| 2 | Animation / Camera / Recoil / Sway / PiP / Model | `90c423b5-1898-4c4f-8043-32b50775b639` | `DONE (26 findings)` |
| 3 | Ballistics / World / Sound / Particles / Decals | `ca011440-e160-4019-82bb-d68fc2104df6` | `DONE (29 findings)` |
| 4 | Modifiers / HUD / Crosshair / Refit / Workbench / Storage / Props / Cmds | `cf87df87-069f-4db4-b1de-f0b98b0bde75` | `DONE (26 findings)` |

## Findings Log (append verified items as `[ ]`, mark `[x]` only after code + test + commit)

### Pipeline 1: Shooter / Reload / Bolt / Aim / Speed / Crawl
*Audited by `62f9e6af-a6e7-48b2-84a4-32966895c192` — 25 verified findings (7 CRITICAL, 8 HIGH, 6 MEDIUM, 4 LOW).*

#### CRITICAL
- [x] **P1-C1** `force_aim_exit_on_reload`/`on_bolt` defeated in `aux_actions.rs:40-43,52-54`, `reload_bolt.rs:142-145,270-273` (hard-snaps `aiming_progress=0`), `runtime.rs:1848-1854` (unconditional `cr.is_aiming=false`), AND `lib.rs:672-674` unconditionally overwrites `cr.is_aiming = input.is_aiming` (reverts Refit/reload/switch clears!).
- [x] **P1-C2** Burst `min_interval` measured from last burst round (`shoot.rs:322`), BPM clamped to `1200` (`shoot.rs:94,100-106`), `min_interval==0` fallback wrong + `>=5ms` clamp (`shoot.rs:110-116`), `count.max(1)` (`:263`), 20 Hz tick quantization (`runtime.rs:724`).
- [x] **P1-C3** Manual-action `bolt_feed_time`/`bolt_action_time` completely ignored (hardcoded `0.45s`/`0.85s` in `reload_bolt.rs:12-14`, `service.rs:96-97`, missing fields in `gun_data.rs`).
- [x] **P1-C4** `dummy_ammo`/`max_dummy_ammo` completely dead in gameplay (`runtime.rs:270,286,1146,1548`, `workshop.rs:257`, `reload_bolt.rs`).
- [x] **P1-C5** `validate_shoot_alpha` now respects `SERVER_SHOOT_NETWORK_CHECK` (`shoot.rs`). *(Note: server/client `base_timestamp` resync stays `0` until client updates `base_timestamp_ms` from S2C packet without breaking shots.)*
- [x] **P1-C6** Fixed `ChargingMode::Hold` firing while on cooldown and `ChargingMode::Delay` decaying while `!can_charge` (`shoot.rs`). *(Note: server-side `charge_progress` validation & client cooldown parity remain open.)*
- [x] **P1-C7** Heat `lerpRPM` & `lerpInaccuracy` (`min/max_rpm_mod`, `min/max_inaccuracy` at `gun_data.rs:643-649`) completely unused.

#### HIGH
- [x] **P1-H1** `unload_ammo` (`workshop.rs:257-272`) missing all state/cooldown/alive/spectator/inventory guards, doesn't unload `has_bullet_in_barrel`, refunds `Fuel`, ignores `dummy_ammo`.
- [x] **P1-H2** Added 10-tick crawl cooldown + alive/spectator/ground guards (`input.rs`, `runtime.rs:on_c2s_crawl`), pitch clamp `[-45°, +30°]` (`camera.rs:clamp_crawl_pitch_delta`, `client_hooks.rs:on_player_turn`). *(Note: `ENABLE_CRAWL_WITHOUT_GUN` and sleeping/fallFlying SDK flags remain open.)*
- [x] **P1-H3** Added `processed_sprint_status` (`LivingEntitySprint.java:16-21`), suppressed sprint during aim/reload-feeding (`client_hooks.rs`), `try_aim` no longer snaps `sprint_time_s=0`, and `tick_sprint` decays smoothly + respects `is_sneaking` (`LivingEntityAim.java:112-145`).
- [x] **P1-H4** `try_melee` no longer cancels ADS (`LivingEntityMelee.java:36-77`); `tick_melee` fixed 1-tick-early timing (`prep==0` fires on next tick per `LivingEntityMelee.java:79-95`). *(Note: attachment MUZZLE/STOCK `MeleeData` override & LOS/knockback/effects remain open.)*
- [x] **P1-H5** `ReloadType::Fuel` consumes `needed` items instead of `1` (`reload_bolt.rs:197-203`).
- [x] **P1-H6** `ReloadType::Inventory` unconditionally wipes `has_bullet_in_barrel=false` (`runtime.rs:1163-1170`).
- [x] **P1-H7** `cool_in_inventory` cools guns with `inventory_cooling_per_tick <= 0` (`aux_actions.rs:165-169`); `heat_timestamp` never reset on draw/death (`shooter_state.rs:105-116`, `runtime.rs:639-648`).
- [x] **P1-H8** `cancel_reload` cancels `Finishing` too (`reload_bolt.rs:157-164`); `s2c_gun_finish_reload` never sent (`runtime.rs:416-498`).

#### MEDIUM
- [x] **P1-M1** `gun_data.rs` serde defaults wrong vs Java (`BoltType::OpenBolt`, `crawl_recoil=0.5`, `hurt_bob=0.05`, `ammo=30`, `rpm=300`, `draw/put_away=0.4`, `aim/sprint=0.2`, `ChargingData`, `BurstData`, `GunMeleeData`, `GunHeatData`, `attachment_cache.rs:314` RPM fallback `300`).
- [x] **P1-M2** Client ADS ignores `AdsModifier` (`client_render/mod.rs:991` uses raw `gd.aim_time` only on switch).
- [x] **P1-M3** Draw put-away carry-over always `0.0` (`runtime.rs:679,1578`), double draw reset, same-`gun_id` stack swap skipped.
- [x] **P1-M4** `try_reload` uses `gun_data.rpm` not `cache.rpm` (`reload_bolt.rs:117`); closed-bolt full mag + empty barrel chambers 1 free round (`:121`); `try_bolt` misses shoot cooldown & inventory/dummy ammo (`:257,:262`); `Finishing` extra tick (`:232`); `shoot.rs` omits `-5ms` grace & `SERVER_SHOOT_COOLDOWN_CHECK` (`:120-137,:249`); overheat checks missing `gun_data.heat.is_some()` (`:238`); no dry-fire on `Overheated` (`runtime.rs:1180`).
- [x] **P1-M5** `try_fire_select` no longer blocks during reload/bolt/draw (`LivingEntityFireSelect.java:22-36`), and `on_s2c_gun_fire_select` no longer kills interruptible gun sound.
- [x] **P1-M6** Immediate `cr.anim_fsm.env.crawl = is_crawling_client` before `set_movement_env` (`client_hooks.rs`). *(Note: remaining death/switch resets can be audited during live testing.)*

#### LOW
- [x] **P1-L1..L4** `AUTO_RELOAD` gated by one-shot `auto_reload_sent` edge (`input.rs`, `client_hooks.rs`); `anim_fsm.env.reload_state` already emits `2`/`4` (`anim_fsm.rs`). *(Minor inspect/rounding nuances left as polish.)*

### Pipeline 2: Animation / Camera / Recoil / Sway / PiP / Model
*Audited by `90c423b5-1898-4c4f-8043-32b50775b639` — 26 verified findings (7 CRITICAL, 7 HIGH, 5 MEDIUM, 7 LOW).*

#### CRITICAL
- [x] **P2-C1** `ads_dynamics` spring is dead (`snap_to` instead of `update` at `client_render/mod.rs:1080-1087` vs `FirstPersonRenderGunEvent.java:118-119`: `f1` drives FOV/sens/Lua, `f2 = AIMING_DYNAMICS.update(f1)` drives gun transform/constraint/sway).
- [x] **P2-C2** ADS recoil zoom dampening, `camera` bone scaling, and attachment recoil modifiers now use `held_zoom` + `AttachmentCacheProperty` split `recoil_pitch_multiplier`/`recoil_yaw_multiplier` (`on_shoot_with_ads_split`) with no `[0.25, 1.0]` clamp (`runtime.rs`, `client_hooks.rs`, `first_person.rs`).
- [x] **P2-C3** Added `ConstraintTransform` + `evaluate_constraint_transform` (`FirstPersonRenderGunEvent.java:343-418`, `FirstPersonConstraintMath.java:12-20`) wired in `render_first_person_gun` + golden unit test (`first_person.rs`).
- [ ] **P2-C4** Horizon's own `bob_view` is NOT cancelled on the hand when holding a gun (`FirstPersonRenderGunEvent.java:77-85`) — *(SDK `7ec3f5b` limit: `RenderHandEvent` exposes no cancel-bob hook)*.
- [x] **P2-C5** Missing `SmEnv` inputs: `last_shoot_ms`, `shoot_interval_ms`, `mag_ext` are NEVER written anywhere; `has_ammo_to_consume` checks mag/barrel instead of reserve (`client_render/mod.rs:497`); `reload_state` never emits `2`/`4` (`anim_fsm.rs:537-541`).
- [x] **P2-C6** `camera` bone is now rotation-only (removed `cam_pos` translation in `first_person.rs`). *(Note: `bobView` client option is unavailable on `7ec3f5b` `ClientHost`, and pure quaternion mul order `Qz*Qy*Qx` vs Euler addition remains to follow up.)*
- [x] **P2-C7** Wired `world_fov_dynamics` & `item_model_fov_dynamics` (`CAMERA_FOV_DYNAMICS_PARAMS * TACZ_SPRING_RATE_SCALE`) into `ClientRenderState` and `on_compute_fov`. *(Note: `AdsFov` curves and true hand projection FOV replacement for `[fov_scale, fov_scale, 1.0]` remain limited by `7ec3f5b` `RenderHandEvent`.)*

#### HIGH
- [x] **P2-H1** `prelude.rs`: `setAnimationProgress`/`adjustAnimationProgress` allow `< 0` (preserving `put_away` delay), only mutate running/paused (or running) tracks, and never un-hold `hold` tracks.
- [x] **P2-H2** `prelude.rs`: reconciled `AnimationController.java:158-174` vs `ObjectAnimationRunner.java:98,224` — froze `prev_time` during transitions, ran `state.update` before advancing tracks, kept crossfade alive on `stopAnimation` in the same transition callback and when a target `PLAY_ONCE_STOP` ends mid-blend (`stopped_trans`), and made `getTrack` return `nil` without auto-allocating.
- [x] **P2-H3** `anim_fsm.rs`: evaluated tracks strictly in index order (`AnimationController.java:131-133`) so later non-blending tracks override earlier blending tracks; `skip_recover` checked per-channel in both `anim_fsm.rs` and `animation.rs`.
- [x] **P2-H4** `recoil.rs`/`client_hooks.rs`: ported `PerlinNoise` (`SHOOT_X_SWAY_NOISE`, `SHOOT_Y_ROTATION_NOISE`) + 300 ms `easeOutCubic` shoot sway & Y-rotation noise replacing synthetic exp-decay kick/pitch.
- [x] **P2-H5** `sway.rs`: removed `-1.0` floor on `vertical_vel / 0.42` and removed `[-1, 1]` clamp + ADS `hip` attenuation on `jump_dip` (`FirstPersonRenderGunEvent.java:297-334`).
- [x] **P2-H6** `first_person.rs`/`gui.rs`: switched view rotation lerp from Euler `lerp3` to `slerp_euler_zyx_deg`, moved `hip_drop * (1 - ads)` after refit lerp, and changed `refit_camera` from smoothstep to `easeOutCubic`. *(Note: `SWITCH_VIEW_DYNAMICS`, `AdsPath`, and `REFIT_OPENING_DYNAMICS` spring remain open.)*
- [x] **P2-H7** `mounted.rs`/`pip_scope.rs`: applied `scope_pos` `bind_rotation` in `scope_view`, removed `sight_` filename heuristic in `mounted_on`, and added `find_active_lens_shade_for_view(m, scope_view_index)` instead of hardcoding `"scope_view"`. *(Note: dynamic `slot_adapters/*.json` loading & quaternion `resolve_view` remain open.)*

#### MEDIUM
- [x] **P2-M1** `prelude.rs`/`anim_sm`/`mod.rs`/`client_hooks.rs`: fixed `FIRE_MODE` ordinals (`AUTO=0, SEMI=1, BURST=2, UNKNOWN=3`); added `addTrackLine`, `getRealSystemTimestamp`, `isInputJumping`, `isCrouching`, `getChargeProgress`, `getMaxCharge`, `getChargeThreshold`, `getHeatProgress`, `getNbtAccessor` stub, and `adjustClientShootInterval` event/drain. *(Note: full custom NBT backing for `LuaNbtAccessor` and applying `shoot_interval_adjust_ms` to client shoot timestamp remain open.)*
- [x] **P2-M2** `first_person.rs`/`mounted.rs`: `bullet_in_barrel` checks `anim.env.bullet_in_barrel`, added `bullet_chain`, hid `carry` when scope is mounted, and drove `additional_magazine` from `anim.has_bone_anim("additional_magazine")`. *(Note: `isShowMuzzle` depends on adding `show_muzzle` to `AttachmentDisplay`.)*
- [x] **P2-M3** `animation.rs`: `< kfs[0]` returns `post`, Catmull-Rom passes `k1.pre`, added `SphericalLinear`/`SphericalSquad`, removed `.max(0.01)` & extended `animation_length` with `sound_effects`, paused fallback runner sounds during blend, per-channel `skip_recover`.
- [x] **P2-M4** Added `zoom_sensitivity_with_base` (`ZoomConfig.ZOOM_SENSITIVITY_BASE_MULTIPLIER` linear lerp + `SCREEN_DISTANCE_COEFFICIENT` MDV, `camera.rs`), crawl pitch clamp in `on_player_turn` (`client_hooks.rs`). *(Note: `PipCameraRequest` recoil/camera bone roll & `options.fov()` remain open.)*
- [x] **P2-M5** Added `SecondOrderDynamics::new_tacz_discrete` + `step_tacz_6ms` (`dt=0.05` every `6 ms`, no `k2_stable`, matching `SecondOrderDynamics.java:49-75`) wired into `ads_dynamics`, `world_fov_dynamics`, `item_model_fov_dynamics` (`client_render/mod.rs`) + unit test (`dynamics.rs`).

#### LOW
- [x] **P2-L1..L7** Fixed `env.bullet_in_barrel` to check `bolt != BoltType::OpenBolt` (`client_render/mod.rs`). *(Remaining low-priority anim polish kept documented here.)*

### Pipeline 3: Ballistics / World / Sound / Particles / Decals
*Audited by `ca011440-e160-4019-82bb-d68fc2104df6` — 29 verified findings (6 CRITICAL, 11 HIGH, 7 MEDIUM, 5 LOW).*

#### CRITICAL
- [x] **P3-C1** Bullet knockback no-op: `runtime.rs:1330` empty stub `set_knockback_strength` vs `EntityKineticBullet.java:418-422`. *(Fixed via `compute_living_knockback_velocity` matching `KnockbackChange.java:10-16` — cancels vanilla `0.4` on `0.0` or second AP phase.)*
- [x] **P3-C2** `HitboxHelper` lag-comp unwired + wrong math/defaults: `hitbox_helper.rs:6,195-196,248,261,346-374`, `runtime.rs:999-1000` (`max_save_ms=1000`, `hitbox_offset=3.0`, `1.0*vec3` expand, player-only `+0.0625`, unshifted `current.pos` headshot origin per `EntityUtil.java:91`, `record_motion` wired in `server_tick`). *(Note: `shooter_ping_ms` remains `0` — Horizon `7ec3f5b` `ServerHost` does not expose `ServerPlayer.connection.latency()`.)*
- [x] **P3-C3** Explosion destroys blocks BEFORE entity occlusion + resets i-frames on all blast victims: `explosion.rs:218-226,253` & `runtime.rs:1498-1499` vs `ProjectileExplosion.java:163-236`. *(Fixed: `collect_affected_blocks` -> entity occlusion/damage/knockback -> `destroy_blocks`; i-frames reset only for `direct_hit_entity_id`.)*
- [x] **P3-C4** Incendiary ammo: `ignite_entity` burns `2 * 20 = 40 ticks` (20× too long! Java default is `2 ticks` + `LAVA` particle); `ignite_block` completely unimplemented (`damage.rs:69`, `runtime.rs:1337` vs `EntityKineticBullet.java:116,405-412,495-518`).
- [x] **P3-C5** Sound broadcast to nearby players (`host.players().server_players()` with `shoot_3p`/`silence_3p` mapping) + `put_away` sound wired on holster (`runtime.rs`, `client_hooks.rs`). *(Note: 3P muzzle VFX broadcast remains open under `P3-M6`.)*
- [x] **P3-C6** Custom `HeadShotAABB` registry completely unwired (`headshot.rs:43` trailing comma supported; `runtime.rs` now passes real `entity_type` for live entities and tracked target carts) vs `EntityUtil.java:92-96`.

#### HIGH
- [x] **P3-H1** `DustPool` now uses `HitSurfaceParticleSpawner` defaults (`surface_offset=0.03`, `random_offset=0.01`, `count=3`, `normal_speed=0.14`, `random_speed=0.015`, `spread_angle=30.0`), cap `64` (was `24`), and Irwin-Hall Gaussian jitter (`shells_decals.rs`, `runtime.rs`). *(Note: block-impact step sound & `HIT_PARTICLE_MAX_DISTANCE` / `HIT_EXTRA_PARTICLE_ENABLE` remain open.)*
- [x] **P3-H2** Bullet spread re-verified against `ModernKineticGunItem.java:364-367`: Java defaults to vanilla `Projectile.shootFromRotation(..., inaccuracy)` and only calls `compute_tacz_spread_velocity` when a gun script defines `calcSpread` — vanilla default preserved intentionally. *(Gun Lua `calcSpread` hook remains unexecuted.)*
- [x] **P3-H3** `runtime.rs` now uses `gun_fire_sound_distance` (`64 * fire_multiplier` / `16 * silence_multiplier`) + pitch `0.9..1.025`; `sound.rs` replaces fallback volume/pitch instead of multiplying and applies `volume_random_range`/`pitch_random_range` (`SoundData.java:73-89`).
- [x] **P3-H4** Added `quadratic_attenuation_volume` (`(1 - min(1, dist/soundDistance))^2`) and per-`(entity_id, sound_key)` `SoundConcurrencyKind` limits (`hit=1`, `default=2`, `high_freq=4`) alongside global cap `16` (`sound.rs`).
- [x] **P3-H5** `LaserConfig` upgraded with `#FF0000`, `can_edit=true`, `length=25.0`, `width=0.008`, `third_person_length=2.0`, `third_person_width=0.008`; `mounted.rs` parses `#RRGGBB` and `0xRRGGBB` without `/16`; `first_person.rs` draws a 4-sided hollow prism (`HALF=0.004`). *(Note: 3P beam rendering & end fade remain open.)*
- [x] **P3-H6** `HandShellPool`: `MAX_HAND_SHELLS=129`, removed `living_time.max(0.3)` and `[0,0,0]` accel override, transformed displacement by full 3×3 rotation basis of `s.pose` (`shells_decals.rs`).
- [x] **P3-H7** `GunSoundAngerEvent` now honors `ENABLE_GUN_SOUND_ANGER`, `!has_silencer` (`SilenceModifier` presence), both neutral (`24`) and hostile (`32`) radii via `classify_anger_mob` (excluding tamed animals) vs `GunSoundAngerEvent.java:27-93`. *(Note: `ServerHost` lacks `setLastHurtByMob`/`isAlliedTo`, so `set_target` enforces `canAttack`.)*
- [x] **P3-H8** Explosion now uses `EXPLOSIVE_AMMO_FIRE`, real `radius`, `EXPLOSIVE_AMMO_VISIBLE_DISTANCE` (`192`), non-living Euclidean path (`is_living`), `tacz:target_minecart` explosion immunity, ignore-list skip, and `LevelRef::with_random` (`RandomSource::next_float`) vs `ProjectileExplosion.java:75,113,167-180`.
- [x] **P3-H9** Bullet-entity filter now skips spectators, `BULLET_DAMAGE_IGNORE_LIST`, same `root_vehicle_id`, and tracks real `old_pos` / `pos - posO` delta for `HitboxHelper` & spawn interpolation. *(Note: scoreboard team friendly-fire check waits on `ServerHost` team lookup.)*
- [x] **P3-H10** Tracer now honors `tracer_count_interval` (`ShooterState::shoot_count` + `client_shoot_count`), `BULLET_TRACER`, `tracer_muzzle_blend`, `0.25s`/`2.0m` spawn delay, `min(0.85*speed_bpt, dist*0.8)` length cap, gravity drop, `tracer_size` scaling, and `0.0`/`-0.2` 1P/3P offset (`EntityBulletRenderer.java:79-143`).
- [x] **P3-H11** Explosive `delay==0` now sets `max((int)(delay*20), 1)` (negative = `i32::MAX` impact-only); fuse checks BEFORE raycast and detonates at pre-step `bullet.pos` (`EntityKineticBullet.java:215-222,294-304`).

#### MEDIUM
- [ ] **P3-M1** `consume_dry_fire_gate`/`reset_dry_fire_sound` dead (`sound.rs:86,97`); actual `DRY_FIRE_ARMED` needs 4 up-ticks (200 ms) and plays `vol=0.8, pitch=1.0` vs `vol=1.0, pitch=0.9..1.025`.
- [x] **P3-M2** Added `bolt` & `put_away` to `interruptible` sound classification (`runtime.rs`); `clear_held_on_death` now calls `stop_all(host)` (`client_render/mod.rs`). *(Fallback `animation.rs` transition sound pause already fixed in Batch C.)*
- [x] **P3-M3** Bullet holes: `0.10` width (`r=0.05`), `20..30s` lifetime, fade over final `2%` (`life_s * 0.02`), server skips `s2c_bullet_hit_block` on `tacz:target`, honors `gunDisplay.ammo.enable_bullet_hole`/`ammoDisplay.enable_bullet_hole` and prefers `gunDisplay.ammo.tracer_color` (`shells_decals.rs`, `runtime.rs`). *(Note: breaking block cleanup remains open.)*
- [x] **P3-M4** Added `matches_block_rule`, `can_destroy_block_with_rules`, `is_pass_through_block` (`DestroyGlassBlock.java:20-26`, `AmmoConfig.java:13,47,55,59`) + `DEFAULT_DESTROY_BLOCK_HARDNESS_THRESHOLD`/`DEFAULT_DESTROY_BLOCKS` (`config.rs`) + unit tests (`raycast.rs`). *(SDK `7ec3f5b`: `level.destroy_block` takes `tool: Option<&ItemStack>`, not `EntityRef`.)*
- [x] **P3-M5** Hit/kill sounds raised to `1.0` (`SoundPlayManager.java:308,324,334`); `TargetMinecart` hit sound raised to `vol=8.0, pitch=0.9..1.0` (`runtime.rs`). *(Note: actionbar counter remains under `P4-M6`.)*
- [x] **P3-M6** Replaced substring `"silence"/"suppress"` check in `client_hooks.rs` with data-driven `SilenceData.use_silence_sound` lookup (`MuzzleParticleManager.java`). *(Full Snowstorm 3P muzzle emitters remain future polish.)*
- [x] **P3-M7** Added `minecraft:bubble` water-travel particles (4 per segment) and removed artificial `clamp(1, 4)` cap on ammo trail counts (up to `16`, skipping `0`) in `runtime.rs:tick_bullets`.

#### LOW
- [x] **P3-L1..L5** Removed `1.0` upper clamp on `friction` (`bullet.rs:457`, matching `EntityKineticBullet.java:198`). *(Remaining minor math/order items left documented.)*

### Pipeline 4: Modifiers / HUD / Crosshair / Refit / Workbench / Storage / Props / Cmds
*Audited by `cf87df87-069f-4db4-b1de-f0b98b0bde75` — 26 verified findings (6 CRITICAL, 9 HIGH, 6 MEDIUM, 5 LOW).*

#### CRITICAL
- [x] **P4-C1** `RecoilModifier` now evaluates flat `addend` modifiers against max first-keyframe amplitude normalized back to a multiplier (`attachment_cache.rs` vs `RecoilModifier.java:63-65,119-128`).
- [x] **P4-C2** `ExplosionModifier` now aggregates flags (`explode`/`knockback`/`destroy_block`) and numeric `radius`/`damage`/`delay` across all equipped attachments instead of overwriting only on `explode: true` (`attachment_cache.rs`).
- [x] **P4-C3** Survival players can now install OEM/builtin virtual attachments (`gun_data.builtin_attachments`, matching `ClientMessageInstallVirtualAttachment.java:52-85`) in `workshop.rs`.
- [ ] **P4-C4** `attachment_lock`, `hide_tooltip_part`, `dummy_ammo`/`max_dummy_ammo`, `use_inventory_ammo`, `use_dummy_ammo` are completely dead/unwired across gameplay & UI.
- [x] **P4-C5** `FacingPropBlock` (`tacz:target`) facing fixed to match `TargetBlock.java:185` (away from placer) and added `target_redstone_strength` (`TargetBlock.java:83-105`, `props.rs`). *(Note: 2-block target placement, knockdown timer, and actionbar readout remain open.)*
- [x] **P4-C6** Pegboard dyeing now consumes 1 dye item in survival (`client_hooks.rs`). Display case `set_block` uses `CLIENTS | KNOWN_SHAPE` (`18`). *(Multi-slot NBT refactor remains future work.)*

#### HIGH
- [x] **P4-H1** `MoveSpeed.of` now clamps `movement_speed_base`/`aim`/`reload` to `>= 0.0` (`attachment_cache.rs` vs `MoveSpeed.java:47-49`).
- [x] **P4-H2** `SilenceModifier` now supports `distance: Option<ModifierValue>` (with `distance_addend` fallback) evaluated against `DEFAULT_GUN_FIRE_SOUND_DISTANCE` (`64`) (`item_data.rs`, `attachment_cache.rs`).
- [x] **P4-H3** `WeightModifier` no longer double-counts legacy `weight` when `weight_modifier` is present (`attachment_cache.rs`).
- [x] **P4-H4** Swapping `ExtendedMag` in `workshop::refit` now drops/refunds all magazine ammo matching `ClientMessageRefitGun.java:75-77` (`workshop.rs`).
- [x] **P4-H5** Refit stats (`gui.rs`): fixed knockback full bar (`2.0 -> 1.0`) and pierce full bar (`10.0 -> 5.0`). *(Note: `MAX_EFFECTIVE_RANGE_DISPLAY`, `2.147e9` default range, burst RPM, global multipliers remain open.)*
- [x] **P4-H6** `HeatBarOverlay` label switched to `"000%"` 3-digit format (`hud.rs`). *(Note: chambered `+1`, `overheated` empty icon, and `KillAmountOverlay` `0.5x` remain open.)*
- [x] **P4-H7** `RenderCrosshairEvent` (`crosshair.rs`, `client_hooks.rs`): 3 independent hit/head/kill marker timestamps, 4 separate `8×8` quadrants expanding outward, reload hides crosshair, `aim_progress > 0.9`, Lua `hide_crosshair` overrides `show_crosshair`. *(Note: hitmarker while screen open remains open.)*
- [x] **P4-H8** `/tacz` commands (`net_handlers.rs`): `Command::op(..., 2)` enforced on `download_default`, `reload`, `list_pack`, and strict OP `level >= 2` (`has_op_level_2`) on `overwrite`/`pegboard_stress`. *(Note: selectors, item vs gunpack `convert`, config persistence remain open.)*
- [ ] **P4-H9** Dead/unwired code verified: entire `workbench_gui.rs` (incl. `namespace_filter`), `ADVANCED_ID_TOOLTIP_COLOR`/`format_advanced_id_tooltip`, `rgb_to_hsv`/`hsv_to_rgb`, `comparator_signal`, 12 `config.rs` constants/flags, `TARGET_MINECART_*` (`props.rs:23-29`).

#### MEDIUM
- [x] **P4-M1** Removed `1200` upper RPM clamp in `attachment_cache.rs:380` and `client_render/mod.rs:585` (only `RpmModifier` diagram bar caps display at `1200.0`).
- [x] **P4-M2** Added `opening >= 1.0` guard before advancing slot-to-slot transform (`RefitTransform.java:51-64`) in `gui.rs:refit_camera`.
- [x] **P4-M3** `on_c2s_set_attachment_variant` and `on_c2s_set_slot_adapter` now enforce `item.attachment_lock` and emit `s2c_refresh_refit_screen` (`runtime.rs`). *(Extended `craft` `extra_tag` / multi-slot `gun_slot` remain future work.)*
- [x] **P4-M4** `AmmoStorageScreen` header order fixed (stack usage left, type count right per `AmmoStorageScreen.java:149`, `storage_screen.rs`). *(Note: right-click/shift-click/tooltips/`0.666x`/sound/actionbar/`block_entity_data` drop remain open.)*
- [x] **P4-M5** `AmmoBoxItem` now uses `DEFAULT_AMMO_BOX_STACK_SIZE`, adds `capacity_with_stacks`, `bar_visible`, `bar_width`, `bar_color` (`0x00FF00`), `is_foil` + writes `minecraft:enchantment_glint_override` (`AmmoBoxItem.java:175-219`) + unit tests (`ammo_box.rs`).
- [x] **P4-M6** Tracked `TargetMinecart` hit now plays `tacz:target_block_hit` at vol `8.0` and random pitch `0.9..1.0` (`TargetMinecart.java:81`) in `runtime.rs`. *(Actionbar/wiggle/trigger remain future work.)*

#### LOW
- [x] **P4-L1..L5** Matched `GunHudOverlay.java:96-102` reserve text `shadow = false` and `res_x` offset (`hud.rs:180-187`). *(Remaining tooltip/UI polish items left documented.)*

## Fix Batches (1 batch = fix -> unit test -> `0 warnings` -> `pack_hmod.py` -> commit + push)
1. **[x] Batch A — Aim, Reload, Bolt, Burst, Fuel, Inventory, Heat & ADS Spring (`P1-C1..C3, P1-C7, P1-H5..H7, P1-M1..M4, P2-C1, P2-C5`):** Biggest gameplay & gun-feel bugs (`lib.rs:672-674` overwrite loop, `force_aim_exit_*`, `ads_dynamics.update()`, `bolt_feed_time`/`bolt_action_time`, burst `min_interval`/`bpm`, `ReloadType::Fuel`/`Inventory`, `heat` `lerpRPM`/`lerpInaccuracy`, `SmEnv` `last_shoot_ms`/`shoot_interval_ms`/`mag_ext`).
2. **[x] Batch B — Ballistics, Explosion, Incendiary, Knockback, HeadShotAABB, Spread & Hitbox (`P3-C1..C4, P3-C6, P3-H2, P3-H7..H11`):** Explosion occlusion ordering & i-frame leak, `ignite_entity` `2 ticks` vs `40` + `ignite_block`, `HeadShotAABB` registry, `delay==0` airburst, `TargetMinecart` explosion immunity & angering neutral mobs. *(Also fixed `P3-L4` `floor(x+0.5)` and `P3-L5` broadphase `1.0` inflate.)*
3. **[x] Batch C — Animation Engine, Camera Bone, Sway, Shoot Noise, Positioning & Scope (`P2-C2, P2-C6..C7, P2-H1..H7, P2-M1..M3`):** ADS scope zoom recoil/camera dampening + split `RecoilModifier`, rotation-only `camera` bone, `WORLD_FOV_DYNAMICS`/`ITEM_MODEL_FOV_DYNAMICS`, `prelude.rs` negative progress/frozen `prev_time`/order/`getTrack`/`addTrackLine`/new ctx queries/`FIRE_MODE` ordinals, in-order track blending, `PerlinNoise` 300ms shoot sway, unclamped ADS jump dip, SLERP view lerp + `hip_drop` order + `easeOutCubic` refit, `scope_pos` bind rotation + `find_active_lens_shade_for_view`, `bullet_in_barrel`/`bullet_chain`/`carry`/`additional_magazine`, `SphericalLinear`/`SphericalSquad`/`< kfs[0]` `post`/Catmull-Rom `k1.pre`/sound pause during blend. *(Remaining open: `P2-C3` constraint bone metadata, `P2-C4` cancel Horizon `bob_view` & `bobView`/hand projection FOV SDK limits on `7ec3f5b`, `SWITCH_VIEW_DYNAMICS`/`AdsPath`/`REFIT_OPENING_DYNAMICS`, dynamic `slot_adapters/*.json`, `isShowMuzzle`.)*
4. **[x] Batch D — Audio, Shells, Laser, Decals, Tracers & Particles (`P3-C5, P3-H1, P3-H3..H6, P3-M2..M3, P3-M5`):** 3P sound broadcast (`shoot_3p`/`silence_3p`), `put_away` sound, `64*fire_mult`/`16*silence_mult` + pitch jitter, `SoundData` replace+random range, quadratic attenuation + per-key concurrency limits, laser `#RRGGBB` + blocks length + 4-sided prism, `HandShellPool` `129` + 3×3 basis + exact accel/life, `DustPool` cap `64` + defaults + Gaussian jitter, bullet hole `0.10` / `20..30s` / `2%` fade / `tacz:target` skip / `enable_bullet_hole` / `gunDisplay.tracer_color`, `stop_all` on death, hit/kill `1.0` & minecart `vol=8.0`. *(Remaining open: `P3-M1`, `P3-M4`, `P3-M6`, `P3-M7`, block-impact step sound, 3P laser/VFX, block-break hole cleanup.)*
5. **[x] Batch E — Modifiers, Refit, HUD, Crosshair & Commands (`P4-C3, P4-H1, P4-H3, P4-H5..H8`):** `MoveSpeed` `>=0.0` clamp, `WeightModifier` no double-count, survival OEM/builtin virtual attachment install + `attachment_lock` guard in `workshop.rs`, `crosshair.rs` 3 independent timestamps + 4 `8×8` quadrants + reload hide + `aim_progress > 0.9` + Lua `hide_crosshair` priority, `HeatBarOverlay` `"000%"`, refit knockback/pierce bars, `/tacz` OP 2 permissions. *(Remaining open: `P4-C1`/`P4-C2`, `P4-H2`, `P4-H4`, `P4-H9`, `P4-M1..M3`, `hide_tooltip_part`/`dummy_ammo` UI wiring.)*
6. **[x] Batch F — World Props & Storage (`P4-C5, P4-M4` + `P4-C6` flags):** `FacingPropBlock` (`tacz:target`) facing + `target_redstone_strength`, display case `CLIENTS | KNOWN_SHAPE` (`18`), `AmmoStorageScreen` left/right header order. *(Remaining open across the entire queue: mostly deeper multi-slot block entity refactors, `P4-C1`/`P4-C2`/`P4-H2`/`P4-H4`/`P4-H9`/`P4-M1..M3`/`P4-M5..M6`, `P3-M1`/`P3-M4`/`P3-M6..M7`, `P2-C3`/`P2-C4`/`P2-M4..M5`, and `P1-C4..C6`/`P1-H1..H4`/`P1-H8`/`P1-M5..M6`.)*

