# Дорожная карта портирования `tacz-horizon` (Этап 4)

Атомарный план переноса **Timeless & Classics Guns: Zero (TaCZ 1.2.0-hotfix2)** на **Horizon (Minecraft 26.3, Rust)** на основе [`horizon_sdk_ref.md`](horizon_sdk_ref.md), [`modrinth_reference_matrix.md`](modrinth_reference_matrix.md) и [`tacz_architecture.md`](tacz_architecture.md).

## Правила работы по дорожной карте

- **Изолированность задач:** каждая микро-задача затрагивает строго **1–2 файла** в `src/` и рассчитана на одну короткую сессию.
- **Строгий порядок зависимостей:** сначала каркас и Модуль A (`gunpack`), затем Модуль E (`network`) и Модуль B (`gun_fsm`), далее Модуль C (`ballistics`), и в конце Модуль D (`client_render`).
- **Критерий закрытия:** перед отметкой `[x]` обязательно выполняются указанные `cargo check --message-format=short` и/или `cargo test` (и `cargo horizon-mod check` / `build`, где указано).
- **Профили моделей:**
  - `Gemini Neon Medium` — структуры данных, парсеры JSONC/конфигов, сетевые пакеты и бойлерплейт SDK.
  - `Gemini Carbon / Claude` — сложная математика рейкастинга и лаг-компенсации, FSM и модификаторы, Bedrock-анимации, `SecondOrderDynamics`, WGSL-шейдеры и lifetimes.
- **Политика `MOD-POLICY.md`:** код сохраняет лицензию `GPL-3.0-only` с указанием апстрима (`MCModderAnchor/TACZ`); внешние gunpack-и (`tacz_default_gun`, `CC BY-NC-ND 4.0`) загружаются из `<gamedir>/tacz/` и **не вшиваются** в `.hmod` (лимит архива — `64 MiB`).

---

## Сводная таблица фаз

| Фаза | Модули | Задач | Фокус |
|---:|---|---:|---|
| **Фаза 1** | Каркас + Модуль A (`gunpack`) | 8 | Точка входа, регистрация предметов/пули, JSONC, оверлеи, теги, рецепты, `GunPackStore`, Lua-песочница |
| **Фаза 2** | Модуль E (`network`) + Модуль B (`gun_fsm`) | 7 | `PayloadCodec` C2S/S2C, `GunItemState`, `AttachmentCacheProperty`, FSM стрельбы/перезарядки/затвора, ввод |
| **Фаза 3** | Модуль C (`ballistics`) | 4 | `KineticBulletEntity`, `HitboxHelper`, пошаговый рейкаст + `pierce`, урон + сброс i-frames + взрывы |
| **Фаза 4** | Модуль D (`client_render`) | 9 | Bedrock Geo/анимации, 1-е лицо, отдача/FOV, мировые эффекты, HUD, звук, PiP-прицелы (WGSL), верстак |
| **Итого** | **Модули A–E** | **28** | Полный паритет с `tacz 1.2.0-hotfix2` |

---

## Фаза 1. Каркас `src/lib.rs`, базовая регистрация и Модуль A (`src/gunpack/`)

- [x] **1.1** Каркас `src/lib.rs`, базовые типы (`ResourceId`, ошибки) и модуль `src/gunpack/mod.rs`
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/lib.rs`
  - **Выход:** `src/lib.rs`, `src/gunpack/mod.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты парсинга/форматирования `ResourceId` (`cargo test gunpack::`)
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **1.2** Регистрация базовых предметов (`modern_kinetic_gun`, `ammo`, `attachment`, верстаки) и сущности `kinetic_bullet` (`GeneralEntityType`)
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `horizon-mod.toml`, `src/lib.rs`
  - **Выход:** `src/registry.rs`, `src/lib.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и `cargo horizon-mod check`
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **1.3** Потоковый очиститель JSONC и парсер манифеста `gunpack.meta.json` (оверлеи + Maven `VersionRange`, защита от path traversal)
  - **Вход:** `docs/migration/modrinth_reference_matrix.md`, `docs/migration/tacz_architecture.md`, `src/gunpack/mod.rs`
  - **Выход:** `src/gunpack/jsonc.rs`, `src/gunpack/meta.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты на `//` / `/* */` внутри строк, хвостовые запятые, `compat_1_21_1` и отказ на `..` / симлинки (`cargo test gunpack::`)
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **1.4** Структуры данных оружия, патронов, обвесов и блоков (`GunIndex`, `GunData`, `AmmoIndex`, `AttachmentIndex`, `AttachmentData`, `BlockIndex`)
  - **Вход:** `docs/migration/modrinth_reference_matrix.md`, `docs/migration/tacz_architecture.md`, `src/gunpack/jsonc.rs`
  - **Выход:** `src/gunpack/gun_data.rs`, `src/gunpack/item_data.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты десериализации эталонных JSONC-конфигов (`cargo test gunpack::`)
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **1.5** Сканер директорий и `.zip`-архивов gunpack-ов с применением оверлеев (`GunPackLoader`)
  - **Вход:** `docs/migration/modrinth_reference_matrix.md`, `docs/migration/tacz_architecture.md`, `src/gunpack/meta.rs`, `src/gunpack/gun_data.rs`, `src/gunpack/item_data.rs`
  - **Выход:** `src/gunpack/loader.rs`, `src/gunpack/mod.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и интеграционный тест загрузки `tacz_default_gun` (70 стволов, 25 патронов, 128 обвесов, 3 блока) через `cargo test gunpack::loader`
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **1.6** Теги совместимости обвесов (`AllowAttachmentTagMatcher` с защитой от циклов), рецепты верстака (`gun_smith_table_crafting`) и `RecipeFilter` (`LiteralFilter`/`RegexFilter`)
  - **Вход:** `docs/migration/modrinth_reference_matrix.md`, `docs/migration/tacz_architecture.md`, `src/gunpack/loader.rs`
  - **Выход:** `src/gunpack/tags.rs`, `src/gunpack/recipes.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты раскрытия `#namespace:tag`, детекции циклов, 199 рецептов `compat_1_21_1` и фильтров (`cargo test gunpack::`)
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **1.7** Потокобезопасное хранилище `GunPackStore` (`ArcSwap`), кэш сетевой синхронизации (`NetworkGunPackCache`, GZIP + чанки `256 KiB`, лимит `64 MiB`) и хуки перезагрузки
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/gunpack/loader.rs`, `src/gunpack/tags.rs`, `src/gunpack/recipes.rs`
  - **Выход:** `src/gunpack/store.rs`, `src/gunpack/net_cache.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и тест round-trip `to_network_cache` -> `from_network_cache` (`cargo test gunpack::net_cache`)
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **1.8** Песочница Lua (`mlua`: `base`/`math`/`string`/`table`/`bit32`, кастомный `require`, инлайн-модификаторы `(val, base) -> y`)
  - **Вход:** `docs/migration/tacz_architecture.md`, `src/gunpack/store.rs`, `src/gunpack/mod.rs`
  - **Выход:** `src/gunpack/lua_sandbox.rs`, `src/gunpack/mod.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты изоляции песочницы (запрет `io`/`os`/`loadfile`) + вызов скриптов пака (`cargo test gunpack::lua_sandbox`)
  - **Профиль модели:** `Gemini Carbon / Claude`

---

## Фаза 2. Модуль E (`src/network/`) и Модуль B (`src/gun_fsm/`)

- [x] **2.1** Базовые пакеты C2S/S2C/Bidirectional на `#[derive(PayloadCodec)]` (стрельба, перезарядка, прицеливание, затвор, режимы огня, попадания, звук, `SyncBaseTimestamp`)
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/gunpack/mod.rs`
  - **Выход:** `src/network/packets.rs`, `src/network/mod.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты сериализации `PayloadCodec` (`cargo test network::`)
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **2.2** Пакеты обвесов, крафта и чанковой синхронизации gunpack-ов (`GunPackSyncPart`) + регистрация в `r.payload_handlers().registrar("1")`
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/network/packets.rs`, `src/gunpack/net_cache.rs`
  - **Выход:** `src/network/sync_packets.rs`, `src/network/handlers.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и `cargo test network::`
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **2.3** Персистентное состояние предмета `GunItemState` (компоненты предмета Horizon) и рантайм-состояние стрелка `ShooterState` / `ReloadState`
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/gunpack/gun_data.rs`
  - **Выход:** `src/gun_fsm/item_state.rs`, `src/gun_fsm/shooter_state.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты сериализации `GunItemState` (`cargo test gun_fsm::`)
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **2.4** Кэш модификаторов обвесов `AttachmentCacheProperty` (17 модификаторов, формула `addend`/`percent`/`multiplier` + Lua-инлайны)
  - **Вход:** `docs/migration/tacz_architecture.md`, `src/gun_fsm/item_state.rs`, `src/gunpack/item_data.rs`, `src/gunpack/lua_sandbox.rs`
  - **Выход:** `src/gun_fsm/attachment_cache.rs`, `src/gun_fsm/mod.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты агрегации всех 17 модификаторов (`cargo test gun_fsm::attachment_cache`)
  - **Профиль модели:** `Gemini Carbon / Claude`

- [x] **2.5** Ядро FSM стрельбы, доставания и режимов огня (`try_draw`, `try_shoot`, окно `alpha`, `Auto`/`Semi`/`Burst`, `OpenBolt`/`ClosedBolt`/`ManualAction`)
  - **Вход:** `docs/migration/tacz_architecture.md`, `src/gun_fsm/item_state.rs`, `src/gun_fsm/shooter_state.rs`, `src/gun_fsm/attachment_cache.rs`
  - **Выход:** `src/gun_fsm/shoot.rs`, `src/gun_fsm/service.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты инвариантов `draw_cooldown`, `alpha`-окна, RPM/BPM и типов затвора (`cargo test gun_fsm::shoot`)
  - **Профиль модели:** `Gemini Carbon / Claude`

- [x] **2.6** Перезарядка (`Empty`/`Tactical`, `Feeding` -> `Finishing`), затвор (`Bolt`), прицеливание (`Aim`), спринт, нагрев (`Heat`) и ближний бой (`Melee`)
  - **Вход:** `docs/migration/tacz_architecture.md`, `src/gun_fsm/service.rs`, `src/gun_fsm/shooter_state.rs`
  - **Выход:** `src/gun_fsm/reload_bolt.rs`, `src/gun_fsm/aux_actions.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты переходов `Feeding -> Finishing`, `ManualAction` и перегрева (`cargo test gun_fsm::`)
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **2.7** Клиентский перехват ввода (`client_click_input`, `interaction_key_mapping_triggered`, бинды клавиш) и подключение FSM/сети в `src/lib.rs`
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/gun_fsm/service.rs`, `src/network/handlers.rs`, `src/lib.rs`
  - **Выход:** `src/gun_fsm/input.rs`, `src/lib.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и `cargo horizon-mod check`
  - **Профиль модели:** `Gemini Neon Medium`

---

## Фаза 3. Модуль C (`src/ballistics/`)

- [x] **3.1** Сущность пули `KineticBulletEntity`: payload (≤ `65_536` байт), начальный вектор со спредом и физический тик (вода, трение, гравитация, `life`)
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/registry.rs`
  - **Выход:** `src/ballistics/bullet.rs`, `src/ballistics/mod.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты размера payload (≤ `65_536`) и баллистического тика (`cargo test ballistics::`)
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **3.2** Кольцевой буфер лаг-компенсации `HitboxHelper` и детекция хэдшотов (`HeadShotAABB` + дефолтный порог по `eye_height`)
  - **Вход:** `docs/migration/tacz_architecture.md`, `src/ballistics/bullet.rs`
  - **Выход:** `src/ballistics/hitbox_helper.rs`, `src/ballistics/headshot.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты отката хитбоксов по пингу и определения хэдшотов (`cargo test ballistics::`)
  - **Профиль модели:** `Gemini Carbon / Claude`

- [x] **3.3** Пошаговый рейкаст блоков (`level_clip` с пропуском `BULLET_IGNORE_BLOCKS`) и сущностей (`level_ray_trace_entities`) с сортировкой и пробитием `pierce`
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/ballistics/hitbox_helper.rs`, `src/ballistics/headshot.rs`
  - **Выход:** `src/ballistics/raycast.rs`, `src/ballistics/mod.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты сортировки попаданий и декремента `pierce` (`cargo test ballistics::raycast`)
  - **Профиль модели:** `Gemini Carbon / Claude`

- [x] **3.4** Расчёт урона (`damage_adjust`, `head_shot_multiplier`, двухфазный `armor_ignore`), обязательный сброс i-frames (`entity_set_damage_cooldown_time(0)`) и взрывы (`ProjectileExplosion`)
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/ballistics/raycast.rs`
  - **Выход:** `src/ballistics/damage.rs`, `src/ballistics/explosion.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты ступенчатого падения урона, двухфазного AP-урона и сброса i-frames (`cargo test ballistics::`)
  - **Профиль модели:** `Gemini Carbon / Claude`

---

## Фаза 4. Модуль D (`src/client_render/`)

- [x] **4.1** Загрузчик клиентских дисплей-конфигов (`GunDisplay`, `AmmoDisplay`, `AttachmentDisplay`) и парсер Bedrock Geo-моделей (`1.10.0` и `1.12.0+`)
  - **Вход:** `docs/migration/modrinth_reference_matrix.md`, `docs/migration/tacz_architecture.md`, `src/gunpack/jsonc.rs`
  - **Выход:** `src/client_render/display_data.rs`, `src/client_render/bedrock_geo.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты парсинга 327 моделей `1.10.0`/`1.12.0+` и `display/*.json` (`cargo test client_render::`)
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **4.2** Парсер Bedrock-анимаций, проигрыватель `ObjectAnimationRunner` (`easeOutCubic`, `SoundEffectKeyframes`, `ParticleEffectKeyframes`) и клиентская FSM (`GunAnimationStateContext`)
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/client_render/bedrock_geo.rs`, `src/gunpack/lua_sandbox.rs`
  - **Выход:** `src/client_render/animation.rs`, `src/client_render/anim_fsm.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты интерполяции ключевых кадров и переходов состояний (`cargo test client_render::anim`)
  - **Профиль модели:** `Gemini Carbon / Claude`

- [x] **4.3** Рендер 1-го лица (`Hooks::render_hand`, `FunctionalBedrockPart`, компенсация `xBob`/`yBob`, ADS через `SecondOrderDynamics` + `PerlinNoise`)
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/client_render/bedrock_geo.rs`, `src/client_render/anim_fsm.rs`
  - **Выход:** `src/client_render/first_person.rs`, `src/client_render/dynamics.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты `SecondOrderDynamics` (`cargo test client_render::dynamics`)
  - **Профиль модели:** `Gemini Carbon / Claude`

- [x] **4.4** Камера, отдача (сплайны `pitch`/`yaw`), FOV и зум (`compute_fov`, `zoom`, `camera_shake`, `hurt_camera`, `magnificationToFov`)
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/gun_fsm/attachment_cache.rs`
  - **Выход:** `src/client_render/recoil.rs`, `src/client_render/camera.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты сплайнов отдачи и расчёта FOV (`cargo test client_render::`)
  - **Профиль модели:** `Gemini Carbon / Claude`

- [x] **4.5** Мировые эффекты: трассеры (`WorldDrawContext::beam`), дульная вспышка (50 мс), кольцевой буфер гильз (128 шт.) и декали пулевых отверстий (`render_level_stage`)
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/client_render/display_data.rs`
  - **Выход:** `src/client_render/world_effects.rs`, `src/client_render/shells_decals.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты кольцевого буфера гильз и смещения трассера (`cargo test client_render::`)
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **4.6** HUD патронов (`GunHudOverlay`), прицельная сетка и маркеры попадания/хэдшота/убийства (300 мс) через `DrawContext`
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/gun_fsm/item_state.rs`
  - **Выход:** `src/client_render/hud.rs`, `src/client_render/crosshair.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты форматирования `NORMAL`/`PERCENT` и таймера маркеров (`cargo test client_render::`)
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **4.7** Звуковой менеджер (`SoundPlayManager`: лимит звуков, глушитель `silence.distance_addend`, отмена прерываемых звуков, `Hooks::play_sound`)
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/client_render/display_data.rs`
  - **Выход:** `src/client_render/sound.rs`, `src/client_render/mod.rs`
  - **Критерий готовности:** `cargo check --message-format=short` и юнит-тесты расчёта затухания глушителя и отмены звуков (`cargo test client_render::sound`)
  - **Профиль модели:** `Gemini Neon Medium`

- [x] **4.8** PiP-прицелы (`horizon-mod-render` через `[[native.mixin]]`: `world_views` / `world_view_drawn` / `hand_drawn`) и WGSL-шейдер линзы (`scope_lens`: дисторсия, аберрация, виньетка, сетка, термал)
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/modrinth_reference_matrix.md`, `docs/migration/tacz_architecture.md`, `Cargo.toml`, `horizon-mod.toml`
  - **Выход:** `src/client_render/pip_scope.rs`, `src/client_render/scope_shader.wgsl` *(плюс подключение `horizon-mod-render` в `Cargo.toml` и `[[native.mixin]]` в `horizon-mod.toml`)*
  - **Критерий готовности:** `cargo check --message-format=short` и `cargo horizon-mod check`
  - **Профиль модели:** `Gemini Carbon / Claude`

- [x] **4.9** GUI верстака/обвесов (`gun_smith_table` / refit через `ClientHost::queue_payload_to_server`), финальная интеграция Модуля D в `src/lib.rs` и сборка `.hmod`
  - **Вход:** `docs/migration/horizon_sdk_ref.md`, `docs/migration/tacz_architecture.md`, `src/gunpack/recipes.rs`, `src/network/sync_packets.rs`, `src/lib.rs`
  - **Выход:** `src/client_render/workbench_gui.rs`, `src/lib.rs`
  - **Критерий готовности:** `cargo check --message-format=short`, `cargo test` и `cargo horizon-mod build` (проверка размера `.hmod` ≤ `64 MiB`)
  - **Профиль модели:** `Gemini Neon Medium`

---

## Фаза 5. Живая сверка с оригиналом (2026-12-18)

- [x] **5.1** GUI-иконки `slot` (хотбар/инвентарь/креатив) для стволов, патронов, обвесов; креатив-вкладки (бой / ингредиенты); названия из `lang/en_us.json`
- [x] **5.2** Рука от 1-го лица со скином игрока и рукавом; idle-слой под клипами (`shoot`), HUD `%03d` + резерв 0.75x + иконка режима огня
- [x] **5.3** ADS (дебаунс хука `client_click_input`), реальная текстура дульной вспышки, гильзы по `shell` дисплея, трассеры из цвета патрона, следы пуль
- [ ] **5.4** Не сделано: 3D-модели гильз, PiP-прицелы/GUI верстака/обвесов в живую, звуки, сверка поз руки с оригиналом 1:1

## Фаза 6. Паритет с оригиналом (план, 2026-12-18)

- [x] **6.1** Три ствола (`fn_fal`, `hk_mk23`, `spas_12`) не рисовались из-за `"": ""` в `sounds` их display-файлов — теперь пустые звуки пропускаются; тест `every_reference_gun_bakes_a_model` проверяет все 70
- [x] **6.2** Вместо ванильной 2D-иконки в руке рисуется ничего; текстуры-заглушки предметов прозрачные; запечённая модель перепробуется раз в 3 с вместо вечного отказа
- [x] **6.3** Lua-машина состояний анимаций: оригинальные `*_state_machine.lua` (все 70 стволов) запускаются на `piccolo` (`client_render/anim_sm`: `context:*` API, линии треков, blending, ввод draw/shoot/reload/inspect/bolt/idle/walk/run). Не сделано: popShellFrom -> гильзы, ADS-трек по прицелу сверен только визуально
- [x] **6.4** Вспышка и дым `renew`: Molang-вычислитель + движок частиц по `particle_definitions` (позиция кости `muzzle_flash` через зеркальную матрицу позы). Приближения: аддитивное смешивание заменено осветлением текстуры, дым в пространстве вида. Не сделано: `hit_surface_particles` (пыль у попадания)
- [ ] **6.5** Встроенные обвесы (`builtin_attachments`), позы пистолетов, 3D-модель оружия на земле и от третьего лица

## Фаза 7. Функции оригинала (2026-12-18)

- [x] **7.1** Отдельные вкладки креатива (боеприпасы, 6 видов обвесов, 7 видов оружия)
- [x] **7.2** Бесконечные патроны в креативе (резерв `∞`; `creative_player_consume_ammo = true` по умолчанию, магазин расходуется как в оригинале TaCZ 1.2.0)
- [x] **7.3** Настройки в Options → Mods; `config/tacz-common.toml` для выделенного сервера; множитель скорости пули 2.0, как в TaCZ
- [x] **7.4** Экран обвесов (`Z`), обвесы на модели от 1-го лица, прицеливание через установленный прицел, разрядка (`J`, с проверкой `allow_ammo_unload`)
- [x] **7.5** Верстак оружейника: крафт по рецептам пака
- [x] **7.6 (Спринты 1–4)** Реализованы: GPU PiP-прицелы с тепловизором и остывающими тепловыми следами от пуль, `ModelPart`-батчинг, `builtin_attachments` (26 стволов) + `exclusive_attachments` переопределения статов, 3D-модели от 3-го лица для удалённых игроков (`remote_gun_uv_3p`), 3D-звуки (`MAX_CONCURRENT_SOUNDS = 16`), `empty.ogg`, блок мишени `tacz:target` + `target_block_hit_1..7.ogg`, `bullet_ignore.json`, разрушение хрупких блоков (`destroy_glass`), `KillAmountOverlay` (`☠ x 01`...), `hit_marker.png`, 22 `CrosshairType`, 5 HUD-иконок, `text_show` на 4 стволах.
- [ ] **7.7 (Пострелиз)** Второстепенные блоки (`display_case`, `pegboard`, `statue`, `target_minecart`), `InteractKeyTextOverlay`, 5 вспомогательных S2C-пакетов, полная задержка `charging` для револьверов, 3D-модели выброшенных пушек (`ItemEntity`, ограничение Horizon SDK).

## Фаза 8. Финальный рефакторинг и релиз `1.0.0` (2026-12-19)

- [x] **8.1** Установщик стандартного ганпака в 1 клик (`install_default_pack.bat` + `tools/install_default_pack.ps1` с поиском локального `.jar` и фоллбэком на публичный API Modrinth), `README.md`, обновлённая команда `/tacz download_default`
- [x] **8.2** Декомпозиция `ClientRenderState` (`src/client_render/state.rs`: независимая блокировка `HudFeedbackState` на `TaczRuntime::hud_feedback`) и разгрузка `src/lib.rs` (`2094` → `~625` строк; вынесены `src/client_hooks.rs` и `src/net_handlers.rs`)
- [x] **8.3** Zero-Panic аудит продакшн-кода `src/` (устранены все 5 оставшихся `.unwrap()`/`.expect()` вне тестов) и 0 предупреждений компилятора (убрано неиспользуемое поле `random` в `particles.rs`)
- [x] **8.4** Сквозной QA-прогон всех 70 стволов (`src/qa_tests.rs`), `134/134` юнит-тестов, тихая сборка `mod-port/tacz.hmod` (`<= 64 MiB`, `0` вшитых ганпаков) — готово к релизу `1.0.0`
