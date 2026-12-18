# AGENTS.md — `tacz-horizon`

Порт TaCZ 1.2.0 -> Horizon (Rust 2024, `GPL-3.0-only`). Gunpack-и внешние (`<gamedir>/tacz/`), не вшивать в `.hmod` (≤ `64 MiB`).

## 1. Старт
- Читать только `AGENTS.md`, `docs/migration/ROADMAP.md` и файлы из «Вход»/«Выход» задачи.
- Никакого поиска и сканирования по всему проекту.

## 2. Пакетирование
- Выполнять все запрошенные задачи подряд в одной сессии без остановок, пока окно контекста `< 45%`.
- При `>= 45%` — закрыть текущую пачку и остановиться.

## 3. Компиляция
- Написать все файлы пачки, затем запустить `cargo check --message-format=short` ОДИН раз в конце (и тесты задачи, если указаны).
- Исправить ошибки, если есть.

## 4. Верификация с оригиналом (Modrinth App)
- Все визуальные, анимационные, звуковые и геймплейные изменения обязательно сверять с оригинальным TaCZ через Modrinth App — профиль **«TACZ - references»** (ярлык `C:\Users\admin\Desktop\Modrinth - TACZ - references.lnk`, URI `modrinth://launch/instance/local:e8d42d5a-1495-4789-aead-17cccb9affa5`).
- Проверять положение/ориентацию 3D-модели от 1-го лица, UV-текстуры, скрытие условных костей, переходы анимаций, HUD и иконки предметов в сравнении с референсом, а не «на глаз» по коду.

## 5. Отчет
- Отметить выполненные задачи `[x]` в `docs/migration/ROADMAP.md`.
- Итог строго в 3–5 строках: ID задач, файлы, статус проверки. Без длинных пояснений.

## 7. Передача работы (Antigravity), состояние на 2026-12-18
Правила: ничего «сырого» — каждое изменение проверять в живой игре и сверять с оригиналом (раздел 4); после каждой задачи спросить пользователя, что дальше. Отвечать по-русски, коротко.

**Сборка и запуск (проверено):**
- Тесты: `$env:RUSTUP_TOOLCHAIN=""; cargo +1.99.1-x86_64-pc-windows-gnu test --lib` (должно быть 84+ passed).
- Сборка в профиль: `& "C:\Users\admin\AppData\Local\Programs\Horizon Launcher\horizon-launcher.exe" native-build . --instance id-0-1-2-test --trust-native-code` (~40 c). Новая версия попадает в `%APPDATA%\horizon-launcher\versions\native-7ec3f5b-*`.
- Нативная сборка копирует только `.rs`/ассеты: **не использовать `include_str!` для `.lua`/`.json`** (так упала сборка, см. `anim_sm/prelude.rs`).
- Тест-клиент без окна: `tools/start-test-client.sh <имя папки версии>` (нужны пути из этого файла; `--offscreen`), управление `tools/ctl.sh` (`horizon-ctl`: `command`, `select N`, `mouse left down|up`, `key r tap`, `look yaw pitch`, `screenshot путь.png`, `wait тики`, `quit`). Выдать ствол: `command give @s tacz:modern_kinetic_gun[minecraft:custom_data={GunId:"tacz:ak47"}]`. Список стволов: `tools/guns.txt`.
- Оригинал: ярлык «Modrinth - TACZ - references», мир «TACZ - refernces»; кадры через F2 (папка screenshots профиля), `/item replace entity @s weapon.mainhand with ...` (тот же синтаксис custom_data). Патроны: `/give @s tacz:ammo[minecraft:custom_data={AmmoId:"tacz:762x39"}] 64`, затем R.
- Не менять профиль `horizon` пользователя; не публиковать/пушить без явного «да».

**Сделано:** фазы 1–6.4 ROADMAP (иконки slot, рука со скином, HUD, Lua-машина анимаций `client_render/anim_sm` на оригинальных `*_state_machine.lua`, частицы вспышки/дыма `particles.rs`+`molang.rs`, гильзы из кости `shell`, пыль попаданий `DustPool`).
**Известные недочёты / дальше по порядку:**
1. Пыль у попадания (`hit_surface_particles`) не подтверждена визуально (кадры ctl запаздывают, жизнь 0.4 с) — проверить записью экрана.
2. Позы пистолетов (мелкие/далёкие, руки «V») — сверить с оригиналом.
3. Встроенные обвесы `builtin_attachments` (26 стволов, напр. оптика AUG), `exclusive_attachments`.
4. Модель оружия на земле и от 3-го лица (сейчас невидима).
5. Недоделки: аддитивное смешивание вспышки (приближено), дым в пространстве камеры, `popShellFrom` → гильзы, поля `charging`/`can_slide`/`allow_ammo_unload`, баллистика вживую vs оригинал, звуки.
6. Известные ловушки piccolo: не присваивать `nil` в глобалы/таблицы (паника «all keys must be live») — использовать `false`/`""`.
