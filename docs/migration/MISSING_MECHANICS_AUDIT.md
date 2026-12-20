# Инвентаризация недостающих механик TaCZ 1.2.0 vs `tacz-horizon`

Источник сверки: оригинальный архив `C:\Users\admin\AppData\Roaming\ModrinthApp\profiles\NeoForge 1.21.1\mods\tacz-neoforge-1.21.1-1.2.0-hotfix2.jar` (`6153` записей) и ганпак `tacz_default_gun` (`70` стволов).

> [!NOTE]
> В системе отсутствует `javap`, поэтому классы `.jar` проверены через Python `zipfile` + извлечение строк/дескрипторов константного пула, а JSON/ассеты разобраны напрямую.

---

## 1. HUD, GUI, прицелы и текстуры

### 1.1. Оверлеи и киллстрик (`KillAmountOverlay`)
- **`com/tacz/guns/client/gui/overlay/KillAmountOverlay` — ОТСУТСТВУЕТ**
  - В оригинале рендерит текстовый баннер над хотбаром через `Font` + `PoseStack` (Unicode-череп `☠` `U+2620` и счётчик серии фрагов `x2`, `x3`..., без отдельной PNG-текстуры).
  - Управляющие настройки оригинала: `KILL_AMOUNT_ENABLE`, `KILL_AMOUNT_DURATION_SECOND`, поля `killTimestamp`, `killAmount`, `colorCount`, `alpha`.
  - В порте (`src/client_render/crosshair.rs` / `hud.rs`) обрабатывается только `HitMarkerState` (крестик попадания/убийства), а серии фрагов и нижнего баннера нет.
- **Прочие оверлеи оригинала:**
  - `GunHudOverlay` — частично (процедурный рендер).
  - `HeatBarOverlay` — процедурный; оригинальные текстуры не подключены.
  - `InteractKeyTextOverlay` — отсутствует (`DISABLE_INTERACT_HUD_TEXT`, теги `interact_key/{whitelist,blacklist}.json`).
  - `DisplayCaseLockHintOverlay` — отсутствует (блок витрины ещё не портирован).

### 1.2. Неиспользуемые текстуры `assets/tacz/textures/`
- **HUD (`textures/hud/`, 5 файлов — сейчас рисуются процедурно в `src/client_render/hud.rs`):**
  - `fire_mode_auto.png`, `fire_mode_burst.png`, `fire_mode_semi.png`
  - `heat_bar.png`, `heat_base.png`
- **Прицелы и хитмаркеры (`textures/crosshair/`, 23 файла — в `src/client_render/crosshair.rs` используются только процедурные полосы):**
  - `hit/hit_marker.png` (оригинальный спрайт хитмаркера)
  - 22 настраиваемых прицела `CrosshairType`: `circle_1..3.png`, `cross_1..6.png`, `dot_1.png`, `empty.png`, `line_1..3.png`, `square_1..6.png`, `trident_1..2.png` (`RenderConfig.CROSSHAIR_TYPE`).
- **GUI (`textures/gui/`, 7 файлов):**
  - `creative_pack_all.png`, `gun_smith_table.png`, `gun_smith_table_side.png`, `refit_slot.png`, `refit_slot_icons.png`, `refit_turn_page.png`, `refit_unload.png`.
- **Блоки и сущности (не все портированы):**
  - `display_case_all.png` (+ `_n`/`_s`) — витрина.
  - `pegboard*.png`, `peg_board_cornor*.png`, `glow_pegboard*.png` (+ `_grayscale`, `_n`, `_s`) — настенные панели.
  - `statue.png` (+ `_n`/`_s`) — статуя.
  - `target_minecart.png` (+ `_n`/`_s`) — мишень-вагонетка.
  - `entity/basic_bullet.png`, `entity/beam.png`, `painting/blood_strike_1.png`.
  - *Примечание:* сами 3D-верстаки и хранилища патронов в мире уже отрисовываются через `BlockEntityPart` в `src/client_render/bench.rs`, а вот 3D-модели выброшенных пушек (`ItemEntity`) отсутствуют (ограничение текущего Horizon SDK: `register_special_model_renderer` работает только с resource-моделями, не с сырыми `ModelPart`).

---

## 2. Физика пуль, дальность снайперок и взаимодействие с миром

### 2.1. Почему снайперки теряют регистрацию урона на большой дистанции
Проверено по `m107_data.json` (`life: 1.1`, `speed: 400`, `gravity: 0.15`, `friction: 0.03`) и `ai_awp_data.json` (`life: 0.9`, `speed: 575`, `gravity: 0.15`, `friction: 0.015`) совместно с `src/config.rs:72` (`BULLET_SPEED` по умолчанию `2.0`) и `src/runtime.rs:618-685`:
- При `speed = 400` и `BULLET_SPEED = 2.0` шаг пули за 1 тик (`1/20 с`) составляет **`40` блоков/тик** (у `ai_awp` — **`57.5` блоков/тик**). За время жизни (`22` / `18` тиков) пуля пролетает до ~`700–900` блоков.
- В `src/runtime.rs:640` вызов `b.level.entities_in(host, min, max)` и `b.level.clip(...)` (`src/runtime.rs:902-905`) работает **только в пределах загруженных чанков**; за границей entity simulation distance мобы не возвращаются, а `clip` возвращает `None`.
- В `src/runtime.rs:647` вместо настоящего `EntityRef::id()` в `RaycastEntityCandidate.entity_id` передаётся временный индекс `ents.len() as i64`, из-за чего `ServerMessageGunHurt.entity_id` и `attacker_id` не совпадают с реальными ID сущностей на клиенте.
- Дополнительно в `src/runtime.rs:634` на каждый тик каждой пули вызывается `format!("{:?}", f.fluid).to_ascii_lowercase().contains("water")` (лишняя аллокация строки).
- В `src/ballistics/raycast.rs` нет проверки `BlockRayTrace` на проход сквозь игнорируемые блоки.

### 2.2. Простреливаемые и разрушаемые блоки (`BlockRayTrace` / `AmmoConfig`)
- **`data/tacz/tags/block/bullet_ignore.json` — ОТСУТСТВУЕТ в порте:**
  - Содержит `minecraft:iron_bars`, `#minecraft:fences`, `#minecraft:fence_gates`, `#minecraft:leaves`.
  - В `src/runtime.rs:905` используется обычный `ClipBlock::Collider` — пули застревают в решётках, заборах, калитках и листве.
- **`AmmoConfig` (хрупкие блоки и пробитие) — ОТСУТСТВУЕТ в порте:**
  - `PassThroughBlocks` — блоки/теги, сквозь которые пуля пролетает.
  - `DestroyGlass` — разрушение хрупких блоков без дропа (стёкла, стеклянные панели, цветочные горшки и др.).
  - `DestroyBlocks` (`DEFAULT_DESTROY_BLOCKS`) и `DestroyBlockHardnessThreshold` (по умолчанию `1.0`; стекло `0.3`, неразрушимые блоки с `< 0` никогда не ломаются).
  - `IgniteBlock` (`ignite_block`) — в `runtime.rs` есть только `ignite_entity`.
  - `AmmoHitBlockEvent` и теги типов урона/целей:
    - `data/tacz/tags/entity_type/use_magic_damage_on.json` (`enderman`)
    - `data/tacz/tags/entity_type/use_void_damage_on.json`
    - `data/tacz/tags/entity_type/pretend_melee_damage_on.json`
    - `data/tacz/tags/entity_type/thermal_imaging/{whitelist,blacklist}.json` (`armor_stand`)
    - `data/tacz/tags/item/gun_pegboard/{whitelist,blacklist}.json`

---

## 3. Режимы игры и механики `GunData`

| Механика / поле | Оригинал TaCZ 1.2.0 | Статус в `tacz-horizon` |
|---|---|---|
| **Creative Mode: расход патронов** | `GunConfig.CreativePlayerConsumeAmmo` по умолчанию **`true`** (магазин тратится при стрельбе, бесконечным остаётся резерв при перезарядке) | `src/config.rs:61` `CREATIVE_CONSUMES_AMMO` по умолчанию **`false`**, и `TaczRuntime::top_up` (`src/runtime.rs:143-147`) держит магазин постоянно полным. Нужен пересмотр дефолта и разделение «бесконечный резерв» vs «бесконечный магазин». |
| **Патрон в патроннике (`30+1`)** | `has_bullet_in_barrel` + тактическая перезарядка оставляет +1 патрон | Реализовано в `gun_fsm` (`item.has_bullet_in_barrel`, `env.bullet_in_barrel`). Проверить крайние случаи open-bolt и Creative. |
| **`builtin_attachments` (`26` из `70` стволов)** | Предустановленные обвесы (напр., оптика AUG) | Не доделано — требуется инициализация и защита от снятия. |
| **`exclusive_attachments` (`32` из `70` стволов)** | Ограничение совместимости обвесов на конкретный ствол | Требуется сверка/фильтрация в `workshop` и UI обвесов. |
| **`can_slide` (`30` из `70` стволов)** | Поле `GunData.can_slide` + `context:shouldSlide()` в Lua | Поле парсится (`src/gunpack/gun_data.rs:159`), но `env.slide` не заполнялось -> **чинится в Спринте 2**. |
| **`charging` (`4` ствола: `rhino357`, `taurus500`, `taurus943`, у `ak47` закомментировано)** | Задержка выстрела / взвод курка + `context:isCharging()` | Поле `charging` отсутствует в `GunData`; `env.charging` не заполнялось -> **временный триггер `env.charging` подключается в Спринте 2**, полный парсинг `charging` (delay/charge_progress) нужен для револьверов. |
| **`allow_ammo_unload` (`69` из `70` стволов)** | Разрешение разрядки магазина | Поле парсится (`src/gunpack/gun_data.rs:151`), пакет `ClientMessageUnloadGun` подключён к `self.unload_ammo`. |
| **`popShellFrom(idx)` (14 Lua state machine)** | Синхронный вылет гильзы из `shell` / `shell1` / `shell2` | Вызов уже подключён (`src/lib.rs:1243-1293`), в Спринте 2 проверяется синхронность по кадрам и фолбэк. |

---

## 4. Сетевые пакеты (`com/tacz/guns/network/message/`)

### 4.1. C2S (`21` класс в оригинале)
- **Реализованы в `src/network/packets.rs` и `src/network/sync_packets.rs` (`19` из `21`):**
  `PlayerShoot`, `PlayerReloadGun`, `PlayerCancelReload`, `PlayerAim`, `PlayerBoltGun`, `PlayerDrawGun`, `PlayerFireSelect`, `PlayerMelee`, `PlayerZoom`, `PlayerCrawl`, `PlayerUnloadGun`, `RefitGun`, `UnloadAttachment`, `InstallVirtualAttachment`, `SetAttachmentVariant`, `LaserColor`, `Craft`, `SyncBaseTimestamp`, а также объединённый `ClientMessageStorage` (заменяет `AmmoStorageClick` и `AmmoStorageInteract`).
- **Отсутствуют (`1` + разделение `Storage`):**
  - `ClientMessageSetSlotAdapter` — адаптер слотов обвесов.
  - Раздельные `ClientMessageAmmoStorageClick` / `ClientMessageAmmoStorageInteract` (покрываются единым `ClientMessageStorage`, при необходимости проверить паритет операций).

### 4.2. S2C (`11` классов в оригинале)
- **Реализованы (`6`):**
  `BulletHitBlock`, `Craft`, `RefreshRefitScreen`, `Sound`, `SyncBaseTimestamp`, `SyncGunPack` (как `GunPackSyncPart`).
  *(Дополнительно в порте есть `GunFire`, `GunReload`, `GunDraw`, `GunBolt`, `GunFireSelect`, `GunMelee`, `GunHurt`, `GunKill`.)*
- **Отсутствуют (`5`):**
  - `ServerMessageAmmoStorageContents` — синхронизация содержимого ящиков с патронами.
  - `ServerMessageGunUnload` — подтверждение/анимация разрядки оружия.
  - `ServerMessageLevelUp` — уведомление о повышении уровня / прогрессе.
  - `ServerMessageSwapItem` — обмен предметов (напр. при верстаке / обвесах).
  - `ServerMessageUpdateEntityData` — синхронизация кастомных данных сущности (для 3-го лица / состояния прицеливания и перезарядки других игроков).

---

## 5. Звуки (`SoundPlayManager` и ассеты `.jar`)

- В оригинале (`assets/tacz/sounds/`):
  - `sounds/gun/empty.ogg` (сухой щелчок).
  - `sounds/block/target_block_hit/target_block_hit_1..7.ogg` (7 вариантов звона мишени — не подключены).
- `SoundPlayManager.class`:
  - `FIRST_PERSON_ANIMATION_SOUND_TRACKING` + `EntityTrackingGunSoundInstance` (трекинг позиции звука за игроком).
  - `DEFAULT_SOUND_CONCURRENCY_LIMIT` / `limitConcurrentGunSound` — лимит одновременных звуков.
  - В порте (`src/client_render/sound.rs`): ранее все звуки игрались через `SoundPlay::ui(...)` без лимита `MAX_CONCURRENT_SOUNDS`, а `ServerMessageSound.entity_id` отправлялся как `0` (`src/runtime.rs:365`) -> **перевод на `SoundPlay::at(...)` + `MAX_CONCURRENT_SOUNDS` выполняется в Спринте 2**.
