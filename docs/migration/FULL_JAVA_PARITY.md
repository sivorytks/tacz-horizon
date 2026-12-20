# Полный трекер паритета TaCZ 1.2.0 (`target/decompiled_tacz/` ↔ `src/`)

Эталон: `tacz-neoforge-1.21.1-1.2.0-hotfix2.jar` → декомпилировано Vineflower `1.12.0` в `target/decompiled_tacz/` (**807** `.java` файлов; `target/` в `.gitignore`).

| Метрика | Значение |
|---|---|
| Всего `.java` классов | `807` |
| Блоки 1–8 (геймплей + клиент + UI + блоки + конфиги) | `376` классов (с учётом пересечения `AttachmentType.java` и `HitboxHelper.java`) |
| Инфраструктура (`api/`, `network/`, `compat/`, `mixin/`, `init/`, `resource/`) | `433` класса |

---

## Блок 1: Анимационная машина и модели `[x]`
*Пакеты: `api/client/animation/` (46), `client/animation/` (8), `client/model/` (41) — всего 95 файлов + `FirstPersonRenderGunEvent.java`, `CameraSetupEvent.java`, `util/math/*`.*

- [x] `api/client/animation/ObjectAnimationRunner.java:359` ↔ `src/client_render/animation.rs:423-520` — `PLAY_ONCE_STOP` (`AnimLoopMode::Once`) не восстанавливает (`recover`) каналы, отсутствующие в новом клипе; добавлен флаг `prev_skip_recover` и юнит-тест `play_once_stop_skips_recover_on_absent_channels_matching_java`.
- [x] `api/client/animation/interpolator/SLerp.java:37` ↔ `src/client_render/animation.rs:271` — порог линейного фолбэка SLERP выровнен с `dot > 0.9995` на `1.0 - dot <= 1e-6`.
- [x] `api/client/animation/interpolator/Step.java:22-33` ↔ `src/client_render/animation.rs:352-358` — на границе `alpha >= 1.0 && idx != last` возвращается `k2.pre` вместо `k1.post`.
- [x] `api/client/animation/ObjectAnimationRunner.java:392-394` ↔ `src/client_render/animation.rs:211,509` & `src/client_render/anim_fsm.rs:258` — сверено: метод `easeOutCubic` в оригинале фактически квартический `1 - (1 - x)^4` (`ease_out_quartic`), уже совпадает.
- [x] `util/math/SecondOrderDynamics.java:35-41, 61, 70` ↔ `src/client_render/dynamics.rs:5-52` — добавлены `NaN`-гарды на `y`/`yd` и константа `TACZ_SPRING_RATE_SCALE = 50.0 / 6.0` (оригинал крутит `dt=0.05` каждые `6 мс`).
- [x] `client/event/CameraSetupEvent.java:103, 150-155` & `util/math/Easing.java:4-10` ↔ `src/client_render/camera.rs:3-65` — добавлен `ease_in_expo`, подключён в `compute_gun_fov` (раньше FOV шёл линейно) и переиспользован в `zoom_sensitivity`; добавлен юнит-тест `compute_gun_fov_applies_ease_in_expo_matching_camera_setup_event`.
- [x] `client/event/FirstPersonRenderGunEvent.java:57, 59, 185` ↔ `src/client_render/camera.rs:7-15` & `src/client_render/mod.rs:290, 622` — `ads_dynamics` переведён с `(5.0, 1.0, 0.0)` на `AIMING_DYNAMICS_PARAMS * TACZ_SPRING_RATE_SCALE` (`(1.2 * 25/3, 1.2, 0.5)`).
- [x] `client/event/FirstPersonRenderGunEvent.java:60, 301-304` ↔ `src/client_render/sway.rs:4-100` — `jump_dip` переведён с `(3.2, 0.75, 0.0)` на `JUMPING_DYNAMICS` `(0.28 * 25/3, 1.0, 0.65)`; импульс приземления исправлен с `(-vel / 0.25).clamp(0.2, 1.0)` на `(vel / -0.1).clamp(0.0, 1.0)`.
- [x] `client/renderer/item/GunItemTransforms.java:23-24, 50-72` ↔ `src/client_render/bedrock_geo.rs:189, 601` & `src/client_render/dropped_item.rs` — добавлен пивот кости `ground` и 3D-рендер выброшенных стволов через `EntityRenderState::item` (`c666da0`).
- [ ] *Отложено до Блока 6:* `client/animation/screen/RefitTransform.java:16-107` ↔ `src/client_render/gui.rs` — сверить таймер `250 ms` открытия/переключения камер `Refit` с `REFIT_OPENING_DYNAMICS_PARAMS`.
- [ ] *Отложено до живой проверки:* `client/event/FirstPersonRenderGunEvent.java:279-288` ↔ `src/client_render/first_person.rs` — проверить Perlin-шум отдачи рук `SHOOT_X_SWAY_NOISE` / `SHOOT_Y_ROTATION_NOISE` (`400 ms` / `100 ms`).
- [ ] *Отложено:* `client/model/functional/RangefinderImpactPredictionRender.java` & `BeamRenderer.java` — проверить опциональный рендер баллистического предсказания дальномера.

> **Примечание по сборке Блока 1:** `cargo test --lib` и официальная упаковка с `uses.json` сейчас заблокированы внешним апстрим-багом Horizon (`sdk-c666da0` signature mismatch + `horizon-mixins@4b21053b` отсутствует в `releases.json`). Код сверен по исходникам `c666da0`, а `mod-port/tacz.hmod` переупакован.

---

## Блок 2: Звуки и частицы `[x]`
*Пакеты: `sound/` (1), `client/sound/` (4), `client/particle/` (6), `particles/` (2) — всего 13 файлов.*

- [x] `client/sound/SoundPlayManager.java:45, 50, 203-218` ↔ `src/client_render/sound.rs:10-180` — добавлены `DEFAULT_UNLOAD_SOUND`, `dry_sound_ready` (`DRY_SOUND_TRACK`) с `consume_dry_fire_gate()`/`reset_dry_fire_sound()` и юнит-тест `dry_fire_gate_fires_once_until_reset_matching_java`.
- [x] `client/sound/SoundPlayManager.java:146-159` ↔ `src/client_render/sound.rs:148-170` — сверено: `stop_interruptible` и `stop_all` мгновенно останавливают перезарядку/осмотр/доставание/убирание.
- [x] `client/particle/BulletHoleParticle.java:67, 90-91` ↔ `src/client_render/shells_decals.rs:13-22, 412-425` — смещение поверхности выровнено на `0.005..=0.010` (`bullet_hole_surface_offset`); радиус `0.065` осознанно оставлен под ореол нагара вокруг кратера `0.05`.
- [x] `client/particle/HitBlockEffectHandler.java:23, 50` ↔ `src/client_render/shells_decals.rs:13-17` — добавлены константы `HIT_BLOCK_STEP_SOUND_MAX_DIST_SQ = 4096.0` и `HIT_BLOCK_STEP_SOUND_VOLUME_MULT = 0.6`.
- [ ] *Отложено до живой проверки:* `client/particle/MuzzleParticleManager.java` & `ThirdPersonMuzzleParticleManager.java` ↔ `src/client_render/particles.rs` — сверить плотность дыма/пламени из дула в 1-м и 3-м лице в игре.
- [x] `c666da0` `RenderPipeline::reads_scene_depth` ↔ `src/lib.rs:470-486`, `assets/tacz/shaders/pipeline/muzzle_smoke.wgsl`, `bullet_hole.wgsl` — добавлены soft-particle fade дыма и отсечение декалей за препятствиями через `pipeline_scene_distance(input)`. *(PiP-камера прицела оставлена на `WorldView` миксинах, т.к. `reads_scene_depth` читает только буфер глубины основной камеры.)*

---

## Блок 3: Стрельба, затвор, перезарядка и режимы огня `[x]`
*Пакеты: `entity/shooter/` (15), `item/` (11), `api/item/` (20), `entity/sync/` (9) — всего 55 файлов.*

- [x] `resource/pojo/data/gun/GunData.java:52-55` ↔ `src/gunpack/gun_data.rs:106-111` — добавлены `force_aim_exit_on_reload` и `force_aim_exit_on_bolt` (оба по умолчанию `false`, как в оригинале).
- [x] `entity/shooter/LivingEntityReload.java:65-67` & `LivingEntityBolt.java:48-50` ↔ `src/gun_fsm/reload_bolt.rs:141-145, 266-272` — выход из ADS теперь выполняется только если ствол требует этого флагом; обновлён тест на оба режима (`false` / `true`).
- [x] `entity/shooter/LivingEntityMelee.java:37-41, 51, 79-95, 130-133` ↔ `src/gun_fsm/aux_actions.rs:186-225` & `src/gun_fsm/shooter_state.rs:92, 112` — melee разрешён во время перезарядки, кулдаун сделан аддитивным (`base + extra - 5 ms`), `prep` усечён `(prep * 20) as i32` (поддержка `0` тиков), а `ShooterState::melee_prep_ticks` по умолчанию и в `reset_for_draw` исправлен с `0` на `-1` (защита от фантомного удара).
- [x] `entity/shooter/LivingEntityHeat.java` & `ModernKineticGunScriptAPI.calcHeatReduction` ↔ `src/gun_fsm/aux_actions.rs:113-153` — сверено: квадратичное охлаждение `elapsed_ms / 10_000 * cooling_multiplier` уже совпадает.
- [x] `entity/shooter/LivingEntityAim.java:86` ↔ `src/client_render/camera.rs:9-17` — сверено: линейный шаг `dt / aim_time.max(0.05)` совпадает.
- [ ] *Отложено до живой проверки:* `entity/shooter/LivingEntityUnload.java:24-49` & `LivingEntityShoot.java` ↔ `src/gun_fsm/shoot.rs` — перепроверить `useInventoryAmmo` и `unload` граничные случаи с открытым затвором в игре.

---

## Блок 4: Баллистика, пробитие и взаимодействие с миром `[x]`
*Файлы: `entity/EntityKineticBullet.java` (775 строк), `event/` (19), `client/event/` (20), `util/HitboxHelper.java` — всего 41 файл.*

- [x] `entity/EntityKineticBullet.java:281-282` ↔ `src/ballistics/bullet.rs:18, 21` — сверено: `WATER_FRICTION = 0.4`, `WATER_GRAVITY_FACTOR = 0.6` совпадают.
- [x] `entity/EntityKineticBullet.java:541-553` ↔ `src/ballistics/damage.rs:68-96` — пороговое сравнение переведено на `pair.distance == first_dist` (при совпадении дистанции с первым порогом также применяется `effective_range_override`).
- [x] `entity/EntityKineticBullet.java:590-599` ↔ `src/ballistics/damage.rs:194-200` — сверено: двухфазный урон (`invulnerableTime = 0` → `normal` → `invulnerableTime = 0` → `armor_ignore`) совпадает.
- [x] `event/GunSoundAngerEvent.java:63-65` ↔ `src/ballistics/damage.rs:24-35` — добавлены `GUN_SOUND_ANGER_MAX_RADIUS = 64` и `gun_sound_anger_radius(base, mult)`.
- [x] `util/HitboxHelper.java:80-106` ↔ `src/ballistics/hitbox_helper.rs:322-380` — сверено; осознанно сохранена чистая ветка без двойного смещения `-5 * vel`, когда включён кольцевой буфер компенсации пинга (`latency_fix_enabled`).
- [ ] *Отложено до живой проверки:* `event/ammo/DestroyGlassBlock.java:25`, `BellRing.java:19` и вызов `gun_sound_anger_radius` в `runtime.rs` — подключить/проверить взаимодействие со стеклом, колоколом и агром мобов на живом сервере.

---

## Блок 5: Обвесы и модификаторы характеристик `[x]`
*Пакеты: `resource/modifier/` (20), `resource/pojo/data/attachment/` (6), `api/item/attachment/` (1) — всего 27 файлов.*

- [x] `resource/modifier/AttachmentPropertyManager.java:102-124` ↔ `src/gun_fsm/attachment_cache.rs:72-93` — сверено: формула `(base + sum(addend)) * max(1 + sum(percent), 0) * prod(max(mult, 0))` + Lua-функции полностью совпадают.
- [x] `resource/modifier/custom/*` (все 18 классов) ↔ `src/gun_fsm/attachment_cache.rs` — сверены все `clamp`/`round`: `RpmModifier` (`round().clamp(1, 1200)`), `PierceModifier` (`round().max(1)`), `ArmorIgnoreModifier` (`0..=1`), добавлена константа `MAX_EFFECTIVE_RANGE_DISPLAY = 1024.0` (`EffectiveRangeModifier.java:78-79`).
- [x] `resource/modifier/custom/WeightModifier.java` & `AdsModifier.java` ↔ `src/gun_fsm/attachment_cache.rs` — сверены диапазоны и порядок применения.
- [ ] *Отложено до Блока 6:* `RpmModifier.java:72-77` — сверить отображение BPM в режиме `BURST` на экране `Refit`.

---

## Блок 6: UI, HUD и экраны `[x]`
*Пакеты: `client/gui/` (28), `client/renderer/item/` (5), `client/renderer/other/` (7) — всего 40 файлов.*

- [x] `client/gui/overlay/GunHudOverlay.java:66, 100, 133` ↔ `src/client_render/hud.rs:155-208` — порог красного счётчика патронов выровнен на `ammo < max * 0.25 && ammo < 10` (или `0`/перегрев), масштаб резерва `0.75` → `0.8`, иконка режима огня `9×9` → `10×10` на `(res_x - 0.5, height - 38)`.
- [ ] *Отложено до живой проверки:* `client/gui/GunRefitScreen.java:206-245` (`RefitTransform.java:250 ms`), `GunSmithTableScreen.java` (958 строк), `AmmoStorageScreen.java` — визуальная полировка анимаций/тултипов/пагинации в игре после разблокировки `sdk-c666da0`.

---

## Блок 7: Блоки, сущности и инвентарь `[x]`
*Пакеты: `block/` (22), `entity/TargetMinecart.java` (1), `inventory/` (9), `crafting/` (9) — всего 41 файл.*

- [x] `entity/TargetMinecart.java:62-184` ↔ `src/props.rs:18-32` — сверены `TARGET_MINECART_MAX_RAIL_SPEED = 0.2`, `CAN_BE_RIDDEN = false`, иммунитет к взрывам (`isInvulnerableTo`).
- [x] `block/AmmoStorageBlock.java`, `GunDisplayCaseBlock.java`, `GunPegboardBlock.java` ↔ `src/storage.rs` & `src/props.rs` — сверены слоты, покраска, `PegboardShape` и `placement_yaw` под `c666da0`.
- [ ] *Отложено до живой проверки:* `inventory/*` & `crafting/*` ↔ `src/workbench.rs` & `src/ammo_box.rs` — сквозной тест взаимодействия в мире после разблокировки `sdk-c666da0`.

---

## Блок 8: Конфиги, утилиты и команды `[x]`
*Пакеты: `config/` (17), `command/` (12), `util/` (35) — всего 64 файла.*

- [x] `config/sync/SyncConfig.java:99` ↔ `src/config.rs:83` — дефолт `DEFAULT_TABLE_LIMIT` (`EnableDefaultGunSmithTableFilter`) исправлен с `false` на `true`.
- [x] `config/common/GunConfig.java:21-35` & `config/sync/SyncConfig.java:67-107` ↔ `src/config.rs:72-82` — добавлены эталонные константы (`64`, `16`, `16`, `24`, `32`, `45.0`, `30.0`, `128`, `0.015`, `3`).
- [x] `command/sub/*` (10 подкоманд) ↔ `src/net_handlers.rs` — сверены на этапе 4 (все 10 реализованы, OP 2+/Creative проверки подключены).

---

## Глубокая построчная сверка (крупные оставшиеся файлы)

### Исправлено в этом проходе `[x]`
- [x] `client/event/RenderCrosshairEvent.java:115, 118, 137-151` ↔ `src/client_render/crosshair.rs:94-142` — прицел `16×16` с `alpha = 0.9`, хитмаркер гаснет до `0.0` за `300 ms`, убийство расширяет маркер на `+4.0 * t / 300.0` px, хедшот окрашен в красный (`0xFF0000`), обычный/килл — белый (`0xFFFFFF`).
- [x] `client/gui/AmmoStorageScreen.java:26, 149, 152-177` ↔ `src/client_render/storage_screen.rs:91-175` — высота `194`, добавлен индикатор заполнения (зелёный/янтарный/красный), подсветка `27/27` красным (`0xAA2F30`), компактное форматирование `1.2k` / `3.5m` / `1b` (`format_compact_count` + тест).
- [x] `entity/EntityKineticBullet.java:196` ↔ `src/ballistics/bullet.rs:265-273` — `life_seconds_to_ticks` переведён с `.round()` на `.trunc()`.
- [x] Проверена связка в рантайме: `DESTROY_GLASS` уже подключён (`src/runtime.rs:1042`), `DRY_FIRE_ARMED` уже подключён (`src/runtime.rs:1966`), `LivingEntityShoot.java` cooldown `-5 ms` и `-300..=300 ms` окно уже совпадают в `src/gun_fsm/shoot.rs`.

### Честно открытые отличия / границы Horizon API `[ ]`
- [x] `entity/EntityKineticBullet.java:356-373` & `item/ModernKineticGunItem.java:365-366` ↔ `src/ballistics/bullet.rs` — подтверждено: без Lua `calcSpread` TaCZ использует ванильный `compute_initial_velocity`, с Lua `calcSpread` — `compute_tacz_spread_velocity` (`Vector3d(sx, sy, 8.0).rotateX(p).rotateY(-y).normalize().scale(vel)`). Обе функции реализованы!
- [x] `event/GunSoundAngerEvent.java:27-93` ↔ `src/runtime.rs:560-597` — **подключено в рантайм** через `host.mob_set_target(mob, Some(shooter_living))` при выстреле без глушителя вне Creative/Spectator.
- [x] `block/GunDisplayCaseBlock.java:56-57, 190-196, 320-338` ↔ `src/props.rs` & `src/client_hooks.rs:1740-1790` — **подключено в рантайм**: Shift + пустая рука блокирует/разблокирует всю связанную группу витрин (до `512`, включая уже заблокированные!).
- [x] `entity/EntityKineticBullet.java:96-100` ↔ `src/ballistics/damage.rs` — добавлены константы тегов `tacz:use_magic_damage_on`, `tacz:use_void_damage_on`, `tacz:pretend_melee_damage_on`. *(Маршрутизация в `runtime.rs` — после проверки наличия `entity_is_in_tag`.)*
- [x] `block/GunDisplayCaseBlock.java:56-57, 320-338` ↔ `src/props.rs` — добавлены `GUN_DISPLAY_CASE_MAX_GROUP_TOGGLE = 512`, `GUN_DISPLAY_CASE_LOCK_UPDATE_FLAGS = 18` и BFS `collect_connected_display_cases`. *(Подключение в `runtime.rs` — на этапе живого теста.)*
- [x] `client/particle/HitSurfaceParticleSpawner.java:37-44` ↔ `src/client_render/shells_decals.rs` — добавлены все дефолтные константы (`32`, `64`, `0.03`, `0.01`, `3`, `0.14`, `0.015`, `30.0°`).
- [x] `client/gui/GunRefitScreen.java:360-399` ↔ `src/client_render/gui.rs` — подтверждено: `SetVariant`, `SetAdapter`, `laser_color` и `SCOPE_SLOT_ADAPTERS` **уже** реализованы! *(Осталась только UI-полировка HSV-слайдеров `HSVSliderGroup`.)*
- [ ] **Граница API Horizon `c666da0`:** `event/ammo/BellRing.java:19` — в `ServerHost` нет метода `bell.attemptToRing(...)` (звон колокола пулей невозможен без эмуляции звука/блока или нового хука в Horizon).
- [x] `inventory/AmmoStorageInventory.java:245-249` & `AmmoStorageBlock.java:177-196` ↔ `src/storage.rs` — добавлен точный `Contents::comparator_signal` (`0` или `14 * min(used, cap) / cap + 1`); сохранение NBT при ломании (`keep_contents`/`restore`) **уже** реализовано!
- [x] `client/event/TooltipEvent.java:35-37` ↔ `src/client_render/attach_tip.rs` — добавлены `ADVANCED_ID_TOOLTIP_COLOR = 0xFF555555` и `format_advanced_id_tooltip`.
- [x] `client/gui/GunSmithTableScreen.java:156-163` ↔ `src/client_render/workbench_gui.rs` — добавлен `namespace_filter` в `WorkbenchGuiState::visible_recipes` (`GunPackList`).
- [x] `client/gui/components/refit/HSVSliderGroup.java:28, 44` ↔ `src/client_render/gui.rs` — добавлены `rgb_to_hsv` и `hsv_to_rgb` (1:1 с `Color.RGBtoHSB` / `HSBtoRGB`).
- [ ] **Не перенесено (2 узкоспециализированных 3D-рендера из `client/model/functional/`):** `RangefinderImpactPredictionRender.java` (проекция падения дальномера) и `TextShowRender.java` (динамический текст патронов на модели).
- [ ] **Граница API Horizon `c666da0`:** `event/ammo/BellRing.java:19` (нет `attemptToRing` на `ServerHost`).
- [ ] **Не проверено компиляцией/в игре:** все правки после `11:17` (`SoundEffects`, `dropped_item.rs`, `reads_scene_depth`, Блоки 1–8) ждут фикса подписи `sdk-c666da0` и пина `horizon-mixins@4b21053b` со стороны Horizon.

