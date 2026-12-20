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

## 4. Верификация с оригиналом (Modrinth App и `.jar`)
- Все визуальные, анимационные, звуковые и геймплейные изменения обязательно сверять с оригинальным TaCZ через Modrinth App — профиль **«TACZ - references»** (ярлык `C:\Users\admin\Desktop\Modrinth - TACZ - references.lnk`, URI `modrinth://launch/instance/local:e8d42d5a-1495-4789-aead-17cccb9affa5`).
- Проверять положение/ориентацию 3D-модели от 1-го лица, UV-текстуры, скрытие условных костей, переходы анимаций, HUD и иконки предметов в сравнении с референсом, а не «на глаз» по коду.
- При реализации или исправлении любых механик, HUD, звуков, сетевых пакетов и конфигов обязательно предварительно проверять соответствующие ассеты, теги (`data/tacz/tags/`) и классы в оригинальном `.jar` (`C:\Users\admin\AppData\Roaming\ModrinthApp\profiles\NeoForge 1.21.1\mods\tacz-neoforge-1.21.1-1.2.0-hotfix2.jar`) и сверять их с `docs/migration/MISSING_MECHANICS_AUDIT.md`.

## 5. Отчет
- Отметить выполненные задачи `[x]` в `docs/migration/ROADMAP.md`.
- Итог строго в 3–5 строках: ID задач, файлы, статус проверки. Без длинных пояснений.

## 7. Состояние проекта — релиз `1.0.0` (2026-12-19)
Релизная готовность `1.0.0`: выполнены Фазы 1–8 `ROADMAP.md` (включая PiP-оптики + тепловизор + остывающие следы пуль, `ModelPart`-батчинг, `builtin_attachments`/`exclusive_attachments`, 3D-звук, 3-е лицо, `bullet_ignore.json`, `destroy_glass`, Creative ammo economy, `KillAmountOverlay`, `hit_marker.png`, 22 перекрестия, 5 HUD-иконок, `text_show`, `tacz:target` + `target_block_hit_1..7.ogg`, `empty.ogg`, установщик `install_default_pack.bat` / `tools/install_default_pack.ps1`, декомпозиция `ClientRenderState`/`lib.rs`, Zero-Panic, 0 compiler warnings).

**Сборка и запуск (проверено):**
- Тесты: `$env:RUSTUP_TOOLCHAIN=""; cargo +1.99.1-x86_64-pc-windows-gnu test --lib` (`134+` passed, **0 warnings**; ускорение dev-зависимостей задано в `Cargo.toml`: `opt-level = 1`, `incremental = true`, `debug = false`).
- **Тихая сборка и обязательный артефакт после каждой завершённой задачи:** запускать строго `pwsh -NoProfile -WindowStyle Hidden -File tools/build_quiet.ps1` (или `powershell -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File tools/build_quiet.ps1`). Скрипт скрывает дочерние консольные окна (`CreateNoWindow = true`), пишет полный лог в `target/build.log` (выводя только итог или ошибки), собирает нативный билд в профиль `id-0-1-2-test`, упаковывает актуальный `.hmod` (с `CARGO_BUILD_JOBS=<CPU>`, `CARGO_INCREMENTAL=1` и `RUSTFLAGS="-C link-arg=-fuse-ld=lld"`), копирует его в `mod-port/tacz.hmod` и проверяет лимит `≤ 64 MiB` и отсутствие вшитых ганпаков (разрешены только 8 базовых звуков мода).
- *Ограничение `native-build`:* Horizon запрещает `.cargo/config.toml` внутри папки мода (`unexpected package path: .cargo/config.toml`), поэтому флаги `jobs`/`incremental`/`ld.lld` передаются через env в `tools/build_quiet.ps1`.
- *Ограничение `http_get` (песочница):* фоновая загрузка пака `tacz_default_gun` (`~98 MiB`) невозможна через `host.http_get` (лимит `8 MiB`, выключено по умолчанию), поэтому для игроков добавлен безопасный внешний установщик `install_default_pack.bat` (`tools/install_default_pack.ps1`) и команда `/tacz download_default`.
- Нативная сборка копирует только `.rs`/ассеты: **не использовать `include_str!` для `.lua`/`.json`** (см. `anim_sm/prelude.rs`).
- Известная ловушка piccolo: не присваивать `nil` в глобалы/таблицы (паника «all keys must be live») — использовать `false`/`""`.
- Не менять профиль `horizon` пользователя; не публиковать/пушить без явного «да».

**Пострелизный бэклог:** второстепенные блоки (`display_case`, `pegboard`, `statue`, `target_minecart`), `InteractKeyTextOverlay`, 5 вспомогательных S2C-пакетов, полная задержка курка `charging` для револьверов, 3D-модели выброшенных пушек (`ItemEntity`, ограничение Horizon SDK).
