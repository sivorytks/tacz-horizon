# Архитектура порта TACZ на Horizon (`tacz-horizon`)

Документ зафиксирован на Этапе 3 подготовки к портированию **Timeless & Classics Guns: Zero (TaCZ)** на **Horizon (Minecraft 26.3, Rust)** на основе анализа исходного кода [`MCModderAnchor/TACZ`](https://github.com/MCModderAnchor/TACZ) и справочников [`horizon_sdk_ref.md`](horizon_sdk_ref.md) / [`modrinth_reference_matrix.md`](modrinth_reference_matrix.md).

- **Референсная ревизия TACZ:** ветка `1.21.1`, коммит `3d994ee93683a0e6f6234bb07b49bd1fb26e26a2`, `mod_version = 1.2.0-hotfix2`
- **Целевой SDK Horizon:** `horizon-mod-api` (`content_api = "0.2"`, `package_format = 6`, игра `26.3`, `side = "both"`, `capabilities = ["registries"]`) + `horizon-mod-render` (`wgpu 31.0.1`, `glam 0.30`)
- **Лицензирование и лимит `.hmod`:** код порта сохраняет `GPL-3.0-only` с указанием апстрима; внешние gunpack-и (включая `tacz_default_gun`, `CC BY-NC-ND 4.0`) загружаются из `<gamedir>/tacz/` (либо через `[[jar]]`) и **не вшиваются** в `.hmod` (лимит реестра `64 MiB`).

---

## 1. Обзор и целевая структура крейта (`tacz-horizon`)

Система разбита на **5 изолированных подмодулей** без циклических зависимостей, объединяемых тонким слоем регистрации и маршрутизации хуков в `src/lib.rs` (`#[mod_api::horizon_mod]` на `struct TaczMod`):

```text
src/
├── lib.rs              # Точка входа #[mod_api::horizon_mod], impl Hooks for TaczMod, маршрутизация
├── gunpack/            # Модуль A: загрузчик gunpack-ов, JSONC, оверлеи, рецепты, теги, Lua-скрипты
├── gun_fsm/            # Модуль B: состояние оружия (CustomData/компоненты), FSM стрельбы/перезарядки/обвесов
├── ballistics/         # Модуль C: пуля GeneralEntityType, рейкаст, HitboxHelper, урон, пробитие, i-frames
├── client_render/      # Модуль D: Bedrock Geo, анимации, 1st-person, PiP world_views, трассеры, HUD, звук
└── network/            # Модуль E: #[derive(PayloadCodec)] протокол C2S/S2C, GunPackSync, EntitySpawnData
```

```mermaid
flowchart LR
    Lib["src/lib.rs (Hooks)"] --> A["Модуль A: gunpack"]
    Lib --> B["Модуль B: gun_fsm"]
    Lib --> C["Модуль C: ballistics"]
    Lib --> D["Модуль D: client_render"]
    Lib --> E["Модуль E: network"]

    A -->|"GunData, AmmoIndex, AttachmentData, Tags, Lua"| B
    A -->|"BulletData, DamageAdjust"| C
    A -->|"Display, BedrockModel, Animations, ClientLua, Sounds"| D
    A -->|"NetworkCache, Recipes"| E

    B -->|"ShootParams (pos, dir, velocity, spread)"| C
    B -->|"ShooterState, AttachmentCacheProperty"| D
    E <-->|"C2S/S2C Payloads"| B
    E -->|"HitBlock, GunHurt, GunKill, Sound"| D
```

---

## 2. Спецификация подмодулей

### Модуль A: Загрузчик и парсер внешних gunpack-ов (`src/gunpack/`)

#### Ключевые классы-источники (Java, `com.tacz.guns`)
- `GunMod`, `init.CommonRegistry` (`onAddPackFinders`)
- `resource.GunPackLoader`, `resource.GunPackOverlayResolver`, `resource.OverlayPackResources`, `resource.DelegatingPackResources`, `resource.PackMeta`
- `resource.CommonAssetsManager`, `resource.manager.{JsonDataManager, CommonDataManager, GunDataManager, GunIndexManager, AttachmentDataManager, AttachmentsTagManager, RecipeFilterManager, ScriptManager, AttachmentScriptManager}`
- `util.ResourceScanner`, `util.AllowAttachmentTagMatcher`
- `resource.pojo.data.gun.GunData`, `resource.pojo.{GunIndexPOJO, AmmoIndexPOJO, AttachmentIndexPOJO}`, `resource.pojo.data.attachment.AttachmentData`, `resource.index.{CommonGunIndex, CommonAmmoIndex, CommonAttachmentIndex}`
- `resource.filter.RecipeFilter`, `crafting.{GunSmithTableRecipe, GunSmithTableIngredient, GunSmithTableSerializer}`, `crafting.result.{GunSmithTableResult, RawGunTableResult}`
- `api.vmlib.{LuaLibrary, LuaGunLogicConstant, LuaAnimationConstant, LuaGunAnimationConstant}`

#### Структуры данных и алгоритмы в Rust
1. **Обнаружение и оверлеи (`GunPackRegistry`):**
   - Сканирование `<gamedir>/tacz/` (директории и `.zip`-архивы), чтение `gunpack.meta.json` (`PackMeta`: `namespace`, `dependencies`, `overlays.entries`).
   - Валидация имён директорий оверлеев (`[a-z0-9_-]+`, запрет `assets`/`data`, защита от path traversal `..`/`\`/симлинков) и фильтрация по диапазонам версий (Maven `VersionRange`, в т.ч. `compat_1_21_1`).
2. **Парсер JSONC → `serde_json`:**
   - Потоковая очистка строковых `//` и блочных `/* */` комментариев (с сохранением строковых литералов) и хвостовых запятых до десериализации в строгие структуры `GunData`, `GunIndex`, `AmmoIndex`, `AttachmentData`, `AttachmentIndex`, `BlockIndex`, `RecipeFilter`, `TableRecipe`.
3. **Теги и фильтры:**
   - Слияние (`scanDirectoryAll`) `tacz_tags/attachments/*.json` и `recipe_filters/*.json` поверх слоёв паков; рекурсивное раскрытие `#namespace:tag` с детекцией циклов (`AllowAttachmentTagMatcher`).
   - Разделение `RecipeFilter` на `LiteralFilter` и `RegexFilter` (префикс `^`).
4. **Кэш синхронизации (`NetworkGunPackCache`):**
   - Предварительная сериализация, GZIP-сжатие и нарезка на чанки (`256 KiB`, лимит `64 MiB`) для передачи клиентам при входе.

#### Публичный контракт модуля
- `GunPackStore`: потокобезопасное (`Arc<ArcSwap<GunPackStore>>`) хранилище индексов (`guns`, `ammo`, `attachments`, `blocks`, `recipes`, `filters`, `allow_attachment_tags`, `scripts`).
- `GunPackStore::load_from_dir(path, mc_version) -> Result<GunPackStore, GunPackError>` и `GunPackStore::from_network_cache(bytes) -> Result<GunPackStore, GunPackError>`.
- `GunPackStore::check_attachment_allowed(gun_id, attachment_id) -> bool`.

#### Маппинг на Horizon SDK
- `Hooks::add_server_reload_listeners` и `Hooks::add_client_reload_listeners` / `Hooks::client_resources_reloaded` для горячей перезагрузки gunpack-ов.
- Регистрация базовых предметов (`tacz:modern_kinetic_gun`, `tacz:ammo`, `tacz:attachment`, блоки верстаков) через `Hooks::items` и `ItemsRegistrar` с привязкой `GunId`/`AmmoId`/`AttachmentId` через компоненты предмета.

#### Риски и архитектурные решения
- **Стратегия Lua-скриптов (сервер и клиент):** в базовом паке 13 серверных и 53 клиентских Lua-скрипта, плюс инлайн-функции модификаторов обвесов (`x, r -> y`). В оригинале используется песочница LuaJ (без `io`/`os`/`coroutine`/`loadfile`).
  - *Решение:* встроить `mlua` (`luau` или `lua54` с жёсткой песочницей: только `base`, `math`, `string`, `table`, `bit32`, кастомный `require` по загруженным скриптам пака) **плюс** предусмотреть нативные Rust-реализации для стандартных скриптов (`default_state_machine`, базовые reload/heat логики), чтобы избежать оверхеда FFI на горячем пути, но сохранить 100% совместимость со сторонними gunpack-ами.
- **Лимит `.hmod` 64 MiB:** паки не упаковываются в бинарник/архив мода; в `.hmod` входит только код порта и минимальные метаданные/заглушки.

---

### Модуль B: Конечный автомат оружия (`src/gun_fsm/`)

#### Ключевые классы-источники (Java, `com.tacz.guns`)
- `item.ModernKineticGunItem`, `item.ModernKineticGunScriptAPI`
- `api.item.gun.{AbstractGunItem, FireMode}`, `api.item.nbt.{GunItemDataAccessor, AttachmentItemDataAccessor}`
- `api.entity.ReloadState` (`NOT_RELOADING`, `EMPTY_RELOAD_FEEDING`, `EMPTY_RELOAD_FINISHING`, `TACTICAL_RELOAD_FEEDING`, `TACTICAL_RELOAD_FINISHING`)
- `entity.shooter.{ShooterDataHolder, LivingEntityDrawGun, LivingEntityShoot, LivingEntityReload, LivingEntityBolt, LivingEntityAim, LivingEntityFireSelect, LivingEntityMelee, LivingEntitySprint, LivingEntityCrawl, LivingEntityAmmoCheck, LivingEntityHeat, LivingEntitySpeedModifier, GunScriptGuard}`
- `resource.modifier.{AttachmentCacheProperty, AttachmentPropertyManager}`

#### Структуры данных и алгоритмы в Rust
1. **Персистентное состояние предмета (`GunItemState`):**
   - В 1.21.1 TACZ хранит состояние не в отдельных `DataComponentType`, а в `DataComponents.CUSTOM_DATA` (`CompoundTag`). В Rust это сериализуемая структура в компоненте предмета Horizon:
     - `gun_id: ResourceId`, `display_id: ResourceId`, `fire_mode: FireMode` (`Auto | Semi | Burst`)
     - `ammo_count: u32`, `has_bullet_in_barrel: bool`, `dummy_ammo: u32`, `max_dummy_ammo: u32`
     - `attachments: EnumMap<AttachmentType, Option<AttachmentStack>>`, `attachment_lock: bool`, `laser_color: Option<u32>`
     - `heat_amount: f32`, `overheated: bool`, `level_exp: u32`
2. **Рантайм-состояние стрелка (`ShooterState`, на сервере и в локальном предсказании клиента):**
   - Временные метки в мс (`base_timestamp`, `shoot_timestamp`, `draw_timestamp`, `reload_timestamp`, `bolt_timestamp`, `aiming_timestamp`, `sprint_timestamp`, `melee_timestamp`, `heat_timestamp`).
   - Флаги/счётчики: `reload_state: ReloadState`, `is_bolting: bool`, `is_aiming: bool`, `aiming_progress: f32`, `sprint_time_s: f32`, `current_put_away_time_s: f32`, `melee_prep_ticks: i32`, `charge_progress: f32`, `is_crawling: bool`.
3. **Кэш модификаторов обвесов (`AttachmentCacheProperty`):**
   - Пересчитывается при `draw`, `fire_select`, установке/снятии обвеса (17 модификаторов: `Ads`, `AmmoSpeed`, `ArmorIgnore`, `Damage`, `EffectiveRange`, `Explosion`, `HeadShot`, `Ignite`, `Inaccuracy`, `Knockback`, `Pierce`, `RecoilPush`, `Recoil`, `Rpm`, `Silence`, `Weight`, `ExtraMovement`).
   - Формула числовой агрегации: `val = (base + sum(addend)) * max(1.0 + sum(percent), 0.0) * prod(max(multiplier, 0.0))`, затем инлайн Lua-функция `(val, base) -> y` и опциональный хук `modify_cached_property`.
4. **Инварианты FSM:**
   - **Draw:** `get_draw_cooldown() = max(0, draw_time_ms - (now - draw_timestamp) - 5)`, учитывает остаток `current_put_away_time_s` предыдущего оружия.
   - **Shoot:** проверка окна сетевой метки `alpha = now - base_timestamp - client_ts` в `[-300, 300 + 2*tick_ms]`, `!reloading`, `draw_cooldown == 0`, `!bolting`, `sprint_time_s <= 0`, `!overheated`, наличие патрона (`ClosedBolt` автоматически досылает патрон из магазина в ствол, `ManualAction` требует `has_bullet_in_barrel == true`). Интервал: `60_000 / clamp(rpm, 1, 1200)` мс (для `Burst` — `min_interval` между очередями и `60_000 / bpm` внутри очереди).
   - **Reload:** выбор `Empty` (`ammo == 0`) или `Tactical`, фазы `Feeding` -> `Finishing` -> `NotReloading` по таймингам `feed.*` и `cooldown.*`; списание патронов из инвентаря при переходе `Feeding -> Finishing`.
   - **Bolt / Aim / Sprint / Heat:** `Bolt` (`ManualAction`) подаёт 1 патрон на `bolt_feed_time`; `Aim` принудительно сбрасывает спринт и блокируется при reload/bolt (если задано флагами); `Heat` копит `heat_per_shot`, блокирует при `>= heat_max` на `overheat_time` и охлаждается в руках и инвентаре.

#### Публичный контракт модуля
- `GunFsmService`: обработка команд (`try_draw`, `try_shoot`, `try_reload`, `try_bolt`, `try_aim`, `try_fire_select`, `try_melee`, `try_refit`, `tick_shooter`).
- Возвращает доменные события (`FsmOutput`: `SpawnBullet(BulletSpawnSpec)`, `PlaySound(...)`, `SyncState(...)`) без прямых вызовов рендера или сети.

#### Маппинг на Horizon SDK
- Компоненты предмета и поведение: `Hooks::items`, `ItemsRegistrar` (`attach_item_part`, `item_part<P: ItemPart>`, `provide_item_capability`, `register_tooltip_appender`).
- Тики: `Hooks::server_tick` / `Hooks::entity_tick_pre` (обновление перезарядки, затвора, нагрева, очередей burst и охлаждения в инвентаре).
- Ввод на клиенте (перехват ванильных действий): `Hooks::client_click_input` (`ClickInput`), `Hooks::interaction_key_mapping_triggered` (возврат `Flow::Cancel` и сброс `swing_hand`), `KeyMappingsRegistrar::register_key_mapping`.

---

### Модуль C: Баллистика, рейкастинг, i-frames, хитбоксы и урон (`src/ballistics/`)

#### Ключевые классы-источники (Java, `com.tacz.guns`)
- `entity.EntityKineticBullet` (`MaybeMultipartEntity`, `EntityResult`)
- `util.HitboxHelper`, `util.EntityUtil`, `util.ExplodeUtil`, `util.TacHitResult`
- `util.block.{BlockRayTrace, ProjectileExplosion}`
- `init.ModDamageTypes` (`Sources`), `api.event.common.EntityHurtByGunEvent`

#### Структуры данных и алгоритмы в Rust
1. **Сущность пули (`KineticBulletEntity`):**
   - Размер `0.0625 x 0.0625`, `no_save`, `fire_immune`, `tracking_chunks = 5`, `update_interval = 5`.
   - Начальная позиция: середина между `old_pos` и `pos` стрелка + `eye_height`.
   - Начальная скорость: вектор `(spread_x, spread_y, 8.0)` поворачивается на `(pitch, -yaw)`, нормализуется, умножается на `velocity` и складывается со скоростью стрелка (с `y = 0` если `on_ground`).
   - Тик физики: проверка `tick_count >= life - 1` (жизнь `clamp(life_s * 20, 1, MAX)`), шаг `next_pos = pos + vel`; в воде `friction = 0.4`, `gravity *= 0.6`; затем `vel *= (1.0 - friction)` и `vel.y -= gravity`.
2. **Пошаговый рейкаст и лаг-компенсация (`HitboxHelper`):**
   - **Блоки:** трассировка `[start, end]` с пропуском простреливаемых блоков (`BULLET_IGNORE_BLOCKS` / конфиг). При попадании `end` обрезается до точки контакта с блоком.
   - **Сущности:** выборка в расширенном AABB, исключая стрелка и пассажиров его транспорта. Хитбокс цели вычисляется через `HitboxHelper`:
     - Кольцевой буфер позиций/AABB/скоростей игроков за последние `SERVER_HITBOX_LATENCY_MAX_SAVE_MS` тиков.
     - При наличии пинга стрелка берётся исторический AABB цели, расширяется по `+Y` на `0.0625` (если игрок не крадётся) и вдоль вектора скорости с учётом `SERVER_HITBOX_OFFSET` и смещения `-5 * velocity` (плюс `-2.5 * velocity` на транспорте/мишени).
   - **Хэдшот:** проверка `hit_pos - entity_pos` по кастомному `HeadShotAABB` для типа сущности, либо дефолтный порог `(eye_height - 0.25) < local_y < (eye_height + 0.25)`.
   - **Пробитие (`pierce`):** при `pierce <= 1` или `explosion` берётся ближайшее попадание; при `pierce > 1` попадания сортируются по дистанции, обрабатываются по очереди с декрементом `pierce`.
3. **Расчёт урона, брони и сброс i-frames:**
   - **Дистанция (`damage_adjust`):** ступенчатый поиск по `LinkedList<DistanceDamagePair>` от `start_pos` (первый порог заменяется на `EFFECTIVE_RANGE`), умножение на `1.0 / bullet_count` для дроби и `shot_damage_multiplier`.
   - **Хэдшот:** `damage *= head_shot_multiplier`.
   - **Бронепробитие (`armor_ignore` ∈ `[0, 1]`):** урон делится на два вызова `hurt`:
     1. Обычный урон `damage * (1.0 - armor_ignore)` типом `tacz:bullet` (или `tacz:bullet_void`).
     2. Пробивающий урон `damage * armor_ignore` типом `tacz:bullet_ignore_armor` (или `tacz:bullet_void_ignore_armor`).
   - **Сброс i-frames:** перед **каждым** из двух вызовов `hurt` (а также перед взрывом) `invulnerableTime` цели сбрасывается в `0`, что критично для скорострельного оружия и двухфазного AP-урона.
   - **Отбрасывание и взрывы:** временная установка `knockback_strength` на время `hurt`; взрыв через `ProjectileExplosion` (16x16x16 лучей + 15-точечная окклюзия).

#### Публичный контракт модуля
- `BallisticsService::spawn_bullet(level, shooter, BulletSpawnSpec) -> EntityRef`.
- Внутренний обработчик тика пули и попаданий, эмитящий события `BulletImpactOutcome` (для отправки `ServerMessageBulletHitBlock`, `ServerMessageGunHurt`, `ServerMessageGunKill`).

#### Маппинг на Horizon SDK
- Сущность: `GeneralTypesRegistrar::declare_general_entity("kinetic_bullet", ..., width: 0.0625, height: 0.0625, GeneralSavePolicy::NoSave, summonable: false, tracking_chunks: 5, update_interval: 5, ...)` (`side = "both"`, payload ≤ `65_536` байт) + `EntitiesRegistrar::request_entity_tick_each`.
- Рейкаст и мир: `LevelsBackend::level_clip`, `level_ray_trace_entities`, `EntitiesBackend::entity_bounding_box`, `entity_eye_position`.
- Урон и i-frames: `EntitiesBackendMut::entity_set_damage_cooldown_time(target, 0)` перед каждым `entity_hurt(target, damage_type, amount, ...)` (где `damage_type` — `"tacz:bullet"` / `"tacz:bullet_ignore_armor"`), `level_explosion_destroy_blocks`.

---

### Модуль D: Клиентский рендер и звук (`src/client_render/`)

#### Ключевые классы-источники (Java, `com.tacz.guns`)
- `client.resource.{ClientAssetsManager, GunDisplayInstance}`, `client.resource.pojo.model.{BedrockModelPOJO, BedrockVersion}`, `client.resource.pojo.animation.bedrock.{BedrockAnimationFile, BedrockAnimation}`
- `client.model.{BedrockAnimatedModel, BedrockGunModel, BedrockAttachmentModel, FunctionalBedrockPart}`, `client.model.papi.PapiManager`, `client.model.functional.{MuzzleFlashRender, ShellRender, TextShowRender, BeamRenderer}`
- `api.client.animation.statemachine.LuaAnimationStateMachine`, `api.client.animation.ObjectAnimationRunner`, `client.animation.statemachine.GunAnimationStateContext`
- `client.renderer.item.GunItemRendererWrapper`, `client.renderer.entity.EntityBulletRenderer`, `client.renderer.scope.{ScopeLensRenderer, ScopeThermalRenderer, ScopeLensContour}`, `client.particle.BulletHoleParticle`
- `client.event.{FirstPersonRenderEvent, FirstPersonRenderGunEvent, CameraSetupEvent, PlayerHurtByGunEvent, RenderCrosshairEvent}`, `client.gui.overlay.GunHudOverlay`, `client.sound.SoundPlayManager`

#### Структуры данных и алгоритмы в Rust
1. **Загрузчик Bedrock Geo и анимаций:**
   - Поддержка версий геометрии `1.10.0` (Legacy) и `1.12.0+` (`minecraft:geometry`) с иерархией костей, UV-развёрткой и функциональными узлами (`FunctionalBedrockPart`: руки `LEFTHAND_POS_NODE`/`RIGHTHAND_POS_NODE`, дульный срез `MUZZLE_FLASH_ORIGIN_NODE`, выброс гильз `SHELL_ORIGIN_NODE`, слоты обвесов, `BULLET_IN_BARREL`/`BULLET_IN_MAG`, PAPI-текст `%player_name%`, `%ammo_count%`, `%rangefinder%`).
   - Проигрыватель анимаций (`ObjectAnimationRunner` с `easeOutCubic` переходами, `SoundEffectKeyframes`, `ParticleEffectKeyframes`) и клиентская FSM (`GunAnimationStateContext` + `LuaAnimationStateMachine` или нативный Rust-аналог для `default_state_machine`).
2. **Рендер от 1-го лица, отдача и FOV:**
   - Перехват `render_hand` (отмена левой руки при удержании оружия), компенсация ванильной тряски руки (`xBob`/`yBob`), интерполяция `idle_view` ↔ `iron_view`/`scope_view` через `SecondOrderDynamics` + `PerlinNoise`.
   - Отдача камеры: построение сплайнов `pitch`/`yaw` из `GunRecoil` при выстреле и инкрементальное применение дельт в `CameraSetup`.
   - Зум при ADS: пересчёт мирового FOV (`magnificationToFov`) и раздельного FOV модели рук (`model_fov` -> `zoom_model_fov` / `viewsFov`).
3. **PiP-прицелы и оптические эффекты (`scope_lens`):**
   - В оригинале используется stencil-буфер и `ScopeLensRenderer` с пост-обработкой (`distortion`, `aberration`, `edge_width`, `vignette_strength`, `tint`, `vision_mode`).
   - В Horizon SDK это реализуется нативно без хрупких GL-хаков: при активном прицеле `world_views` регистрирует вторичную камеру `WorldView` с узким FOV прицела, а `world_view_drawn` отдаёт `color_view` и `depth` в кастомный WGSL-шейдер линзы прицела (`hand_drawn`), накладывающий дисторсию, хроматическую аберрацию, виньетку, сетку прицела и опциональный термал.
4. **Трассеры, вспышки, гильзы, пулевые отверстия, HUD и звук:**
   - Трассеры (`tracer_color`, смещение от дула к центру траектории в 1-м лице за 50 блоков), дульная вспышка (50 мс), баллистика гильз (кольцо до 128 шт.), декали пулевых отверстий (подвыборка 1/16 UV атласа блока).
   - HUD: `GunHudOverlay` (патроны, `NORMAL`/`PERCENT`, иконка режима огня, перегрев) + `RenderCrosshairEvent` (отмена ванильного прицела, маркеры попадания/хэдшота/убийства на 300 мс).
   - Звук: `SoundPlayManager` с лимитом одновременных звуков, учётом дальности `fire_multiplier` / `silence_multiplier` (`0.8` / `0.6` громкости) и отменой прерываемых звуков перезарядки/осмотра.

#### Маппинг на Horizon SDK
- **1-е лицо и модели:** `Hooks::render_hand` (cancellable), `Hooks::render_arm`, `register_special_model_renderer`, `register_model_loaders`, `KeyframeAnimation`, `AnimationState`, `Hooks::get_arm_pose`.
- **PiP-прицелы (`horizon-mod-render`, `[[native.mixin]]`):** `world_views` (`WorldViews::push(WorldView::new(...))`), `world_view_drawn` (`color_view`, `depth`), `hand_drawn`.
- **Мировые эффекты:** `Hooks::render_level_stage` (`WorldDrawContext::beam` для трассеров, `quads` / `draw_instance_group` для гильз и пулевых отверстий).
- **Камера и FOV:** `Hooks::compute_fov`, `Hooks::zoom`, `Hooks::camera_shake`, `Hooks::camera_pose`, `Hooks::hurt_camera`.
- **HUD:** `register_gui_layers`, `gui_layer_draw`, `DrawContext`, `ClientRenderClientHost::create_dynamic_texture`.
- **Звук:** `level_play_sound`, `entity_play_bound_sound`, `player_stop_sound`, и клиентский `Hooks::play_sound` (`context = "loop"`, модификация затухания для глушителя).

---

### Модуль E: Сетевая синхронизация (`src/network/`)

#### Ключевые классы-источники (Java, `com.tacz.guns`)
- `network.NetworkHandler` (44 пакета, протокол `"1.2.0-port-trial.2"`, `RegisterConfigurationTasksEvent`)
- `network.IMessage`, `network.LoginIndexHolder`
- `network.message.*` (21 C2S, 21 S2C включая `network.message.event.*`, 2 handshake)

#### Сводная таблица пакетов и перенос на `#[derive(PayloadCodec)]`

| Направление | Пакеты TACZ (Java) | Ключевые поля | Регистрация в Horizon SDK |
|---|---|---|---|
| **C2S (Действия стрелка)** | `ClientMessagePlayerShoot`, `ReloadGun`, `CancelReload`, `Aim`, `BoltGun`, `DrawGun`, `FireSelect`, `Melee`, `Zoom`, `Crawl`, `UnloadGun` | `timestamp`, `charge_progress`, `is_aim`, `is_crawl`, `slot`, `gun_id` (или unit) | `play_to_server_typed::<T>` в `r.payload_handlers().registrar("1")` |
| **C2S (Обвесы и крафт)** | `ClientMessageRefitGun`, `UnloadAttachment`, `InstallVirtualAttachment`, `SetAttachmentVariant`, `SetSlotAdapter`, `LaserColor`, `ClientMessageCraft`, `AmmoStorageClick/Interact` | `gun_slot`, `attachment_slot`, `attachment_type`, `id`, `recipe_id`, `menu_id`, `color_map` | `play_to_server_typed::<T>`; из GUI-хуков отправка через `ClientHost::queue_payload_to_server` |
| **S2C (События оружия)** | `ServerMessageGunFire`, `FirePost`, `Shoot`, `Draw`, `Reload`, `FinishReload`, `Bolt` (через `SyncedEntityData`), `FireSelect`, `Melee`, `GunUnload`, `SwapItem` | `shooter_id`, `gun_item_stack` (или `gun_id`/`display_id`) | `play_to_client_typed::<T>` (рассылка трекающим игрокам через `ServerHost::send_payload_to_players`) |
| **S2C (Попадания, звук, эффекты)** | `ServerMessageGunHurt`, `GunKill`, `BulletHitBlock`, `ServerMessageSound` | `bullet_id`, `entity_id`, `attacker_id`, `amount`, `is_headshot`, `hit_pos`, `direction`, `sound_name`, `distance` | `play_to_client_typed::<T>` |
| **S2C (GUI и синхр. паков)** | `ServerMessageRefreshRefitScreen`, `Craft`, `AmmoStorageContents`, `ServerMessageSyncGunPack`, `ServerMessageUpdateEntityData` | `GunPackSync.Part` (`transfer_id`, `index`, `compressed_size`, `data`), `entries` | `play_to_client_typed::<T>`; схема проверяется автоматически по отпечатку `PayloadCodec` |
| **Bidirectional (Синхр. времени)** | `ServerMessageSyncBaseTimestamp` ↔ `ClientMessageSyncBaseTimestamp` | Unit-токен (фиксация `now_millis` при приёме) | `play_bidirectional_typed::<SyncBaseTimestamp>` + `token.reply(cx, &...)` |
| **Спавн пули** | `EntityKineticBullet` (`IEntityWithComplexSpawn`) | `rot`, `vel`, `owner_id`, `ammo_id`, `gun_id`, `gravity`, `friction`, `pierce`, `is_tracer`, `explosion` | Payload сущности `GeneralEntityType` (строго ≤ `65_536` байт) |

#### Риски и архитектурные решения
- В NeoForge 1.21.1 используется `ConfigurationTask` (`ServerMessageSyncedEntityDataMapping` / `Acknowledge`) для согласования ID `SyncedEntityData`. В Horizon SDK для `#[derive(PayloadCodec)]` согласование схемы происходит автоматически по отпечатку типа при входе, а состояние сущностей можно передавать типизированными `play_to_client_typed` пакетами или через payload `GeneralEntityType`, что упрощает handshake.
- В GUI-экранах (верстак, refit) нельзя мутировать `ClientHost` напрямую во время отрисовки — использовать `ClientHost::queue_payload_to_server`.

---

## 3. Порядок реализации для Этапа 4+

Рекомендуемая последовательность переноса (от ядра данных к визуализации, без циклических зависимостей):

| Очередь | Модуль / Срез | Цель этапа | Критерий готовности (MVP → Full) |
|---:|---|---|---|
| **1** | **Модуль A (`gunpack`)** | Парсер JSONC, оверлеи, загрузка `tacz_default_gun` с диска, регистрация базовых предметов | Успешный парсинг всех 70 стволов, 25 патронов и 128 обвесов в `cargo test` |
| **2** | **Модуль E (`network`) + Модуль B (`gun_fsm`, базовый)** | Каркас `PayloadCodec` пакетов, `GunItemState` в компонентах предмета, стрельба/перезарядка/режимы огня без Lua | Стрельба и перезарядка работают на сервере с перехватом `client_click_input` |
| **3** | **Модуль C (`ballistics`)** | `GeneralEntityType` пули, рейкаст блоков/сущностей, `damage_adjust`, хэдшоты, сброс i-frames | Корректный урон, пробитие и отсутствие неуязвимости при очередях |
| **4** | **Модуль D (`client_render`, базовый)** | Bedrock Geo загрузчик, рендер 1-го лица, отдача камеры, трассеры, HUD и звуки | Отображение 3D-модели оружия, анимация выстрела/перезарядки, звук |
| **5** | **Расширенный срез (A + B + D)** | Встраивание Lua-песочницы (`mlua`), PiP-прицелы (`world_views` + WGSL), верстаки/рецепты и крафт | Полный паритет с `tacz 1.2.0-hotfix2` (включая `scope_lens` и кастомные скрипты) |
