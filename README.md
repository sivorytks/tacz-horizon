# TaCZ Horizon (`tacz-horizon`) — Alpha

**English** | [Русский](README.ru.md)

> [!WARNING]
> **Alpha Release (`v0.1.0-alpha`)** — This project is an early, work-in-progress unofficial native Rust port of **Timeless and Classics Zero (TaCZ 1.2.0)** for the **Horizon** voxel engine. Expect bugs, visual quirks, and incomplete parity with the original Java mod.
>
> **Maintenance Status:** Active feature development is discontinued. Reported bugs in Issues will still be fixed when possible. Licensed under `GPL-3.0-only` — community forks are welcome.

![License: GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-blue.svg)
![Status: Alpha](https://img.shields.io/badge/status-Alpha-orange.svg)
![Horizon: 7ec3f5b](https://img.shields.io/badge/Horizon-nightly--2026--12--13%20(7ec3f5b)-purple.svg)

---

## Screenshots

### Desert Eagle (Gold)
| Inspect | Firing & Shell Ejection |
| :---: | :---: |
| ![Desert Eagle Inspect](docs/screenshots/deagle_inspect.jpg) | ![Desert Eagle Fire](docs/screenshots/deagle_fire.jpg) |

### AWM
| Magazine Reload | Inspect & Optics |
| :---: | :---: |
| ![AWM Reload](docs/screenshots/awm_reload.jpg) | ![AWM Inspect](docs/screenshots/awm_inspect.jpg) |

### AKM
| Inspect | Magazine View |
| :---: | :---: |
| ![AKM Inspect](docs/screenshots/akm_inspect.jpg) | ![AKM Reload](docs/screenshots/akm_reload.jpg) |

---

## Installation (Single `.hmod` File)

Only **one file (`tacz.hmod`)** is needed:

1. Download **`tacz.hmod`** from the [Releases](../../releases) page.
2. Add `tacz.hmod` to your Horizon instance (**Horizon Nightly `2026-12-13` / `7ec3f5b`**).
3. Click **Build and play** in Horizon Launcher.
4. **Automatic default gunpack setup:** On first launch, `tacz.hmod` automatically installs the official **`tacz_default_gun`** gunpack into `<instance>/tacz/tacz_default_gun/` (reusing a local TaCZ 1.2.0 `.jar` if found in Modrinth/CurseForge/Downloads, or downloading it from the official Modrinth API). No external scripts or manual extraction are required.
5. **Custom gunpacks:** Drop any compatible TaCZ gunpack folder or `.zip` into `<instance>/tacz/` and run `/tacz reload` (and `F3+T` for icons).

> [!NOTE]
> If you launch offline for the first time before `tacz_default_gun` is installed, you can trigger the built-in installer later with `/tacz download_default` once you have an internet connection.

---

## Features (Alpha)

- **Runtime Gunpack Loader:** Loads unpacked gunpack folders and `.zip` archives (with overlay priority and fault-tolerant JSONC parsing) from `<instance>/tacz/`. Zero external gunpacks are bundled inside `tacz.hmod`.
- **Weapon Mechanics:** Closed-bolt `30+1` chambering, semi/burst/full-auto fire modes, manual bolt cycling, weapon overheating, `builtin_attachments` & `exclusive_attachments` stat overrides, Creative mode (`creative_player_consume_ammo`, infinite reserve `∞`), ammo unloading, gun/ammo/attachment workbenches, and ammo storage crates.
- **Ballistics & World Interaction:** Sub-segment projectile raycasting, pass-through materials (`iron_bars`, fences, leaves), fragile block shattering (glass, panes, pots, ice), two-phase `armor_ignore` damage, explosives, and `tacz:target` blocks with hit sounds.
- **Rendering, Optics & Audio:** Bedrock model batching, GPU Picture-in-Picture (PiP) scopes (including night-vision and thermal imaging modes), weapon-body `text_show` ammo counters, 3rd-person weapon rendering, 3D positional audio, 22 crosshair reticles, HUD fire-mode/heat indicators, hit markers, and kill counter overlay.

---

## Controls & Commands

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

---

## Known Alpha Limitations

- **Pinned Horizon version:** Currently targets **Horizon Nightly `2026-12-13` (`7ec3f5b`)**. Newer Horizon builds (`2026-12-20`+) will be supported once upstream Horizon's release pin for `horizon-mixins` is updated.
- **Work-in-progress parity:** Some animations, camera transitions, optics edge cases, and secondary UI/world details are still being refined toward 1:1 parity with TaCZ 1.2.0.

---

## Development & Building from Source

```powershell
# Run unit tests
$env:RUSTUP_TOOLCHAIN = ""
cargo +1.99.1-x86_64-pc-windows-gnu test --lib
```

---

## Credits & License

- **Original Mod:** [Timeless and Classics Zero (TaCZ)](https://github.com/MCModderAnchor/TACZ) by **MCModderAnchor** (`GPL-3.0`). Not affiliated with or endorsed by the original TaCZ team.
- **Horizon Port:** **sivorytks**, with AI assistance from **Claude (Anthropic)** and **Gemini (Google)**.
- **License:** [GPL-3.0-only](LICENSE)
