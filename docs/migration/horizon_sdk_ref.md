# Справочник Horizon Mod SDK (`tacz-horizon`)

Краткий технический справочник по API движка Horizon (Minecraft: Java Edition 26.3 на Rust) для портирования **TaCZ 1.2.0**.

---

## 1. SDK, манифест и политика `horizon-mods` (`MOD-POLICY.md`)

- **Целевая сборка SDK:**
  - Игра: `26.3`
  - Horizon commit: `7ec3f5b46c2cd06bff377e8080bffef3e7edff19` (Nightly `2026-12-13`, `package_format = 6`, `content_api = "0.2"`, Rust `1.99.1`)
  - Mixins rev: `e59da9094f0c2fdda6c627fe9eff22dec6a906f0`
  - Примечание: для проверки в реестре `horizon-mods` `.github/horizon-rev` может указывать на `11cd4438f756aa5ed1fb90802dfde0cf7a9e38be`.
- **Зависимости Cargo:**
  - Обязательный путь: `horizon-mod-api = { path = ".horizon/sdk/api/crates/horizon-mod-api" }` (имя библиотеки — `mod_api`). Иные источники (`git`, версия с crates.io, другой path) отклоняются с ошибкой `E_SDK_SOURCE`.
  - Низкоуровневый рендер (только native): `horizon-mod-render` (библиотека `mod_render`, `wgpu 31.0.1`, `glam 0.30`).
  - Не добавлять `rust-toolchain.toml` — тулчейн контролируется SDK.
- **Правила `horizon-mod.toml`:**
  - Единственный источник `id` (`[a-z0-9_]{1,64}`) и `version` (поля `[package]` в `Cargo.toml` не задают идентичность мода).
  - Указывается либо `[native]`, либо `[wasm]`, но никогда оба вместе.
  - Неизвестные поля в манифесте отклоняются. `[[inject]]` удалён — использовать типизированные `Hooks` или `[[native.mixin]]`, `[[native.loop]]`, `[[native.bridge]]`, `[[native.module]]`.
  - `side = "both"` обязателен для регистрации `GeneralEntityType` и двусторонних сетевых payload-ов.
  - `capabilities = ["registries"]` обязателен для нативных модов с регистрацией контента.
- **Правила `MOD-POLICY.md` для портов:**
  - Сохранять лицензию оригинала (`GPL-3.0-only`), указывать авторов и ссылку на апстрим (`MCModderAnchor/TACZ`).
  - Запрещено распространять таблицы/ассеты Mojang или нелицензированные ресурсы (для оригинальных jar-файлов используется `[[jar]]` / `cargo horizon-mod use-jar` по SHA-512).
  - Запрещён скрытый доступ к сети/ФС и функции читов/обхода античита.
  - Лимит архива `.hmod` в реестре: `64 MiB`.
- **CLI-команды:**
  - `cargo horizon-mod check` — загрузка и проверка подписи `.horizon/sdk/`, валидация манифеста и `Cargo.toml`.
  - `cargo horizon-mod build` — упаковка `target/horizon-mod/<id>.hmod`.
  - `cargo check --message-format=short` — быстрая проверка компиляции.

---

## 2. Точка входа, жизненный цикл и иерархия `Host`

- **Точка входа:** макрос `#[mod_api::horizon_mod]` на единственной реализации `impl Hooks for TaczMod` в корне крейта (`src/lib.rs`). Подписывает мод только на те методы `Hooks`, которые явно реализованы.
- **Иерархия Host (разделение по сторонам на уровне типов):**
  - `Host` — базовый доступ к общим сервисам.
  - `ServerHost` — серверный мир, модификация сущностей/блоков, отправка пакетов игрокам.
  - `ClientHost` — клиентский ввод, камера, рендер-ресурсы, отправка payload-ов на сервер.
  - `LevelHost` — доступ к уровню/чанкам.
- **Управление потоком выполнения:** `Flow::Continue` / `Flow::Cancel` для отменяемых событий (`cancellable = true`).
- **Ключевые хуки жизненного цикла и тиков:**
  - Регистрация: `register(&self, r: &mut dyn Registrar)`
  - Инициализация клиента: `client_setup`
  - Тики клиента/сервера/уровня/сущностей: `client_tick_pre`, `client_tick_post`, `server_tick`, `level_tick_pre`, `level_tick_post`, `entity_tick_pre`, `entity_tick_post`
  - Перезагрузка ресурсов/датапаков: `client_resources_reloaded`, `add_client_reload_listeners`, `add_server_reload_listeners`

---

## 3. Регистрация предметов, сущностей, биндов и настроек

### Предметы (`Items`)
- Декларация в коде: `Hooks::items` (`ItemsEvent`, `mod_api::Item::new(id, template)` — `max_stack_size`, `rarity`, `components`, `crafting_remainder`) или JSON `data/<ns>/horizon/item/<path>.json`.
- Поведение и capabilities (`ItemsRegistrar` внутри `Hooks::register`):
  - `item_key(&mut self, id: &str) -> ItemKey`
  - `attach_item_part` / `item_part<P: ItemPart>(&mut self, item: ItemKey, part: P)`
  - `attach_item_part_tag(&mut self, tag: &str, kind: &'static str, part: Arc<dyn ItemPart>)`
  - `provide_item_capability` / `register_tooltip_appender`

### Сущности (`GeneralEntityType`, только `side = "both"`)
- Регистрация типа в `GeneralTypesRegistrar`:
  ```rust
  fn declare_general_entity(
      &mut self,
      path: &str,
      category: GeneralEntityCategory,
      width: f64,
      height: f64,
      save_policy: GeneralSavePolicy,
      summonable: bool,
      tracking_chunks: i32,
      update_interval: i32,
      payload_version: u16,
      required_features: &[&str],
  ) -> Result<(), GeneralEntityRegistrationError>;
  ```
  - Лимит payload одной сущности: `65_536` байт (`PAYLOAD_LIMIT`).
- Поведение (`EntitiesRegistrar`): `attach_entity_part` / `entity_part<P: EntityPart>`, `entity_part_with_state`, `provide_entity_capability`, `request_entity_tick_each(&mut self, entity: &str)`.

### Клавиши, настройки и позы рук
- Бинды: `KeyMappingsRegistrar::register_key_mapping(&mut self, mapping: KeyRegistration)`
- Настройки мода: `SettingSpec::range(...)`, `SettingSpec::toggle(...)`
- Позы рук игрока: `arm_poses` (`Hooks::get_arm_pose`, `Hooks::arm_pose_transform`)

---

## 4. Хуки рендера, камеры, анимаций и HUD

### От первого лица и модели
- `Hooks::render_hand` (`RenderHandEvent`, client, cancellable): вызывается до рендера руки/предмета. Стек поз в view-space рук (`+x` вправо, `+y` вверх, `-z` в экран). Позволяет сдвинуть/отменить ванильный рендер и рисовать примитивы (`native_draw_cube`, `native_draw_quad`, `native_draw_block`, `native_draw_item`).
- `Hooks::render_arm`, `Hooks::render_first_person_body`
- Регистрация моделей/слоёв/пайплайнов: `register_special_model_renderer`, `register_item_models`, `register_model_loaders`, `register_layer_definitions`, `register_entity_renderers`, `register_entity_layers`, `register_render_pipelines`.

### Стадии рендера мира
- `Hooks::render_level_stage` (`RenderLevelStage`: `AfterSky`, `AfterOpaqueBlocks`, `AfterTranslucentBlocks`, `AfterWeather`, `AfterLevel`) с `WorldDrawContext`:
  - `lines(&mut self, lines: &[WorldLine])`
  - `quads(&mut self, quads: &[WorldQuad])`
  - `beam(&mut self, beam: &WorldBeam)`
  - `text(&mut self, text: &WorldText)`
  - `draw_instance_group(group)`, `draw_model_instances(...)`, `pipeline_quads(...)`

### Камера, FOV, Zoom и отдача
- FOV и зум: `Hooks::compute_fov` (1..=179 град.), `Hooks::compute_fov_modifier`, `Hooks::zoom` (`Zoom { factor, smooth, turn }`).
- Камера и тряска: `Hooks::camera_pose`, `Hooks::camera_roll`, `Hooks::camera_shake` (аддитивные pitch/yaw/roll в градусах + смещение по right/up/back камеры), `Hooks::hurt_camera`, `Hooks::calculate_player_turn`.

### HUD и динамические текстуры
- Слои GUI: `register_gui_layers`, `gui_layer_pre`, `gui_layer_draw`, `gui_layer_post`, `render_gui_post`.
- `DrawContext`: `size()`, `fill(rect, argb)`, `quad(points, argb)`, `sprite(name, src, dst, tint)`, `text(text, at, argb, shadow)`, `item_stack(stack, at, size)`, `gui_paint(draws)`, `push_clip`/`pop_clip`, `push_translation`/`translate`/`pop_translation`.
- `ClientRenderClientHost`: `create_dynamic_texture`, `update_dynamic_texture`, `free_dynamic_texture`, `dynamic_texture_budget`, `instance_group_write`, `instance_group_set_len`, `instance_group_set_transform`, `instance_group_destroy`.

### Ключевые анимации (`mod_api`)
- `AnimationTarget::{Position, Rotation, Scale, Registered(u16)}`
- `Interpolation::{Linear, CatmullRom, Registered(u16)}`
- `KeyframeAnimation`, `TypedKeyframeAnimation<T>`, `AnimationState` (`start`, `start_if_stopped`, `animate_when`, `stop`, `time_in_millis`).

### Низкоуровневый WGPU рендер (`horizon-mod-render` / `mod_render`, через `[[native.mixin]]`)
- `render_needs(needs: &mut RenderNeeds)` — запрос `entity_spans` / `world_depth`.
- `world_drawn(world: &mut WorldDrawn<'_>)` — доступ к `device`, `queue`, `encoder`, `color`/`color_view`, `depth`, `view_proj`, `jittered`, `camera`, `atlas`, `look`.
- `hand_drawn(hand: &mut HandDrawn<'_>)` — постобработка/отрисовка поверх пасса руки (`device`, `queue`, `encoder`, `color_view`, `hand`, `view_proj`, `camera`, `atlas`).
- **Рендер вторичных камер (для PiP-прицелов):** `world_views(views: &mut WorldViews<'_>)` (`WorldViews::push(WorldView::new(id, camera, yaw, pitch, fov_degrees, size))`) и `world_view_drawn(view: &mut WorldViewDrawn<'_>)` (выдаёт `color_view` и `depth` отрендеренного вида).

---

## 5. Сетевые пакеты и типизированные Payload-ы

### Типизированные Payload-ы (`#[derive(PayloadCodec)]`)
- Регистрация в `Hooks::register` через `r.payload_handlers().registrar("1")`:
  - `play_to_server_typed::<T>(PayloadId, handler) -> ToServer<T>`
  - `play_to_client_typed::<T>(PayloadId, handler) -> ToClient<T>`
  - `play_bidirectional_typed::<T>(...) -> (ToServer<T>, ToClient<T>)`
  - Опции `.optional()`, `.executes_on(...)`; схема структуры автоматически согласуется по отпечатку при входе.
- Отправка:
  - Клиент -> Сервер: `ToServer::send(client_host, &value)`
  - Сервер -> Игрок: `ToClient::send(server_host, player, &value)`
  - Ответ из обработчика: `token.reply(cx, &value)`
- Контекст обработчика:
  - `IPayloadHandler::handle(&self, payload: PayloadBytes, context: &mut dyn IPayloadContext) -> Result<(), PayloadHandleError>`
  - `IPayloadContext`: `player()`, `flow()`, `protocol()`, `server_host()`, `client_host()`, `reply()`, `disconnect()`, `enqueue_work()`.
- Raw-методы хоста:
  - `ClientHost::send_payload_to_server(&mut self, id, bytes)`
  - `ClientHost::queue_payload_to_server(&self, id, bytes)` (безопасно из `&dyn ClientHost`, например из GUI-хуков)
  - `ServerHost::send_payload_to_players(&mut self, players, id, bytes)` / `PlayerRef::send_payload(...)`

### Сырые Play-пакеты
- Хуки: `Hooks::serverbound_packet`, `Hooks::serverbound_packet_body`, `Hooks::server_packet`.
- Отправка: `ServerHost::player_send_packet(player, ClientboundPlayPacket::new(id, body))`.

---

## 6. Обработка ввода (Клавиатура, мышь, клики, контроллер)

- **Хуки ввода:**
  - `input_key`, `key_mapping_pre`, `mouse_button_pre`, `mouse_button_post`, `mouse_scrolling`
  - `client_click_input` (`ClickInput`: `miss_time`, `right_click_delay`, `use_delay`, `attack_clicks`, `use_clicks`, `attack_down`, `use_down`)
  - `interaction_key_mapping_triggered` (cancellable + флаг `swing_hand`)
  - `movement_input`, `controller_move`, `controller_look`
- **`ClientInputClientHost`:**
  - `is_down(&self, mod_id: &str, id: &str) -> bool`
  - `consume_click(&mut self, mod_id: &str, id: &str) -> bool`
  - `playing(&self) -> bool`
  - `mapping(&self, name: &str) -> Result<Option<KeyMapping>, TextFormError>`
  - `set_mapping_down(&mut self, key: &str, down: bool) -> Result<(), MappingError>`
  - `click_mapping(&mut self, key: &str) -> Result<(), MappingError>`
  - `claim_items(&mut self, mod_id: &str, ids: &[String])`, `poll(&mut self, mod_id: &str) -> Vec<ModEvent>`, `cursor(&self) -> [f32; 2]`

---

## 7. Звук и аудио

- **Воспроизведение с сервера/уровня:**
  - `LevelsBackendMut::level_play_sound(&mut self, level: LevelRef, sound: &str, at: [f64; 3], source: SoundSource, volume: f32, pitch: f32) -> bool`
  - `EntitiesBackendMut::entity_play_sound(&mut self, entity: EntityRef, sound: &str, volume: f32, pitch: f32) -> bool`
  - `EntitiesBackendMut::entity_play_bound_sound(&mut self, entity: EntityRef, sound: &str, source: SoundSource, volume: f32, pitch: f32) -> bool`
  - `PlayersBackendMut::player_play_sound(&mut self, player: PlayerRef, sound: &str, source: SoundSource, volume: f32, pitch: f32) -> bool`
  - `PlayersBackendMut::player_stop_sound(&mut self, player: PlayerRef, sound: Option<&str>, source: Option<SoundSource>) -> bool`
- **Клиентские звуковые хуки** (`context = "loop"`, без заимствования `Host` внутри звукового движка):
  - `Hooks::play_sound` (`PlaySoundEvent`: `starting: bool`, `instance`, изменение `sound` — volume, pitch, position, source, identifier, looping, attenuation, relative или `None` для отмены).
  - `Hooks::play_sound_source`, `Hooks::play_streaming_source`, `Hooks::sound_engine_load`.

---

## 8. Примитивы мира, рейкастинга и урона (для баллистики и FSM)

- **Рейкаст и поиск сущностей (`LevelsBackend`):**
  - `level_clip(&self, level: LevelRef, from: [f64; 3], to: [f64; 3], blocks: ClipBlock, fluids: ClipFluid) -> Option<ClipHit>`
  - `level_ray_trace_entities(&self, level: LevelRef, from: [f64; 3], to: [f64; 3], margin: f64, exclude: Option<EntityRef>) -> Option<Vec<EntityRayHit>>`
  - `level_entities_in(&self, level: LevelRef, min: [f64; 3], max: [f64; 3]) -> Option<Vec<EntityRef>>`
- **Параметры сущностей и урон (`EntitiesBackend` / `EntitiesBackendMut` / `LevelsBackendMut`):**
  - `entity_bounding_box(&self, entity: EntityRef) -> Option<[[f64; 3]; 2]>`
  - `entity_eye_position(&self, entity: EntityRef) -> Option<[f64; 3]>`
  - `entity_rotation(&self, entity: EntityRef) -> Option<[f32; 2]>`
  - `entity_hurt(&mut self, entity: EntityRef, damage_type: &str, amount: f32, direct: Option<EntityRef>, causing: Option<EntityRef>) -> Option<bool>`
  - `entity_damage_cooldown_time` / `entity_set_damage_cooldown_time` (контроль i-frames для скорострельного оружия)
  - `level_spawn_entity`, `level_send_particles`, `level_explosion_destroy_blocks`
  - Хуки урона/снарядов: `Hooks::projectile_impact` (server, cancellable, требует `hears_projectile_impacts`), `Hooks::living_damage_pre`, `Hooks::living_damage_post`.
