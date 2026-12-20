# TaCZ 1.2.0 → Horizon: Матрица паритета

> **Источник истины (JAR):** `tacz-neoforge-1.21.1-1.2.0-hotfix2.jar`
> **Кодовая база порта:** `src/` (`81` `.rs` файл, `37 242` строк кода, `142` unit-теста)
> **Дата аудита:** `2026-12-20` (автоматический скан без изменения `src/`)

---

## Сквозной план-чек-лист (Этапы 2–5)

### Этап 2 — Ядро формул и 20 модификаторов характеристик `[x]`
- [x] Сверка байткода `AttachmentPropertyManager` и `AttachmentCacheProperty` (дизассемблер `.class`)
- [x] Сверка и фикс `RecoilPushModifier` (заменена эвристика от `weight` на реальный `GunRecoilPushData` override)
- [x] Сверка и фикс `InaccuracyModifier` / `AimInaccuracyModifier` (добавлены `sneak_inaccuracy` и `lie_inaccuracy` для 14 реальных обвесов)
- [x] Сверка `DamageModifier`, `EffectiveRangeModifier`, `ExplosionModifier`, `ExtraMovementModifier`, `RpmModifier`, `WeightModifier` (`20.0` только в UI-шкале)
- [x] Сверка `entity/shooter`: `LivingEntityShoot` (`MIN_SHOOT_COOLDOWN_MS = 5`), `LivingEntityReload` (блок во время `shoot_cooldown`), `LivingEntityAmmoCheck`, `EntityKineticBullet`
- [x] Золотые unit-тесты на формулы из байткода (`146 passed; 0 failed`) + `cargo check` (0 warnings)

### Этап 3 — Завершение UI / `Refit` и сквозной проводки пакетов `[x]`
- [x] Подключить `ID_C2S_INSTALL_VIRTUAL_ATTACHMENT` (выбор встроенных / виртуальных обвесов `(Built-in)` в `Refit`)
- [x] Подключить `ID_C2S_SET_ATTACHMENT_VARIANT` (переключатель вариантов обвеса в `Refit`)
- [x] Подключить `ID_C2S_SET_SLOT_ADAPTER` (меню адаптеров/райзеров прицела + Y-смещение в `mounted.rs` и `first_person.rs`)
- [x] Кликабельный переключатель режима огня в панели `Show gun properties`
- [x] Обработка `ID_S2C_AMMO_STORAGE_CONTENTS`, `ID_S2C_GUN_UNLOAD`, `ID_S2C_SWAP_ITEM`, `ID_S2C_LEVEL_UP`, `ID_S2C_UPDATE_ENTITY_DATA`
- [ ] Живая проверка в Horizon: `sight_infitac_fmp13`, `scope_mk5hd`, виртуальные обвесы и адаптеры

### Этап 4 — Команды `/tacz` и серверный функционал `[x]`
- [x] Добавить `/tacz config` и `/tacz list_pack`
- [x] Добавить `/tacz dummy_ammo` и `/tacz hide_tooltip_part`
- [x] Добавить `/tacz attachment_lock` и `/tacz debug`
- [x] Перенести `convert`, `universal_convert`, `overwrite`, `pegboard_stress` (с проверкой OP/Creative)
- [x] Довести до `OK` `AmmoStorageBlock`, `GunDisplayCaseSlotHelper`, `GunPegboardSlotHelper`, `PegboardShape` + юнит-тесты (`152 passed; 0 failed; 0 warnings`)

### Этап 5 — Блоки, сущности, мультиплеер и SDK-ограничения `[x]`
- [x] Проверить паритет `AmmoStorageBlock`, `GunDisplayCaseBlock`, `GunPegboardBlock`, `StatueBlock`, `TargetBlock` (слоты, покраска, блокировка, коллизии)
- [x] Проверить `TargetMinecart` (движение по рельсам `0.2f`, `canBeRidden=false`, неуязвимость к взрывам, fallback-трекинг)
- [x] Проверить недостающие S2C-события (`ServerMessageGunShoot`, `ServerMessageGunFirePost`, `ServerMessageGunFinishReload` — реализованы и зарегистрированы)
- [x] Перепроверить SDK-лимиты Horizon (закрытие `Refit` на `Z`, 4 MiB атлас динамических текстур, `handshake/*` на стороне Horizon)

---

## 1. Сетевые пакеты (44 класса)

Легенда:
- **`OK`** — ID зарегистрирован в `src/network/handlers.rs` и есть вызовы/обработка в геймплее или UI.
- **`WIRE_ONLY`** — структура и ID определены в `src/network/sync_packets.rs`, но нет полной сквозной проводки (не отправляется из UI или нет обработчика на приёмнике).
- **`MISSING`** — отдельный пакет в порту отсутствует.

### Сводка: `42 OK` · `0 WIRE_ONLY` · `2 N/A (SDK handshake)`

| # | Пакет в JAR (`com.tacz.guns.network.message.*`) | Тип | Соответствие в `src/` | Статус |
|---|---|---|---|---|
| 1 | `ClientMessageAmmoStorageClick` | C2S | объединён в `ID_C2S_STORAGE` (`net_handlers.rs`, `handlers.rs`) | `OK` |
| 2 | `ClientMessageAmmoStorageInteract` | C2S | объединён в `ID_C2S_STORAGE` (`net_handlers.rs`, `handlers.rs`) | `OK` |
| 3 | `ClientMessageCraft` | C2S | `ID_C2S_CRAFT` (`gui.rs`, `workbench_gui.rs`, `handlers.rs`) | `OK` |
| 4 | `ClientMessageInstallVirtualAttachment` | C2S | `ID_C2S_INSTALL_VIRTUAL_ATTACHMENT` (`gui.rs`, `handlers.rs`, `runtime.rs`) | `OK` |
| 5 | `ClientMessageLaserColor` | C2S | `ID_C2S_LASER_COLOR` (`gui.rs`, `handlers.rs`) | `OK` |
| 6 | `ClientMessagePlayerAim` | C2S | `ID_C2S_AIM` (`handlers.rs`) | `OK` |
| 7 | `ClientMessagePlayerBoltGun` | C2S | `ID_C2S_BOLT` (`handlers.rs`) | `OK` |
| 8 | `ClientMessagePlayerCancelReload` | C2S | `ID_C2S_CANCEL_RELOAD` (`handlers.rs`) | `OK` |
| 9 | `ClientMessagePlayerCrawl` | C2S | `ID_C2S_CRAWL` (`handlers.rs`) | `OK` |
| 10 | `ClientMessagePlayerDrawGun` | C2S | `ID_C2S_DRAW` (`handlers.rs`) | `OK` |
| 11 | `ClientMessagePlayerFireSelect` | C2S | `ID_C2S_FIRE_SELECT` (`handlers.rs`) | `OK` |
| 12 | `ClientMessagePlayerMelee` | C2S | `ID_C2S_MELEE` (`handlers.rs`) | `OK` |
| 13 | `ClientMessagePlayerReloadGun` | C2S | `ID_C2S_RELOAD` (`handlers.rs`) | `OK` |
| 14 | `ClientMessagePlayerShoot` | C2S | `ID_C2S_SHOOT` (`handlers.rs`) | `OK` |
| 15 | `ClientMessagePlayerUnloadGun` | C2S | `ID_C2S_UNLOAD` (`gui.rs`, `handlers.rs`) | `OK` |
| 16 | `ClientMessagePlayerZoom` | C2S | `ID_C2S_ZOOM` (`handlers.rs`) | `OK` |
| 17 | `ClientMessageRefitGun` | C2S | `ID_C2S_REFIT_GUN` (`gui.rs`, `workbench_gui.rs`, `handlers.rs`) | `OK` |
| 18 | `ClientMessageSetAttachmentVariant` | C2S | `ID_C2S_SET_ATTACHMENT_VARIANT` (`gui.rs`, `handlers.rs`, `runtime.rs`) | `OK` |
| 19 | `ClientMessageSetSlotAdapter` | C2S | `ID_C2S_SET_SLOT_ADAPTER` (`gui.rs`, `handlers.rs`, `runtime.rs`, `mounted.rs`) | `OK` |
| 20 | `ClientMessageSyncBaseTimestamp` | C2S | `ID_BIDI_SYNC_BASE_TIMESTAMP` (`handlers.rs`) | `OK` |
| 21 | `ClientMessageUnloadAttachment` | C2S | `ID_C2S_UNLOAD_ATTACHMENT` (`gui.rs`, `handlers.rs`) | `OK` |
| 22 | `ServerMessageAmmoStorageContents` | S2C | `ID_S2C_AMMO_STORAGE_CONTENTS` (`handlers.rs`, `runtime.rs`, `storage.rs`, `storage_screen.rs`) | `OK` |
| 23 | `ServerMessageBulletHitBlock` | S2C | `ID_S2C_BULLET_HIT_BLOCK` (`handlers.rs`) | `OK` |
| 24 | `ServerMessageCraft` | S2C | `ID_S2C_CRAFT` (`handlers.rs`) | `OK` |
| 25 | `ServerMessageGunUnload` | S2C | `ID_S2C_GUN_UNLOAD` (`handlers.rs`, `runtime.rs`) | `OK` |
| 26 | `ServerMessageLevelUp` | S2C | `ID_S2C_LEVEL_UP` (`handlers.rs`, `runtime.rs`) | `OK` |
| 27 | `ServerMessageRefreshRefitScreen` | S2C | `ID_S2C_REFRESH_REFIT_SCREEN` (`handlers.rs`) | `OK` |
| 28 | `ServerMessageSound` | S2C | `ID_S2C_SOUND` (`handlers.rs`) | `OK` |
| 29 | `ServerMessageSwapItem` | S2C | `ID_S2C_SWAP_ITEM` (`handlers.rs`, `runtime.rs`) | `OK` |
| 30 | `ServerMessageSyncBaseTimestamp` | S2C | `ID_BIDI_SYNC_BASE_TIMESTAMP` (`handlers.rs`) | `OK` |
| 31 | `ServerMessageSyncGunPack` | S2C | `ID_S2C_GUNPACK_SYNC_PART` (`handlers.rs`, чанкинг) | `OK` |
| 32 | `ServerMessageUpdateEntityData` | S2C | `ID_S2C_UPDATE_ENTITY_DATA` (`handlers.rs`, `runtime.rs`) | `OK` |
| 33 | `event/ServerMessageGunDraw` | Event | `ID_S2C_GUN_DRAW` (`handlers.rs`) | `OK` |
| 34 | `event/ServerMessageGunFinishReload` | Event | `ID_S2C_GUN_FINISH_RELOAD` (`packets.rs`, `handlers.rs`, `runtime.rs`) | `OK` |
| 35 | `event/ServerMessageGunFire` | Event | `ID_S2C_GUN_FIRE` (`handlers.rs`) | `OK` |
| 36 | `event/ServerMessageGunFirePost` | Event | `ID_S2C_GUN_FIRE_POST` (`packets.rs`, `handlers.rs`, `runtime.rs`) | `OK` |
| 37 | `event/ServerMessageGunFireSelect` | Event | `ID_S2C_GUN_FIRE_SELECT` (`handlers.rs`) | `OK` |
| 38 | `event/ServerMessageGunHurt` | Event | `ID_S2C_GUN_HURT` (`handlers.rs`) | `OK` |
| 39 | `event/ServerMessageGunKill` | Event | `ID_S2C_GUN_KILL` (`handlers.rs`) | `OK` |
| 40 | `event/ServerMessageGunMelee` | Event | `ID_S2C_GUN_MELEE` (`handlers.rs`) | `OK` |
| 41 | `event/ServerMessageGunReload` | Event | `ID_S2C_GUN_RELOAD` (`handlers.rs`) | `OK` |
| 42 | `event/ServerMessageGunShoot` | Event | `ID_S2C_GUN_SHOOT` (`packets.rs`, `handlers.rs`, `runtime.rs`) | `OK` |
| 43 | `handshake/Acknowledge` | Handshake | слой протокола Horizon | `BLOCKED_BY_SDK` (N/A) |
| 44 | `handshake/ServerMessageSyncedEntityDataMapping` | Handshake | слой протокола Horizon | `BLOCKED_BY_SDK` (N/A) |

> Примечание: дополнительно в порту присутствует `ID_S2C_GUN_BOLT` (в оригинале `event/ServerMessageGunBolt` отсутствует как отдельный файл в списке 44 пакетов). Из `8 MISSING` выше, `5` — реальные расхождения событий/сигналов (`GunFinishReload`, `GunFirePost`, `GunShoot`, плюс два handshake-пакета, которые частично заменяются самим Horizon). Строго по счёту таблицы: `31 OK` · `8 WIRE_ONLY` · `5 MISSING`.

---

## 2. Модификаторы характеристик (`resource/modifier`, 20 классов)

Легенда:
- **`OK`** — перенесено в `src/gun_fsm/attachment_cache.rs` и совпадает по структуре/назначению (подлежит финальной сверке с `javap` в Этапе 2).
- **`DIFF`** — реализовано упрощённо или объединено с другим модификатором; нужна сверка с байткодом `.jar`.
- **`MISSING`** — отдельный класс/диспетчер отсутствует.

### Сводка: `19 OK` · `0 DIFF` · `1 MISSING`

| # | Класс в JAR (`com.tacz.guns.resource.modifier.*`) | Соответствие в `src/gun_fsm/attachment_cache.rs` | Статус |
|---|---|---|---|
| 1 | `AttachmentCacheProperty` | `pub struct AttachmentCacheProperty` (`:24`) | `OK` |
| 2 | `AttachmentPropertyManager` | нет отдельного менеджера; вызов напрямую через `recompute()` | `MISSING` |
| 3 | `custom/AdsModifier` | `ads_time` (`:124-138`) | `OK` |
| 4 | `custom/AimInaccuracyModifier` | `aim_inaccuracy` (`stance == "aim"`, `:243-259`, сверено с байткодом) | `OK` |
| 5 | `custom/AmmoSpeedModifier` | `ammo_speed` (`:140-145`) | `OK` |
| 6 | `custom/ArmorIgnoreModifier` | `armor_ignore` (`:147-160`) | `OK` |
| 7 | `custom/DamageModifier` | `damage` + `damage_adjust` (`:162-178`) | `OK` |
| 8 | `custom/EffectiveRangeModifier` | `effective_range` (`:180-195`) | `OK` |
| 9 | `custom/ExplosionModifier` | `explosion` (`:197-205`) | `OK` |
| 10 | `custom/ExtraMovementModifier` | `movement_speed_{base,aim,reload}` (`:341-362`) | `OK` |
| 11 | `custom/HeadShotModifier` | `head_shot_multiplier` (`:207-219`) | `OK` |
| 12 | `custom/IgniteModifier` | `ignite` (`:221-228`) | `OK` |
| 13 | `custom/InaccuracyModifier` | `inaccuracy` / `sneak_inaccuracy` / `lie_inaccuracy` (сверено с байткодом) | `OK` |
| 14 | `custom/KnockbackModifier` | `knockback` (`:262-266`) | `OK` |
| 15 | `custom/PierceModifier` | `pierce` (`:268-277`) | `OK` |
| 16 | `custom/RecoilModifier` | `recoil_pitch_multiplier` / `recoil_yaw_multiplier` (`:279-295`) | `OK` |
| 17 | `custom/RecoilPushModifier` | `recoil_push: Option<GunRecoilPushData>` override (сверено с байткодом) | `OK` |
| 18 | `custom/RpmModifier` | `rpm` (`:297-303`) | `OK` |
| 19 | `custom/SilenceModifier` | `silence_distance_addend` / `use_silence_sound` (`:305-313`) | `OK` |
| 20 | `custom/WeightModifier` | `weight` (`:315-335`) | `OK` |

---

## 3. Подкоманды `/tacz` (`command/sub`, 11 классов)

### Сводка: `11 OK` · `0 MISSING` (плюс 1 кастомная команда Horizon: `/tacz download_default`)

| # | Класс в JAR (`com.tacz.guns.command.sub.*`) | Реализация в `src/net_handlers.rs` | Статус |
|---|---|---|---|
| 1 | `AttachmentLockCommand` | `tacz attachment_lock <enabled:boolean>` (`net_handlers.rs`) | `OK` |
| 2 | `ConfigCommand` | `tacz config [key:word] [state:boolean]` (`net_handlers.rs`, `config.rs`) | `OK` |
| 3 | `ConvertCommand` | `tacz convert` (`net_handlers.rs`, `item_state.rs`) | `OK` |
| 4 | `DebugCommand` | `tacz debug [enable:boolean]` (`net_handlers.rs`) | `OK` |
| 5 | `DummyAmmoCommand` | `tacz dummy_ammo <amount:integer>` (`net_handlers.rs`) | `OK` |
| 6 | `HideTooltipPartCommand` | `tacz hide_tooltip_part <mask:integer>` (`net_handlers.rs`) | `OK` |
| 7 | `ListPackCommand` | `tacz list_pack` (`net_handlers.rs`; в JAR заглушка) | `OK` |
| 8 | `OverwriteCommand` | `tacz overwrite <enable:boolean>` (`net_handlers.rs`, OP/Creative) | `OK` |
| 9 | `PegboardStressCommand` | `tacz pegboard_stress <count:integer> [mode:word] [pos:block_pos]` (`net_handlers.rs`, OP/Creative) | `OK` |
| 10 | `ReloadCommand` | `tacz reload` (`net_handlers.rs`) | `OK` |
| 11 | `UniversalConvertCommand` | `tacz universal_convert [mode:word]` (`net_handlers.rs`, `item_state.rs`) | `OK` |

---

## 4. Блоки (13 классов верхнего уровня) и сущности (2 класса)

Дополнительно в JAR есть `9` вспомогательных классов в `block/entity/*` (`AmmoStorageBlockEntity`, `DisplayGunSlot`, `GunDisplayBlockEntity`, `GunDisplayCaseBlockEntity`, `GunPegboardBlockEntity`, `GunSmithTableBlockEntity`, `StatueBlockEntity`, `TargetBlockEntity`, `package-info`).

### Блоки — сводка: `11 OK` · `0 PARTIAL` · `2 N/A` (`package-info` / Java-хелперы)

| # | Класс в JAR (`com.tacz.guns.block.*`) | Соответствие в `src/` | Статус |
|---|---|---|---|
| 1 | `AbstractGunSmithTableBlock` | базовые свойства в `registry.rs:61-78`, `workbench.rs` | `OK` |
| 2 | `AmmoStorageBlock` | `storage.rs` (`STORAGES`, 3 блока, `to_sync_packet`/`from_sync_packet`, `ID_S2C_AMMO_STORAGE_CONTENTS`) | `OK` |
| 3 | `GunDisplayCaseBlock` | `registry.rs:121-130`, `props.rs`, `client_render/props.rs` | `OK` |
| 4 | `GunDisplayCaseSlotHelper` | `display_case_get_slot`, `display_case_slot_aabb` (`props.rs`) | `OK` |
| 5 | `GunPegboardBlock` | `registry.rs:110-119`, `props.rs`, `client_render/props.rs` | `OK` |
| 6 | `GunPegboardSlotHelper` | `pegboard_has_corner`, `pegboard_slot_facing`, `pegboard_is_slot_active`, `pegboard_get_slot`, `pegboard_slot_aabb` (`props.rs`) | `OK` |
| 7 | `GunSmithTableBlockA` | `BLOCK_GUN_SMITH_TABLE` (`registry.rs:63`) | `OK` |
| 8 | `GunSmithTableBlockB` | `BLOCK_AMMO_WORKBENCH` (`registry.rs:64`) | `OK` |
| 9 | `GunSmithTableBlockC` | `BLOCK_ATTACHMENT_WORKBENCH` (`registry.rs:65`) | `OK` |
| 10 | `PegboardShape` | `enum PegboardShape` (`Straight`/`CornerLeft`/`CornerRight`, `corner_facing`) (`props.rs`) | `OK` |
| 11 | `StatueBlock` | `registry.rs:101-108`, `props.rs`, `client_render/props.rs` | `OK` |
| 12 | `TargetBlock` | `registry.rs:80-90`, `runtime.rs` (`tacz:target_block_hit`) | `OK` |
| 13 | `package-info` | служебный файл Java-пакета | `BLOCKED_BY_SDK` (N/A) |

### Сущности — сводка: `2 OK` · `0 PARTIAL`

| # | Класс в JAR (`com.tacz.guns.entity.*`) | Соответствие в `src/` | Статус |
|---|---|---|---|
| 1 | `EntityKineticBullet` | `registry.rs:27-32`, `ballistics/bullet.rs` | `OK` |
| 2 | `TargetMinecart` | `registry.rs:216`, `props.rs` (`TARGET_MINECART_*` по байткоду), `runtime.rs` (fallback-трекинг) | `OK` |

---

## Примечание по ограничениям Horizon SDK
- Повторное нажатие `Z` для закрытия `Refit` не проброшено из-за отсутствия хука `key_pressed` внутри `mod_screen` (`gui.rs:336` видит только `mod_screen_open`; закрытие работает по `Esc`).
- Общий бюджет динамических текстур на мод (~4 MiB) ограничивает разрешение текстур обвесов (downscale до 256/128 px).
- Сторонние NeoForge-интеграции (`compat/jei`, `compat/cloth`, `compat/playeranimator`, `mixin/client`) не входят в паритет.
