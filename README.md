# TaCZ Horizon (`tacz-horizon`) — Alpha

[English](#english) | [Русский](#русский)

![License: GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-blue.svg)
![Status: Alpha](https://img.shields.io/badge/status-Alpha-orange.svg)
![Horizon: 7ec3f5b](https://img.shields.io/badge/Horizon-nightly--2026--12--13%20(7ec3f5b)-purple.svg)

---

## English

> [!WARNING]
> **Alpha Release (`v0.1.0-alpha`)** — This project is an early, work-in-progress unofficial native Rust port of **Timeless and Classics Zero (TaCZ 1.2.0)** for the **Horizon** voxel engine. Expect bugs, visual quirks, and incomplete parity with the original Java mod.
>
> **Maintenance Status:** Active feature development is discontinued. Reported bugs in Issues will still be fixed when possible. Licensed under `GPL-3.0-only` — community forks are welcome.

### Screenshots

#### Desert Eagle (Gold)
| Inspect | Firing & Shell Ejection |
| :---: | :---: |
| ![Desert Eagle Inspect](docs/screenshots/deagle_inspect.jpg) | ![Desert Eagle Fire](docs/screenshots/deagle_fire.jpg) |

#### AWM
| Magazine Reload | Inspect & Optics |
| :---: | :---: |
| ![AWM Reload](docs/screenshots/awm_reload.jpg) | ![AWM Inspect](docs/screenshots/awm_inspect.jpg) |

#### AKM
| Inspect | Magazine View |
| :---: | :---: |
| ![AKM Inspect](docs/screenshots/akm_inspect.jpg) | ![AKM Reload](docs/screenshots/akm_reload.jpg) |

### Installation (Single `.hmod` File)

Only **one file (`tacz.hmod`)** is needed:

1. Download **`tacz.hmod`** from the [Releases](../../releases) page.
2. Add `tacz.hmod` to your Horizon instance (**Horizon Nightly `2026-12-13` / `7ec3f5b`**).
3. Click **Build and play** in Horizon Launcher.
4. **Automatic default gunpack setup:** On first launch, `tacz.hmod` automatically installs the official **`tacz_default_gun`** gunpack into `<instance>/tacz/tacz_default_gun/` (reusing a local TaCZ 1.2.0 `.jar` if found in Modrinth/CurseForge/Downloads, or downloading it from the official Modrinth API). No external scripts or manual extraction are required.
5. **Custom gunpacks:** Drop any compatible TaCZ gunpack folder or `.zip` into `<instance>/tacz/` and run `/tacz reload` (and `F3+T` for icons).

> [!NOTE]
> If you launch offline for the first time before `tacz_default_gun` is installed, you can trigger the built-in installer later with `/tacz download_default` once you have an internet connection.

### Features (Alpha)

- **Runtime Gunpack Loader:** Loads unpacked gunpack folders and `.zip` archives (with overlay priority and fault-tolerant JSONC parsing) from `<instance>/tacz/`. Zero external gunpacks are bundled inside `tacz.hmod`.
- **Weapon Mechanics:** Closed-bolt `30+1` chambering, semi/burst/full-auto fire modes, manual bolt cycling, weapon overheating, `builtin_attachments` & `exclusive_attachments` stat overrides, Creative mode (`creative_player_consume_ammo`, infinite reserve `∞`), ammo unloading, gun/ammo/attachment workbenches, and ammo storage crates.
- **Ballistics & World Interaction:** Sub-segment projectile raycasting, pass-through materials (`iron_bars`, fences, leaves), fragile block shattering (glass, panes, pots, ice), two-phase `armor_ignore` damage, explosives, and `tacz:target` blocks with hit sounds.
- **Rendering, Optics & Audio:** Bedrock model batching, GPU Picture-in-Picture (PiP) scopes (including night-vision and thermal imaging modes), weapon-body `text_show` ammo counters, 3rd-person weapon rendering, 3D positional audio, 22 crosshair reticles, HUD fire-mode/heat indicators, hit markers, and kill counter overlay.

### Controls & Commands

| Input / Command | Action |
| :--- | :--- |
| `LMB` / `RMB` | Shoot / Aim Down Sights (ADS) |
| `R` | Reload |
| `B` | Switch fire mode |
| `H` | Inspect weapon |
| `Z` | Open attachment refit screen |
| `V` | Melee |
| `/tacz download_default` | Manually trigger built-in default gunpack installer |
| `/tacz reload` | Hot-reload gunpacks from `<instance>/tacz/` |
| `/tacz list_pack` | List loaded gunpacks and item counts |

### Known Alpha Limitations

- **Pinned Horizon version:** Currently targets **Horizon Nightly `2026-12-13` (`7ec3f5b`)**. Newer Horizon builds (`2026-12-20`+) will be supported once upstream Horizon's release pin for `horizon-mixins` is updated.
- **Work-in-progress parity:** Some animations, camera transitions, optics edge cases, and secondary UI/world details are still being refined toward 1:1 parity with TaCZ 1.2.0.

### Development & Building from Source

```powershell
# Run unit tests
$env:RUSTUP_TOOLCHAIN = ""
cargo +1.99.1-x86_64-pc-windows-gnu test --lib
```

### Credits & License

- **Original Mod:** [Timeless and Classics Zero (TaCZ)](https://github.com/MCModderAnchor/TACZ) by **MCModderAnchor** (code: `GPL-3.0`; artwork/assets: [CC BY-NC-ND 4.0](https://creativecommons.org/licenses/by-nc-nd/4.0/)). Not affiliated with or endorsed by the original TaCZ team.
- **Horizon Port:** **sivorytks**, with AI assistance from **Claude (Anthropic)** and **Gemini (Google)**.
- **Licenses:** Code under [GPL-3.0-only](LICENSE); bundled upstream TaCZ base assets under [CC BY-NC-ND 4.0](https://creativecommons.org/licenses/by-nc-nd/4.0/) (see [NOTICE](NOTICE)).

---

## Русский

[Наверх / English](#english)

> [!WARNING]
> **Alpha-релиз (`v0.1.0-alpha`)** — это ранний неофициальный нативный Rust-порт **Timeless and Classics Zero (TaCZ 1.2.0)** для воксельного движка **Horizon**. В текущей версии много багов, визуальных шероховатостей и неполное соответствие оригинальному Java-моду.
>
> **Статус поддержки:** активная разработка новых функций прекращена. При обнаружении багов — пишите в Issues, по возможности они будут исправляться. Исходный код открыт по лицензии `GPL-3.0-only`, приветствуются форки и доработки от сообщества.

### Установка (один файл `.hmod`)

Нужен всего **один файл (`tacz.hmod`)**:

1. Скачайте **`tacz.hmod`** со страницы [Releases](../../releases).
2. Добавьте `tacz.hmod` в ваш инстанс Horizon (**Horizon Nightly `2026-12-13` / `7ec3f5b`**).
3. Нажмите **Build and play** в Horizon Launcher.
4. **Автоматическая установка стандартного ганпака:** при первом запуске `tacz.hmod` сам установит официальный ганпак **`tacz_default_gun`** в `<инстанс>/tacz/tacz_default_gun/` (возьмёт локальный `.jar` TaCZ 1.2.0 из Modrinth/CurseForge/Downloads, если он уже есть на ПК, или скачает его через официальный Modrinth API). Внешние скрипты и ручная распаковка не требуются.
5. **Сторонние ганпаки:** положите совместимую папку или `.zip`-архив ганпака TaCZ в `<инстанс>/tacz/` и выполните `/tacz reload` (и `F3+T` для обновления иконок).

> [!NOTE]
> Если первый запуск произошёл без интернета, можно запустить встроенный установщик позже командой `/tacz download_default`.

### Возможности (Alpha)

- **Загрузчик ганпаков в рантайме:** загружает распакованные папки и `.zip`-архивы (с поддержкой оверлеев и отказоустойчивым JSONC-парсером) из `<инстанс>/tacz/`. В сам `tacz.hmod` внешние ганпаки не вшиты.
- **Оружейные механики:** закрытый затвор `30+1` с патроном в патроннике, одиночный/очередь/автоматический режимы огня, ручное передёргивание затвора, перегрев ствола, `builtin_attachments` и `exclusive_attachments`, режим Creative (`creative_player_consume_ammo`, бесконечный запас `∞`), разрядка, верстаки оружия/патронов/обвесов и ящики хранения боеприпасов.
- **Баллистика и взаимодействие с миром:** пошаговый рейкаст снарядов, прострел проницаемых блоков (`iron_bars`, заборы, листва), разрушение хрупких блоков (стекло, панели, горшки, лёд), двухфазный урон с `armor_ignore`, взрывчатые боеприпасы и мишени `tacz:target` со звуками попадания.
- **Рендер, оптика и звук:** батчинг Bedrock-моделей, GPU Picture-in-Picture (PiP) прицелы (включая ПНВ и тепловизор), счётчики патронов `text_show` на корпусе оружия, рендер оружия от третьего лица, 3D-позиционный звук, 22 вида прицельных сеток, индикаторы режима огня/перегрева на HUD, хитмаркеры и счётчик убийств.

### Управление и команды

| Клавиша / команда | Действие |
| :--- | :--- |
| `ЛКМ` / `ПКМ` | Выстрел / Прицеливание (ADS) |
| `R` | Перезарядка |
| `B` | Переключить режим огня |
| `H` | Осмотр оружия |
| `Z` | Меню установки обвесов (Refit) |
| `V` | Удар в ближнем бою |
| `/tacz download_default` | Вручную запустить встроенный установщик `tacz_default_gun` |
| `/tacz reload` | Перезагрузить ганпаки из `<инстанс>/tacz/` |
| `/tacz list_pack` | Показать список загруженных ганпаков |

### Известные ограничения Alpha

- **Версия Horizon:** сборка привязана к **Horizon Nightly `2026-12-13` (`7ec3f5b`)**. Более свежие сборки (`2026-12-20`+) пока не поддерживаются из-за пина `horizon-mixins` на стороне Horizon.
- **Неполный паритет:** часть анимаций, переходов камеры, оптики, UI и второстепенных механик отличается от оригинального Java TaCZ 1.2.0.

### Авторы и лицензия

- **Оригинальный мод:** [Timeless and Classics Zero (TaCZ)](https://github.com/MCModderAnchor/TACZ) от **MCModderAnchor** (код: `GPL-3.0`; ассеты/арт: [CC BY-NC-ND 4.0](https://creativecommons.org/licenses/by-nc-nd/4.0/)). Порт является неофициальным и не связан с командой TaCZ.
- **Порт на Horizon:** **sivorytks** при помощи **Claude (Anthropic)** и **Gemini (Google)**.
- **Лицензии:** исходный код — [GPL-3.0-only](LICENSE); встроенные базовые ассеты TaCZ — [CC BY-NC-ND 4.0](https://creativecommons.org/licenses/by-nc-nd/4.0/) (подробнее в [NOTICE](NOTICE)).
