# TaCZ Horizon (`tacz-horizon`) — 1.0.0

Native Rust port of **Timeless and Classics Zero (TaCZ 1.2.0)** for the **Horizon** voxel engine (`GPL-3.0-only`).

## Features
- **Gunpacks at runtime:** loads unpacked folders and `.zip` archives (with overlay support and fault-tolerant JSONC parsing) from `<instance>/tacz/`. Zero external gunpacks are embedded inside `tacz.hmod`.
- **Ballistics & World Interaction:** fast-projectile sub-segment raycasting, `bullet_ignore.json` pass-through (`iron_bars`, fences, fence gates, leaves), fragile block shattering (`destroy_glass` for glass/panes/pots/ice), two-phase `armor_ignore` damage, explosives, and `tacz:target` block with 7 hit sounds.
- **Weapon Mechanics & Attachments:** `30+1` closed-bolt chambering, burst/auto/semi, manual bolt cycling, overheat (`heat`), `builtin_attachments`, `exclusive_attachments` stat overrides, Creative mode matching TaCZ (`creative_player_consume_ammo = true`, infinite reserve `∞`), `allow_ammo_unload`, gun smith / ammo / attachment workbenches, and ammo storage crates.
- **Rendering & Optics:** `ModelPart`-batched Bedrock models, GPU PiP scopes (including thermal imaging with cooling bullet-hole heat spots), `text_show` ammo counters on weapon bodies, 3rd-person player gun rendering with remote UV caching, 3D positional audio (`MAX_CONCURRENT_SOUNDS = 16`), `empty.ogg`, 22 `CrosshairType` reticles, original HUD fire-mode/heat icons, `hit_marker.png`, and `KillAmountOverlay` (`☠ x 01`...).

## Installing the Default Gunpack (`tacz_default_gun`)
Horizon's HTTP sandbox blocks silent downloads over `8 MiB`, and `tacz_default_gun` is ~`98 MiB`. Run the bundled 1-click installer outside the game:
- **Double-click:** `install_default_pack.bat`
- **PowerShell:** `powershell -NoProfile -ExecutionPolicy Bypass -File tools\install_default_pack.ps1 [-InstanceDir "<path>"] [-Force]`

The script automatically locates your Horizon instance (`%APPDATA%\horizon\instances\`), searches local Modrinth / CurseForge / Downloads folders for TaCZ 1.2.0 (or downloads it via the official Modrinth API into a temporary file), atomically extracts clean `assets/tacz/custom/tacz_default_gun/` into `<instance>/tacz/tacz_default_gun/`, and removes temporary files. Base mod UI, ammo-box, ammo-storage, and default-animation assets are bundled directly inside `tacz.hmod`.

In-game commands: `/tacz download_default` (status/install hint) and `/tacz reload` (hot-reload gunpacks without restarting).

## Development & Build
- **Unit tests (including 70-gun QA suite):**
  ```powershell
  $env:RUSTUP_TOOLCHAIN=""; cargo +1.99.1-x86_64-pc-windows-gnu test --lib
  ```
- **Quiet build & `.hmod` packaging (`mod-port/tacz.hmod`, `<= 64 MiB`, `0` gunpacks):**
  ```powershell
  powershell -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File tools\build_quiet.ps1
  ```
