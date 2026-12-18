# Справочная матрица эталонного профиля Modrinth (`TACZ - references`)

Документ зафиксирован на Этапе 2 подготовки к портированию **Timeless & Classics Guns: Zero (TaCZ 1.2.0)** на **Horizon (Minecraft 26.3, Rust)** на основе эталонного профиля Modrinth и справочника [`horizon_sdk_ref.md`](horizon_sdk_ref.md).

> [!NOTE]
> Тяжёлые `.jar` и `.zip`/ресурсные файлы из профиля Modrinth в репозиторий `tacz-horizon` **не копируются**. Ниже зафиксированы пути, метаданные, схемы конфигов и сопоставление механик с Horizon SDK.

---

## 1. Эталонный профиль Modrinth и запуск клиента

- **Лаунчер:** Modrinth App `0.24.2` (`C:\Users\admin\AppData\Local\Modrinth App\Modrinth App.exe`, наличие проверено).
- **Ярлыки на рабочем столе:**
  - Общий ярлык: `C:\Users\admin\Desktop\Modrinth App.lnk` → `C:\Users\admin\AppData\Local\Modrinth App\Modrinth App.exe`
  - Прямой ярлык профиля: `C:\Users\admin\Desktop\Modrinth - TACZ - references.lnk`
    - Target: `C:\Users\admin\AppData\Local\Modrinth App\Modrinth App.exe`
    - Arguments: `modrinth://launch/instance/local:e8d42d5a-1495-4789-aead-17cccb9affa5`
    - WorkingDirectory: `C:\Users\admin\AppData\Local\Modrinth App`
- **Метаданные профиля (`%APPDATA%\ModrinthApp\app.db` → `instances`, `instance_content_sets`):**
  - Имя профиля в UI: `TACZ - references`
  - Instance ID: `local:e8d42d5a-1495-4789-aead-17cccb9affa5`
  - Фактическая директория профиля на диске: `C:\Users\admin\AppData\Roaming\ModrinthApp\profiles\NeoForge 1.21.1` (папка названа по базовому шаблону инстанса, а не по отображаемому имени)
  - Minecraft: `1.21.1` (protocol `767`)
  - Загрузчик: `NeoForge 21.1.268`
  - Эталонное сохранение для тестов: `saves/TACZ - refernces`
  - Конфиги TACZ: `config/tacz-client.toml`, `config/tacz-common.toml`, `config/tacz-pre.toml`, `config/tacz-server.toml`

### Команды запуска эталонного клиента (PowerShell)

Для визуального сравнения анимаций, PiP-прицелов, отдачи и баллистики:

```powershell
# Вариант 1: через ярлык на Desktop
Start-Process "C:\Users\admin\Desktop\Modrinth - TACZ - references.lnk"

# Вариант 2: напрямую через Modrinth App.exe с URI-схемой инстанса
& "C:\Users\admin\AppData\Local\Modrinth App\Modrinth App.exe" "modrinth://launch/instance/local:e8d42d5a-1495-4789-aead-17cccb9affa5"
```

---

## 2. Состав сборки (`mods/` и `tacz/`)

### Моды (`mods/`)

В профиле установлен единственный мод:

| Параметр | Значение |
|---|---|
| Файл | `tacz-neoforge-1.21.1-1.2.0-hotfix2.jar` |
| Размер | `68 563 537` байт (~`65.4 MiB`) |
| SHA-1 | `8237c346cb4c4f5ef34e489d11fca1c4deae0753` |
| Modrinth ID / Version | `SzzJttH8` / `ynVt8gti` |
| `modId` / `version` | `tacz` / `1.2.0-hotfix2` |
| `displayName` | `Timeless & Classics Guns: Zero` |
| Авторы | `Serene Wave Studio | Timeless Squad; NeoForge port contributors: MUKSC/TACZ-1.21.1` |
| Лицензия | `GPL3 / CC BY-NC-ND 4.0` |
| Миксины | `tacz.mixins.json`, `tacz.compat.acceleratedrendering.mixins.json`, `tacz.compat.iris.mixins.json` |

### Gunpack-и (`tacz/`)

- **`tacz_default_gun`** (распакованная директория `tacz/tacz_default_gun/`):
  - Версия пака (`assets/tacz/gunpack_info.json`): `1.1.8` (`2024-06-01`, `TACZ Dev Team`, лицензия `CC BY-NC-ND 4.0`).
  - Источник: экспортирован модом из `/assets/tacz/custom/tacz_default_gun` (запись в `tacz/.export-state.json`, хеш `a6fde0c3cf0f1f5421c56c72cdd63be2`).
  - Сторонние внешние gunpack-и (`.zip` или дополнительные папки) в `tacz/` отсутствуют.

> [!WARNING]
> **Ограничения `MOD-POLICY.md` для порта:**
> 1. Размер оригинального `.jar` (~`65.4 MiB`) превышает лимит архива `.hmod` в реестре `horizon-mods` (`64 MiB`), а ассеты `tacz_default_gun` распространяются под `CC BY-NC-ND 4.0`.
> 2. По политике `MOD-POLICY.md` порт кода должен сохранять `GPL-3.0-only` с указанием апстрима (`MCModderAnchor/TACZ`), а нелицензированные/оригинальные ресурсы из `.jar` нельзя переупаковывать в `.hmod` напрямую — для оригинального jar используется механизм `[[jar]]` / `cargo horizon-mod use-jar` по SHA-512 либо внешние gunpack-пакеты.

---

## 3. Структура JSON-конфигов и ресурсов `tacz_default_gun`

### Манифест и формат файлов

- **`gunpack.meta.json`**:
  - `namespace`: `"tacz"`
  - `dependencies.minecraft`: `"[1.20.1],[1.21.1]"`
  - `overlays.entries`: `[{ "directory": "compat_1_21_1", "minecraft": "[1.21.1]" }]` (перекрывает рецепты `recipe/`, дата-файлы `data/`, достижения `advancement/` и `tacz_loot_injectors/` под 1.21.1).
- **Формат JSONC:** большинство `.json`-файлов gunpack-а содержат строковые `//` и блочные `/* */` комментарии. Парсер конфигурации на Rust обязан очищать комментарии до вызова `serde_json` (или использовать JSONC/JSON5-совместимый парсер).

### Количественная сводка контента

| Категория | Путь в `tacz_default_gun` | Кол-во файлов | Примечание |
|---|---|---:|---|
| Оружие (index) | `data/tacz/index/guns/` | 70 | `rifle` (21), `pistol` (15), `sniper` (9), `shotgun` (7), `smg` (6), `mg` (5), `dmr` (5), `rpg` (2) |
| Оружие (data / display) | `data/tacz/data/guns/`, `assets/tacz/display/guns/` | 70 / 70 | `item_type`: `modern_kinetic` (указан явно у 11, дефолт у 59) |
| Патроны (index / display) | `data/tacz/index/ammo/`, `assets/tacz/display/ammo/` | 25 / 26 | Включая 3D-модель снаряда (`ammo_entity`) и гильз (`shell`) |
| Обвесы (index / data / display) | `data/tacz/index/attachments/`, `data/tacz/data/attachments/`, `assets/tacz/display/attachments/` | 128 / 129 / 130 | `scope` (47), `muzzle` (22), `extended_mag` (18), `stock` (18), `grip` (16), `laser` (7) |
| Адаптеры слотов | `data/tacz/{index,data}/slot_adapters/`, `assets/tacz/display/slot_adapters/` | 6 / 6 / 6 | `riser_pistol_{low,mid,high}`, `riser_rail_{mid,high,unity}` |
| Варианты обвесов | `data/tacz/data/attachment_variants/`, `assets/tacz/display/attachment_variants/` | 1 / 1 | Вариации обвесов |
| Теги совместимости | `data/tacz/tacz_tags/attachments/` | 125 | Включая `allow_attachments/<gun>.json` |
| Блоки (верстаки) | `data/tacz/{index,data}/blocks/`, `assets/tacz/display/blocks/` | 3 / 3 / 3 | `gun_smith_table`, `ammo_workbench`, `attachment_workbench` |
| Рецепты (1.20.1 / 1.21.1) | `data/tacz/recipes/` / `compat_1_21_1/data/tacz/recipe/` | 199 / 199 | Оружие (70), обвесы (104), патроны (25); тип `tacz:gun_smith_table_crafting` |
| Фильтры / лут / ачивки | `recipe_filters/` (1), `tacz_loot_injectors/` (1), `advancement(s)/` (23) | 25 | Regex `whitelist`/`blacklist` |
| Lua-скрипты | `data/tacz/scripts/` (сервер), `assets/tacz/scripts/` (клиент) | 13 / 53 | Логика перезарядки/перегрева/разброса и клиентские FSM |
| Модели (Bedrock Geo) | `assets/tacz/geo_models/{gun,attachment,ammo,ammo_entity,shell,block}` | 135 / 147 / 18 / 2 / 22 / 3 | Всего 327 `.json`-моделей |
| Анимации / позы | `assets/tacz/animations/` (71), `player_animator/` (3), `ads_presets/` (2) | 76 | Ключевые анимации, позы 3-го лица, ADS-пресеты |
| Частицы / текстуры / языки | `particle_definitions/` (2), `textures/` (~969 `.png`), `lang/` (21) | — | Плюс `.ogg`-звуки в `assets/tacz/tacz_sounds/` |

### Схемы основных JSON-конфигов

1. **Оружие (`index` / `data` / `display`, на примере `ak47`):**
   - `index/guns/*.json`: `name`, `display`, `data`, `tooltip`, `type`, `item_type` (`modern_kinetic`), `sort`.
   - `data/guns/*.json`: `allow_ammo_unload`, `ammo`, `ammo_amount`, `extended_mag_ammo_amount`, `script`, `script_param`, `can_crawl`, `can_slide`, `bolt` (`open_bolt` | `closed_bolt` | `manual_action`), `rpm`, `bullet` (`life`, `bullet_amount`, `damage`, `tracer_count_interval`, `extra_damage` → `armor_ignore`, `head_shot_multiplier`, `damage_adjust` по дистанции, `speed`, `gravity`, `knockback`, `pierce`), `fire_sound`, `reload`, `draw_time`, `put_away_time`, `aim_time`, `sprint_time`, `weight`, `movement_speed`, `fire_mode` (`auto` | `semi` | `burst`), `burst_data`, `crawl_recoil_multiplier`, `recoil` (ключевые точки `pitch`/`yaw` во времени), `hurt_bob_tweak_multiplier`, `inaccuracy` (`stand`, `move`, `sneak`, `lie`, `aim`), `melee`, `allow_attachment_types`, `builtin_attachments`.
   - `display/guns/*.json`: `ads_preset`, `model`, `texture`, `lod`, `hud`, `slot`, `ammo_count_style`, `damage_style`, `animation`, `state_machine`, `use_default_animation`, `third_person_animation`, `player_animator_3rd`, `show_crosshair`, `transform`, `muzzle_flash`, `iron_zoom`, `model_fov`, `zoom_model_fov`, `shell`, `ammo`, `sounds`, `offhand_show`, `hotbar_show`, `text_show`, `controllable`.

2. **Патроны (`index` / `display`):**
   - `index/ammo/*.json`: `name`, `display`, `stack_size`, `sort`.
   - `display/ammo/*.json`: `model`, `texture`, `slot`, `entity` (опц., для 3D-снарядов вроде RPG), `shell` (`model`, `texture`), `tracer_color` (RGB hex), `enable_bullet_hole`, `hit_surface_particles`, `transform`.

3. **Обвесы (`index` / `data` / `display`):**
   - `index/attachments/*.json`: `name`, `display`, `data`, `type`, `sort`.
   - `data/attachments/*.json`: `weight`, модификаторы (`ads`, `ads_addend`, `head_shot`, `inaccuracy`, `effective_range`, `recoil` и др. с `addend` / `multiplier` / `percent`), `flash_hider`, `smoke_directions`, `smoke_spread_angle`, `silence` (`distance_addend`, `use_silence_sound`).
   - `display/attachments/*.json`: `slot`, `model`, `texture`, `lod`, `zoom` (массив кратностей), `idle_scope_height_adjust`, `scope` (bool), `fov`, `sounds` (`install`/`uninstall`), `scope_lens` (`distortion`, `aberration`, `edge_width`, `vignette_strength`, `vignette_width`, `tint`, `tint_strength`, `vision_mode`).

4. **Блоки и рецепты (`blocks` / `recipe`):**
   - `data/blocks/*.json`: `filter` (ссылка на `recipe_filters`), `tabs` (список вкладок с `id`, `name`, `icon`).
   - `compat_1_21_1/data/tacz/recipe/**/*.json`: `type: "tacz:gun_smith_table_crafting"`, `materials: [{ "item": { "tag" | "item" }, "count": N }]`, `result: { "type": "gun"|"ammo"|"attachment", "id": "...", "count"?: N, "group"?: "..." }`.

---

## 4. Матрица сопоставления механик TACZ с Horizon SDK

| Механика TACZ | Источник в gunpack / логике | Целевые API Horizon SDK (`horizon_sdk_ref.md`) | Архитектурные заметки и риски |
|---|---|---|---|
| **Предметы оружия, патронов, обвесов и компоненты NBT/DataComponents** | `index/{guns,ammo,attachments}`, `modern_kinetic_gun` | `Hooks::items` (`mod_api::Item::new`), `ItemsRegistrar` (`attach_item_part`, `item_part<P: ItemPart>`, `attach_item_part_tag`, `provide_item_capability`, `register_tooltip_appender`) | Состояние оружия (GunId, патроны в магазине, режим огня, установленные обвесы) хранить в компонентах предмета; кастомные тултипы — через `register_tooltip_appender`. |
| **Снаряды, баллистика, падение урона, пробитие, i-frames** | `data/guns/*.json` → `bullet` (`speed`, `gravity`, `damage_adjust`, `pierce`, `armor_ignore`, `head_shot_multiplier`) | `GeneralTypesRegistrar::declare_general_entity` (`side = "both"`, payload ≤ `65_536` байт), `EntitiesRegistrar`, `LevelsBackend::level_clip`, `level_ray_trace_entities`, `EntitiesBackendMut::entity_hurt`, `entity_set_damage_cooldown_time`, `Hooks::projectile_impact`, `level_explosion_destroy_blocks` | Для скорострельного оружия обязателен сброс/контроль i-frames через `entity_set_damage_cooldown_time`. Потребуется `side = "both"` в `horizon-mod.toml`. |
| **Ввод (стрельба, ADS, перезарядка, смена режима, осмотр, ближний бой)** | Клавиши TaCZ, ЛКМ/ПКМ без ванильного взмаха руки | `KeyMappingsRegistrar::register_key_mapping`, `Hooks::client_click_input` (`ClickInput`), `Hooks::interaction_key_mapping_triggered` (cancellable + `swing_hand`), `Hooks::input_key`, `mouse_button_pre/post`, `ClientInputClientHost` | Блокировать ванильное разрушение/удар при удержании оружия через `client_click_input` и `interaction_key_mapping_triggered`. |
| **Сеть и синхронизация выстрелов / перезарядки / обвесов** | Пакеты клиент ↔ сервер (shoot, reload, aim, fire_mode, refit) | `#[derive(PayloadCodec)]`, `r.payload_handlers().registrar("1")` → `play_to_server_typed`, `play_to_client_typed`, `play_bidirectional_typed`, `ToServer::send`, `ToClient::send` | Схемы payload согласуются автоматически при входе; из GUI-хуков использовать `ClientHost::queue_payload_to_server`. |
| **Камера, отдача (pitch/yaw кривые), FOV, ADS/Zoom и тряска** | `recoil` keyframes, `ads_presets`, `iron_zoom`, `scope.fov`/`zoom`, `hurt_bob_tweak_multiplier` | `Hooks::compute_fov`, `Hooks::compute_fov_modifier`, `Hooks::zoom` (`Zoom { factor, smooth, turn }`), `Hooks::camera_shake`, `Hooks::camera_pose`, `Hooks::camera_roll`, `Hooks::hurt_camera`, `Hooks::calculate_player_turn` | Кривые отдачи из `recoil.pitch`/`yaw` вычисляются на клиенте и применяются через `camera_shake` / `calculate_player_turn`. |
| **Рендер 1-го лица, Bedrock-модели, анимации и клиентская FSM** | `geo_models/`, `animations/*.json`, `assets/tacz/scripts/*.lua`, `player_animator` | `Hooks::render_hand` (`RenderHandEvent`), `Hooks::render_arm`, `register_special_model_renderer`, `register_model_loaders`, `KeyframeAnimation`, `TypedKeyframeAnimation<T>`, `AnimationState`, `Hooks::get_arm_pose`, `Hooks::arm_pose_transform` | Нужен загрузчик Bedrock Geo-моделей и конвертация/интерпретация анимаций + перенос или встроенный раннер клиентских FSM (`assets/tacz/scripts/*.lua`). |
| **PiP-прицелы и оптические эффекты (`scope_lens`)** | `display/attachments/*.json` → `scope: true`, `scope_lens` (`distortion`, `aberration`, `edge_width`, `vignette_*`, `tint`, `vision_mode`) | `horizon-mod-render` (`mod_render` через `[[native.mixin]]`): `world_views` (`WorldViews::push(WorldView::new(...))`), `world_view_drawn` (`color_view`, `depth`), `hand_drawn` | Вторичная камера рендерится нативно через `world_views` / `world_view_drawn`, а дисторсия/хроматическая аберрация/виньетка — WGSL-шейдером в линзе прицела. |
| **Трассеры, дульная вспышка, гильзы, пулевые отверстия, частицы** | `tracer_color`, `muzzle_flash`, `shell`, `enable_bullet_hole`, `hit_surface_particles`, `particle_definitions` | `Hooks::render_level_stage` (`WorldDrawContext`: `beam`, `quads`, `lines`, `draw_instance_group`, `draw_model_instances`), `ClientRenderClientHost::instance_group_*`, `LevelsBackendMut::level_send_particles` | Трассеры — `WorldDrawContext::beam`, декали пулевых отверстий — `quads` / `instance_group` в стадии `AfterOpaqueBlocks` или `AfterTranslucentBlocks`. |
| **HUD патронов, прицельная сетка, иконки и верстак** | `hud`, `slot`, `ammo_count_style`, `show_crosshair`, GUI верстака (`gun_smith_table`) | `register_gui_layers`, `gui_layer_pre`, `gui_layer_draw`, `gui_layer_post`, `render_gui_post`, `DrawContext`, `ClientRenderClientHost::create_dynamic_texture` | Интерактивный GUI верстака и HUD патронов реализуются через `DrawContext` и динамические текстуры при необходимости. |
| **Звуки выстрелов, глушителей и перезарядки** | `tacz_sounds/**/*.ogg`, `fire_sound`, `silence.distance_addend` | `level_play_sound`, `entity_play_sound`, `entity_play_bound_sound`, `player_play_sound`, `player_stop_sound`, `Hooks::play_sound` (`context = "loop"`) | Модификация дальности слышимости глушителя (`distance_addend`) и переключение на `use_silence_sound` реализуются на сервере и в `Hooks::play_sound`. |
| **Серверные скрипты, рецепты и горячая перезагрузка gunpack-ов** | `data/tacz/scripts/*.lua`, `compat_1_21_1/data/tacz/recipe/`, `recipe_filters` | `Hooks::add_client_reload_listeners`, `Hooks::add_server_reload_listeners`, `Hooks::client_resources_reloaded`, `SettingSpec` | Нужен общий загрузчик gunpack-ов (JSONC + оверлеи по версии), кастомная таблица рецептов `gun_smith_table_crafting` и решение для серверных Lua-скриптов (`xmag_reload_logic`, `sp_heat`, дробовики). |

---

## 5. Выводы для перехода к Этапу 3

1. Эталонный профиль `TACZ - references` полностью локализован: фактическая папка — `NeoForge 1.21.1`, версия мода — `tacz 1.2.0-hotfix2`, базовый пак — `tacz_default_gun 1.1.8`, команда запуска через `Modrinth App.exe` проверена.
2. Покрытие ключевых систем TACZ возможностями **Horizon SDK** (`mod_api` + `mod_render`) подтверждено для всех 11 функциональных областей, включая PiP-прицелы (`world_views` / `world_view_drawn`), i-frames (`entity_set_damage_cooldown_time`), отменяемый ввод (`client_click_input`) и типизированные payload-ы.
3. Главные инженерные задачи для Этапа 3 (проектирование архитектуры и структуры крейта):
   - Парсер JSONC-конфигов и оверлеев gunpack-ов (`gunpack.meta.json`).
   - Стратегия исполнения клиентских и серверных Lua-скриптов (13 серверных + 53 клиентских в базовом паке) — встроенный Lua-рантайм (например, `mlua`) vs Rust-реализация стандартных FSM.
   - Загрузчик Bedrock Geo-моделей и анимаций в `mod_render` / `mod_api`.
   - Соблюдение `MOD-POLICY.md` (лимит `64 MiB` и разделение кода `GPL-3.0-only` от ассетов `CC BY-NC-ND 4.0`).
