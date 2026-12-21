//! Client-side hook implementations extracted from `lib.rs` to keep the crate root concise.

use mod_api::{
    ArmPose, ArmPoseTransformEvent, CameraPoseEvent, CameraRollEvent, ClientHost,
    ComputeFovEvent, Flow, GetArmPoseEvent, GuiLayerDrawEvent,
    GuiLayerPreEvent, Hand, HostSide, Identifier, ItemStack, PlayerTurnEvent, RenderHandEvent,
    RenderLevelStage, RenderLevelStageEvent, RenderPlayerPostEvent, RightClickBlockEvent,
    ScreenMouseButtonPressedPreEvent, ScreenMouseScrolledPreEvent, ScreenRenderPostEvent, Text,
};

use crate::client_render::camera::{compute_gun_fov, zoom_sensitivity};
use crate::client_render::crosshair::{
    HIT_MARKER_SPRITE_ID, crosshair_png_bytes, crosshair_sprite_id, crosshair_type_name,
    draw_crosshair_and_markers,
};
use crate::client_render::first_person::render_first_person_gun;
use crate::client_render::hud::{
    GUN_HUD_LAYER_ID, GunHudDrawInput, HEAT_BAR_SPRITE_ID, HEAT_BASE_SPRITE_ID, HUD_ICON_ASSETS,
    draw_gun_hud, draw_kill_amount, fire_mode_sprite_id,
};
use crate::client_render::sway::WeaponSwayOutput;
use crate::client_render::third_person::{
    ThirdPersonGunPose, compute_third_person_arm_angles, render_third_person_gun,
};
use crate::client_render::{gui, now_millis, storage_screen};
use crate::gun_fsm::input::poll_client_keybinds;
use crate::gun_fsm::item_state::GunItemState;
use crate::gun_fsm::reload_bolt::effective_max_ammo;
use crate::network::packets::ClientMessagePlayerDraw;
use crate::{
    HORIZON_HAND_FOV_DEG, MOD_ID, TaczMod, ammo_box, config, hand_fov_scale, held_zoom,
    local_player_is_creative,
};

impl TaczMod {
    pub(crate) fn on_client_tick_post(&self, host: &mut dyn ClientHost) {
        config::refresh(host);
        let tacz_dir = host.instance_dir().join("tacz");
        self.runtime.maybe_reload_if_changed(&tacz_dir);
        let reload_gen = self
            .runtime
            .reload_generation
            .load(std::sync::atomic::Ordering::Relaxed);
        let store = self.runtime.store.load_full();
        let Some(player) = host.local_player() else {
            if let Ok(mut input) = self.client_input.lock() {
                input.is_aiming = false;
                input.attack_up_streak = 0;
                input.attack_down = false;
                input.charge_trigger_edge = false;
                input.last_charge_gun = None;
                input.charge_state.charge_progress = 0.0;
                input.is_crawling = false;
                input.use_up_streak = 0;
            }
            if let Ok(mut hud) = self.runtime.hud_feedback.lock() {
                hud.reset_session();
            }
        if let Ok(mut cr) = self.runtime.client_render.lock() {
                cr.reset_session(Some(host));
            }
            return;
        };
        // The game's hand lag ticks whatever is held, so ours has to as well.
        if let Some(r) = player.entity().rotation(host)
            && let Ok(mut cr) = self.runtime.client_render.lock()
        {
            cr.sway.tick(r[0], r[1]);
        }
        // Counted here rather than in the HUD draw, which would walk the inventory every frame.
        let reserve = self.held_gun_item_state(host).and_then(|item| {
            let ammo = store.get_gun_data(&item.gun_id)?.ammo.clone();
            let count = self.count_reserve_ammo(host, &ammo);
            Some((ammo, count))
        });
        let show_hint = if let Ok(mut hud) = self.runtime.hud_feedback.lock() {
            hud.reserve_ammo = reserve;
            hud.infinite_reserve = local_player_is_creative(host);
            if config::AUTO_DOWNLOAD_DEFAULT_PACK.get()
                && store.guns_index.is_empty()
                && !hud.default_pack_hint_shown
            {
                hud.default_pack_hint_shown = true;
                true
            } else {
                false
            }
        } else {
            false
        };
        if show_hint {
            let msg = format!(
                "[TaCZ] Папка ганпаков '{}' пуста. Запустите install_default_pack.bat (tools/install_default_pack.ps1) для установки tacz_default_gun в 1 клик или положите .zip туда. Команда: /tacz download_default",
                tacz_dir.display()
            );
            let _ = host.chat_line(Text::literal(msg));
        }
        if let Ok(mut cr) = self.runtime.client_render.lock() {
            cr.sync_assets_with_reload(&tacz_dir, reload_gen);
            crate::client_render::slot_icon::ensure_atlas_sprites_indexed(host, &store, &mut cr);
            crate::client_render::bench::prepare(host, &mut cr);
            crate::client_render::props::prepare(host, &mut cr);
        }
        if host
            .living(player.entity())
            .and_then(|l| l.health(host))
            .is_some_and(|hp| hp <= 0.0)
        {
            if let Ok(mut input) = self.client_input.lock() {
                input.is_aiming = false;
                input.attack_up_streak = 0;
            }
        if let Ok(mut cr) = self.runtime.client_render.lock() {
                cr.clear_held_on_death(Some(host));
            }
            return;
        }
        if !host.playing() {
            let was_aiming = if let Ok(mut input) = self.client_input.lock() {
                let prev = input.is_aiming;
                input.is_aiming = false;
                input.attack_up_streak = 0;
                input.use_up_streak = 0;
                prev
            } else {
                false
            };
            if was_aiming && let Some(net) = self.payloads.get() {
                let _ = net.c2s_aim.send(
                    host,
                    &crate::network::packets::ClientMessagePlayerAim { is_aim: false },
                );
            }
            let held = self.held_gun_item_state(host);
            if let Ok(mut cr) = self.runtime.client_render.lock() {
                cr.is_aiming = false;
                cr.last_render_instant = None;
                // The gun still shows behind a screen: a part fitted there needs its texture now.
                if let Some(item) = held {
                    crate::client_render::mounted::upload(host, &mut cr, &store, &item);
                }
                gui::tick(host, &store, &mut cr);
            }
            return;
        }

        let held = self.held_gun_item_state(host);

        // Upload gunpack `slot` textures for every gun/ammo stack the player carries.
        if let (Some(gun_key), Some(ammo_key)) = (
            self.gun_item_key.get().copied(),
            self.ammo_item_key.get().copied(),
        ) {
            let stacks = player.inventory(&*host).unwrap_or_default();
        if let Ok(mut cr) = self.runtime.client_render.lock() {
                cr.sync_assets_with_reload(&tacz_dir, reload_gen);
                crate::client_render::slot_icon::ensure_atlas_sprites_indexed(host, &store, &mut cr);
                crate::client_render::slot_icon::ensure_tab_icons_uploaded(host, &store, &mut cr);
                for stack in &stacks {
                    let kind = if stack.item() == gun_key {
                        crate::client_render::slot_icon::SlotKind::Gun
                    } else if stack.item() == ammo_key {
                        crate::client_render::slot_icon::SlotKind::Ammo
                    } else if Some(stack.item()) == self.attachment_item_key.get().copied() {
                        crate::client_render::slot_icon::SlotKind::Attachment
                    } else {
                        continue;
                    };
                    crate::client_render::slot_icon::ensure_slot_uploaded(
                        host, kind, stack, &store, &mut cr,
                    );
                }
            }
        }

        let inspect_pressed = if let Ok(mut input) = self.client_input.lock() {
            poll_client_keybinds(
                host,
                self.gun_item_key.get().copied(),
                &mut input,
                self.payloads.get().map(|p| p.as_ref()),
            )
        } else {
            false
        };

        // TaCZ `AutoReload`: one request per empty magazine (`P1-L2`).
        let mag_empty = held
            .as_ref()
            .is_some_and(|item| item.ammo_count == 0 && !item.has_bullet_in_barrel);
        if !config::AUTO_RELOAD.get() || !mag_empty {
            if let Ok(mut input) = self.client_input.lock() {
                input.auto_reload_sent = false;
            }
        } else if self.runtime.client_render.lock().is_ok_and(|cr| !cr.anim_fsm.is_reloading())
            && let Some(net) = self.payloads.get()
        {
            let send = self.client_input.lock().ok().and_then(|mut input| {
                if input.auto_reload_sent {
                    None
                } else {
                    input.auto_reload_sent = true;
                    Some(input.base_timestamp_ms)
                }
            });
            if let Some(base) = send {
                let _ = net.c2s_reload.send(
                    host,
                    &crate::network::packets::ClientMessageReloadGun {
                        timestamp: now_millis().saturating_sub(base),
                    },
                );
            }
        }

        // TaCZ `tickAutoBolt`: pump and bolt guns cycle by themselves once the trigger is let go.
        if let Some(item) = held.as_ref()
            && !item.has_bullet_in_barrel
            && item.ammo_count > 0
            && self.runtime.store.load_full().get_gun_data(&item.gun_id).is_some_and(|g| {
                g.bolt == crate::gunpack::gun_data::BoltType::ManualAction
            })
            && self.runtime.client_render.lock().is_ok_and(|cr| !cr.anim_fsm.is_reloading())
            && self.client_input.lock().is_ok_and(|i| i.attack_up_streak > 0)
            && let Some(net) = self.payloads.get()
        {
            let _ = net.c2s_bolt.send(host, &crate::network::packets::ClientMessagePlayerBolt);
        }

        let opened_refit = held.is_some()
            && host.consume_click(MOD_ID, crate::gun_fsm::input::KEY_REFIT)
            && self.screen_keys().is_some();
        if opened_refit {
            if let Ok(mut input) = self.client_input.lock() {
                input.is_aiming = false;
            }
            if let Some(keys) = self.screen_keys()
                && let Ok(mut cr) = self.runtime.client_render.lock()
            {
                cr.anim_fsm.cancel_inspect();
                cr.sound.stop_interruptible(Some(host));
                cr.is_aiming = false;
                gui::open(host, gui::Screen::Refit, &store, keys, &mut cr);
            }
        }

        // Delayed-trigger / hammer-charge firing (e.g. `taurus500`, `rhino357`, `taurus943`).
        let (is_crawling_client, charging_active) = if let Ok(mut input) = self.client_input.lock() {
            if let Some(item) = held.as_ref()
                && let Some(gd) = store.get_gun_data(&item.gun_id)
            {
                if input.is_crawling && (!config::ENABLE_CRAWL.get() || !gd.can_crawl) {
                    input.is_crawling = false;
                    if let Some(net) = self.payloads.get() {
                        let _ = net.c2s_crawl.send(
                            host,
                            &crate::network::packets::ClientMessagePlayerCrawl { is_crawl: false },
                        );
                    }
                }
                if input.last_charge_gun.as_ref() != Some(&item.gun_id) {
                    input.last_charge_gun = Some(item.gun_id.clone());
                    input.charge_state.charge_progress = 0.0;
                    input.charge_trigger_edge = false;
                }
                let has_charging = gd.charging_for(item.fire_mode).is_some();
                if has_charging {
                    let now = now_millis();
                    let interval_ms = (60_000.0 / gd.rpm.max(1) as f64).round() as i64;
                    let on_cooldown = now.saturating_sub(input.last_charge_fire_ms) < interval_ms
                        || self
                            .runtime
                            .client_render
                            .lock()
                            .is_ok_and(|cr| cr.anim_fsm.is_reloading());
                    let trigger_held =
                        input.attack_down || std::mem::take(&mut input.charge_trigger_edge);
                    if crate::gun_fsm::shoot::tick_charging(
                        trigger_held,
                        on_cooldown,
                        gd,
                        item.fire_mode,
                        &mut input.charge_state,
                    ) && let Some(net) = self.payloads.get()
                    {
                        input.last_charge_fire_ms = now;
                        let client_ts = now.saturating_sub(input.base_timestamp_ms);
                        let _ = net.c2s_shoot.send(
                            host,
                            &crate::network::packets::ClientMessagePlayerShoot {
                                timestamp: client_ts,
                                charge_progress: 1.0,
                            },
                        );
                    }
                    (
                        input.is_crawling,
                        input.attack_down || input.charge_state.charge_progress > 0.0,
                    )
                } else {
                    input.charge_state.charge_progress = 0.0;
                    input.charge_trigger_edge = false;
                    (input.is_crawling, false)
                }
            } else {
                input.last_charge_gun = None;
                input.charge_state.charge_progress = 0.0;
                input.charge_trigger_edge = false;
                (input.is_crawling, false)
            }
        } else {
            (false, false)
        };

        if let Ok(mut cr) = self.runtime.client_render.lock() {
            let cr = &mut *cr;
            cr.ensure_assets_loaded(&tacz_dir);

            if cr.putting_away.is_some() {
                cr.pending_draw_gun = held.as_ref().map(|h| h.gun_id.clone());
                let put_away_done = now_millis() >= cr.put_away_until_ms
                    || cr.anim_fsm.state != crate::client_render::anim_fsm::GunAnimState::PutAway
                    || cr.anim_fsm.runner.finished;
                if put_away_done {
                    cr.putting_away = None;
                    cr.putting_away_mounted.clear();
                    cr.put_away_until_ms = 0;
                    if let Some(next_gun) = cr.pending_draw_gun.take() {
                        cr.switch_held_gun(Some(host), &store, &next_gun);
                        cr.ensure_gun_uv_texture_uploaded(host, &store, &next_gun);
                        if let Some(net) = self.payloads.get() {
                            let _ = net.c2s_draw.send(host, &ClientMessagePlayerDraw { slot: 0 });
                        }
                    } else {
                        cr.last_held_gun = None;
                        cr.is_aiming = false;
                        cr.anim_fsm.reset();
                    }
                }
            } else if let Some(ref item) = held {
                if cr.pending_draw_packet {
                    cr.pending_draw_packet = false;
                    cr.ensure_gun_uv_texture_uploaded(host, &store, &item.gun_id);
                    if let Some(net) = self.payloads.get() {
                        let _ = net.c2s_draw.send(host, &ClientMessagePlayerDraw { slot: 0 });
                    }
                } else if cr.last_held_gun.as_ref() != Some(&item.gun_id) {
                    cr.anim_fsm.put_away_limit_s = cr
                        .last_held_gun
                        .as_ref()
                        .and_then(|g| store.get_gun_data(g))
                        .map(|g| g.put_away_time);
                    cr.sound.stop_interruptible(Some(host));
                    if let Some(old_gun) = cr.last_held_gun.clone()
                        && cr.anim_fsm.trigger_put_away()
                    {
                        let disp = cr.assets.resolve_gun_display(&store, &old_gun).cloned();
                        cr.sound.play_gun_sound(
                            Some(host),
                            &mut cr.assets,
                            disp.as_deref(),
                            "put_away",
                            1.0,
                            1.0,
                            true,
                        );
                        let pa_s = cr.anim_fsm.put_away_limit_s.unwrap_or(0.4).max(0.05);
                        cr.put_away_until_ms = now_millis() + (pa_s * 1000.0).round() as i64;
                        cr.putting_away = Some((
                            old_gun,
                            cr.active_gun_uv_sprite.clone(),
                            cr.last_held_ammo,
                        ));
                        cr.putting_away_mounted = cr.cached_mounted.clone();
                        cr.pending_draw_gun = Some(item.gun_id.clone());
                        cr.is_aiming = false;
                    } else {
                        cr.switch_held_gun(Some(host), &store, &item.gun_id);
                        cr.ensure_gun_uv_texture_uploaded(host, &store, &item.gun_id);
                        if let Some(net) = self.payloads.get() {
                            let _ = net.c2s_draw.send(host, &ClientMessagePlayerDraw { slot: 0 });
                        }
                    }
                } else {
                    cr.ensure_gun_uv_texture_uploaded(host, &store, &item.gun_id);
                }
                cr.last_held_ammo = item.ammo_count;
                if cr.ui_atlas_sprite("crosshair/hit/hit_marker").is_none()
                    && !cr.uploaded_hud_textures.contains(HIT_MARKER_SPRITE_ID)
                    && !cr.failed_hud_textures.contains(HIT_MARKER_SPRITE_ID)
                {
                    let png = include_bytes!("../assets/tacz/textures/crosshair/hit/hit_marker.png");
                    match (
                        crate::client_render::display_data::DecodedTexture::decode_png(png),
                        Identifier::parse(HIT_MARKER_SPRITE_ID),
                    ) {
                        (Ok(mut tex), Ok(ident)) => {
                            while tex.width > 32 || tex.height > 32 {
                                tex = crate::client_render::downscale_rgba_2x(&tex);
                            }
                            if host.create_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba).is_ok() {
                                cr.uploaded_hud_textures.insert(HIT_MARKER_SPRITE_ID.to_owned());
                                cr.hud_texture_dims.insert(HIT_MARKER_SPRITE_ID.to_owned(), (tex.width, tex.height));
                            } else {
                                cr.failed_hud_textures.insert(HIT_MARKER_SPRITE_ID.to_owned());
                            }
                        }
                        _ => {
                            cr.failed_hud_textures.insert(HIT_MARKER_SPRITE_ID.to_owned());
                        }
                    }
                }
                for (sprite_id, png) in HUD_ICON_ASSETS {
                    let atlas_key = sprite_id.strip_prefix("tacz:").unwrap_or(sprite_id);
                    if cr.ui_atlas_sprite(atlas_key).is_none()
                        && !cr.uploaded_hud_textures.contains(sprite_id)
                        && !cr.failed_hud_textures.contains(sprite_id)
                    {
                        match (
                            crate::client_render::display_data::DecodedTexture::decode_png(png),
                            Identifier::parse(sprite_id),
                        ) {
                            (Ok(mut tex), Ok(ident)) => {
                                while tex.width > 32 || tex.height > 32 {
                                    tex = crate::client_render::downscale_rgba_2x(&tex);
                                }
                                if host.create_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba).is_ok() {
                                    cr.uploaded_hud_textures.insert(sprite_id.to_owned());
                                    cr.hud_texture_dims.insert(sprite_id.to_owned(), (tex.width, tex.height));
                                } else {
                                    cr.failed_hud_textures.insert(sprite_id.to_owned());
                                }
                            }
                            _ => {
                                cr.failed_hud_textures.insert(sprite_id.to_owned());
                            }
                        }
                    }
                }
                let ch_name = crosshair_type_name(config::CROSSHAIR_TYPE.get().round().max(0.0) as usize);
                let ch_sprite_id = crosshair_sprite_id(ch_name);
                let ch_atlas_key = format!("crosshair/normal/{ch_name}");
                if ch_name != "empty"
                    && cr.ui_atlas_sprite(&ch_atlas_key).is_none()
                    && !cr.uploaded_hud_textures.contains(&ch_sprite_id)
                    && !cr.failed_hud_textures.contains(&ch_sprite_id)
                    && let Some(png) = crosshair_png_bytes(ch_name)
                {
                    match (
                        crate::client_render::display_data::DecodedTexture::decode_png(png),
                        Identifier::parse(&ch_sprite_id),
                    ) {
                        (Ok(mut tex), Ok(ident)) => {
                            while tex.width > 32 || tex.height > 32 {
                                tex = crate::client_render::downscale_rgba_2x(&tex);
                            }
                            if host.create_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba).is_ok() {
                                cr.uploaded_hud_textures.insert(ch_sprite_id.clone());
                                cr.hud_texture_dims.insert(ch_sprite_id, (tex.width, tex.height));
                            } else {
                                cr.failed_hud_textures.insert(ch_sprite_id);
                            }
                        }
                        _ => {
                            cr.failed_hud_textures.insert(ch_sprite_id);
                        }
                    }
                }
                if let Some(disp) = cr.assets.resolve_gun_display(&store, &item.gun_id).cloned() {
                    let now_ms = now_millis();
                    let slot_specs = [
                        (0u8, "tacz:hud_active", disp.hud.clone()),
                        (1u8, "tacz:hud_empty_active", disp.hud_empty.clone()),
                        (
                            2u8,
                            "tacz:fx/muzzle_flash_active",
                            disp.muzzle_flash.as_ref().and_then(|m| m.texture.clone()),
                        ),
                    ];
                    for (kind, slot_sprite, tex_opt) in slot_specs {
                        let Some(tex_res) = tex_opt else {
                            match kind {
                                0 => cr.active_hud_slot_source = None,
                                1 => cr.active_hud_empty_slot_source = None,
                                _ => cr.active_flash_slot_source = None,
                            }
                            continue;
                        };
                        let (already_loaded, slot_ready) = match kind {
                            0 => (cr.active_hud_slot_source.as_ref() == Some(&tex_res), cr.active_hud_slot_ready),
                            1 => (
                                cr.active_hud_empty_slot_source.as_ref() == Some(&tex_res),
                                cr.active_hud_empty_slot_ready,
                            ),
                            _ => (
                                cr.active_flash_slot_source.as_ref() == Some(&tex_res),
                                cr.active_flash_slot_ready,
                            ),
                        };
                        if already_loaded {
                            continue;
                        }
                        let retry_key = format!("{slot_sprite}:{tex_res}");
                        if let Some(&retry_at) = cr.hud_retry_after_ms.get(&retry_key)
                            && now_ms < retry_at
                        {
                            continue;
                        }
                        let Some(mut tex) = cr.assets.get_texture(&tex_res).cloned() else {
                            log::warn!(
                                "[tacz] hud/flash texture '{}' not found or failed to decode for '{}'",
                                tex_res,
                                item.gun_id
                            );
                            cr.hud_retry_after_ms.insert(retry_key, now_ms + 5000);
                            continue;
                        };
                        let Ok(ident) = Identifier::parse(slot_sprite) else {
                            continue;
                        };
                        while tex.width > 128 || tex.height > 128 {
                            tex = crate::client_render::downscale_rgba_2x(&tex);
                        }
                        let mut result = if slot_ready {
                            host.update_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba)
                        } else {
                            host.create_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba)
                        };
                        if matches!(result, Err(mod_api::DynamicTextureError::Unknown)) {
                            result = host.create_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba);
                        } else if matches!(result, Err(mod_api::DynamicTextureError::NameTaken)) {
                            result = host.update_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba);
                        }
                        match result {
                            Ok(()) => {
                                cr.hud_retry_after_ms.remove(&retry_key);
                                cr.uploaded_hud_textures.insert(slot_sprite.to_owned());
                                cr.hud_texture_dims
                                    .insert(slot_sprite.to_owned(), (tex.width, tex.height));
                                match kind {
                                    0 => {
                                        cr.active_hud_slot_source = Some(tex_res);
                                        cr.active_hud_slot_ready = true;
                                    }
                                    1 => {
                                        cr.active_hud_empty_slot_source = Some(tex_res);
                                        cr.active_hud_empty_slot_ready = true;
                                    }
                                    _ => {
                                        cr.active_flash_slot_source = Some(tex_res);
                                        cr.active_flash_slot_ready = true;
                                        cr.cached_flash_tex = None;
                                    }
                                }
                            }
                            Err(e) => {
                                log::warn!(
                                    "[tacz] persistent slot '{}' for '{}' ({}x{}) failed: {:?}",
                                    slot_sprite,
                                    tex_res,
                                    tex.width,
                                    tex.height,
                                    e
                                );
                                cr.hud_retry_after_ms.insert(retry_key, now_ms + 5000);
                            }
                        }
                    }
                }
                if inspect_pressed
                    && host.mod_screen().is_none()
                    && !cr.is_aiming
                    && cr.aim_progress < 0.99
                    && cr.anim_fsm.can_start_inspect()
                {
                    if cr.aim_progress <= 0.005 {
                        cr.aim_progress = 0.0;
                        cr.ads_dynamics.snap_to(0.0);
                        cr.anim_fsm.env.aim_progress = 0.0;
                    }
                    let is_empty = match store.get_gun_data(&item.gun_id).map(|g| g.bolt) {
                        Some(crate::gunpack::gun_data::BoltType::OpenBolt) => item.ammo_count == 0,
                        _ => !item.has_bullet_in_barrel && item.ammo_count == 0,
                    };
                    cr.anim_fsm.trigger_inspect(is_empty);
                    let disp = cr.assets.resolve_gun_display(&store, &item.gun_id).cloned();
                    let key = if is_empty { "inspect_empty" } else { "inspect" };
                    cr.sound.play_gun_sound(
                        Some(host),
                        &mut cr.assets,
                        disp.as_deref(),
                        key,
                        0.8,
                        1.0,
                        true,
                    );
                }
            } else {
                if cr.last_held_gun.is_some()
                    && let Some(net) = self.payloads.get()
                {
                    if cr.anim_fsm.is_reloading() {
                        let _ = net.c2s_cancel_reload.send(
                            host,
                            &crate::network::packets::ClientMessageCancelReload,
                        );
                    }
                    if cr.is_aiming {
                        let _ = net.c2s_aim.send(
                            host,
                            &crate::network::packets::ClientMessagePlayerAim { is_aim: false },
                        );
                    }
                }
                cr.anim_fsm.put_away_limit_s = cr
                    .last_held_gun
                    .as_ref()
                    .and_then(|g| store.get_gun_data(g))
                    .map(|g| g.put_away_time);
                cr.sound.stop_interruptible(Some(host));
                if let Some(old_gun) = cr.last_held_gun.clone()
                    && cr.anim_fsm.trigger_put_away()
                {
                    let disp = cr.assets.resolve_gun_display(&store, &old_gun).cloned();
                    cr.sound.play_gun_sound(
                        Some(host),
                        &mut cr.assets,
                        disp.as_deref(),
                        "put_away",
                        1.0,
                        1.0,
                        true,
                    );
                    let pa_s = cr.anim_fsm.put_away_limit_s.unwrap_or(0.4).max(0.05);
                    cr.put_away_until_ms = now_millis() + (pa_s * 1000.0).round() as i64;
                    cr.putting_away = Some((
                        old_gun,
                        cr.active_gun_uv_sprite.clone(),
                        cr.last_held_ammo,
                    ));
                    cr.putting_away_mounted = cr.cached_mounted.clone();
                    cr.pending_draw_gun = None;
                    cr.is_aiming = false;
                } else {
                    cr.last_held_gun = None;
                    cr.is_aiming = false;
                    cr.anim_fsm.reset();
                }
            }
            if let Some(ref item) = held {
                if let Some(gd) = store.get_gun_data(&item.gun_id) {
                    let max_ammo = effective_max_ammo(gd, item, Some(&store));
                    cr.set_held_item_env(item, max_ammo);
                    let has_reserve = player.has_infinite_materials(&*host) == Some(true)
                        || if item.uses_dummy_ammo() {
                            item.dummy_ammo > 0
                        } else {
                            (self.ammo_item_key.get().copied()).is_some_and(|ammo_key| {
                                let boxed = self.runtime.ammo_box_key.get().copied();
                                player
                                    .inventory(&*host)
                                    .unwrap_or_default()
                                    .iter()
                                    .any(|s| {
                                        crate::ammo_box::rounds_in(s, ammo_key, boxed, &gd.ammo) > 0
                                    })
                            })
                        };
                    cr.sync_held_gun_env_from_store(&store, item, has_reserve);
                    cr.anim_fsm.env.put_away_time = gd.put_away_time.max(0.0) as f64;
                }
                cr.upload_fx_textures(host);
                if !cr.gun_icons_ready
                    && let Some(key) = self.gun_item_key.get().copied()
                {
                    cr.gun_icons_ready = true;
                    for id in store.guns_index.keys() {
                        if let Some(mut stack) = ItemStack::new(key, 1) {
                            crate::gun_fsm::item_state::write_gun_request(None, &mut stack, id);
                            crate::client_render::slot_icon::ensure_slot_uploaded(
                                host,
                                crate::client_render::slot_icon::SlotKind::Gun,
                                &stack,
                                &store,
                                cr,
                            );
                        }
                    }
                }
                crate::client_render::mounted::upload(host, cr, &store, item);
                if let Some(player) = host.local_player()
                    && let Some(pos) = player.entity().position(host)
                {
                    let keys = [
                        host.is_key_down("key.keyboard.w"),
                        host.is_key_down("key.keyboard.a"),
                        host.is_key_down("key.keyboard.s"),
                        host.is_key_down("key.keyboard.d"),
                        host.is_key_down("key.keyboard.left.control"),
                    ];
                    let is_sprinting_raw = player.entity().is_sprinting(host).unwrap_or(false);
                    let is_sprinting = is_sprinting_raw
                        && !cr.is_aiming
                        && (!cr.anim_fsm.is_reloading()
                            || matches!(cr.anim_fsm.env.reload_state, 2 | 4));
                    let crouch_key = host.is_key_down("key.keyboard.left.shift");
                    let is_crouching = crouch_key
                        || player.entity().is_crouching(host).unwrap_or(false);
                    let flying = player.abilities(host).is_some_and(|a| a.flying);
                    let on_ground = !flying && player.entity().on_ground(host).unwrap_or(true);
                    cr.anim_fsm.env.crawl = is_crawling_client;
                    cr.set_movement_env(
                        [pos[0], pos[1], pos[2]],
                        keys,
                        is_sprinting,
                        on_ground,
                        is_crouching,
                    );
                    let sprint_move = is_sprinting || (!cr.is_aiming && keys[4] && keys[0]);
                    let can_slide = store
                        .get_gun_data(&item.gun_id)
                        .map(|g| g.can_slide)
                        .unwrap_or(false);
                    cr.anim_fsm.env.slide =
                        can_slide && !cr.is_aiming && on_ground && sprint_move && crouch_key;
                    cr.anim_fsm.env.crawl = is_crawling_client;
                    cr.anim_fsm.env.charging = charging_active;
                    cr.anim_fsm.env.input_jumping = host.is_key_down("key.keyboard.space");
                    cr.anim_fsm.env.real_now_ms = now_millis() as f64;
                }
            }
            cr.ensure_remote_gun_uv_textures(host, &store, Some(player.entity().id()));
            cr.tick(Some(host), &store, now_millis());
            let _shoot_interval_adj = std::mem::take(&mut cr.anim_fsm.shoot_interval_adjust_ms);
            // Apply real aim-moving camera recoil (1:1 with TaCZ `CameraSetupEvent.applyCameraRecoil`)
            // via `set_local_rotation` so both single-shot kick/recovery and sustained full-auto
            // climb move the actual player look angles smoothly without Distortion Effects scaling.
            let (dp, dy) = cr.recoil.take_tick_delta();
            if (dp.abs() > 1e-4 || dy.abs() > 1e-4)
                && held.is_some()
                && let Some(rot) = player.entity().rotation(host)
            {
                let _ = host.set_local_rotation(rot[0] - dy, (rot[1] - dp).clamp(-90.0, 90.0));
            }
        }
    }

    pub(crate) fn on_render_hand(&self, host: &dyn ClientHost, event: &mut RenderHandEvent<'_, '_>) -> Flow {
        let store = self.runtime.store.load_full();
        let Ok(mut cr) = self.runtime.client_render.lock() else {
            return Flow::Continue;
        };
        if !cr.assets.loaded {
            let dir = cr
                .cached_tacz_dir
                .get_or_insert_with(|| host.instance_dir().join("tacz"))
                .clone();
            cr.ensure_assets_loaded(&dir);
        }
        if let Some((sprite, slim)) = host.local_player_arm_skin() {
            let needs_update = cr
                .cached_arm_skin
                .as_ref()
                .is_none_or(|(s, sl)| s != sprite || *sl != slim);
            if needs_update {
                cr.cached_arm_skin = Some((sprite.to_owned(), slim));
            }
        } else {
            cr.cached_arm_skin = None;
        }

        // If a weapon is currently playing its `put_away` animation, keep rendering it until finished.
        if let Some((put_gun_id, put_sprite, put_ammo)) = cr.putting_away.clone() {
            if event.render.hand == Hand::Off {
                return Flow::Cancel;
            }
            if host.playing() {
                cr.advance_render_frame(Some(host), &store);
            }
            let still_putting_away = now_millis() < cr.put_away_until_ms
                && cr.anim_fsm.state == crate::client_render::anim_fsm::GunAnimState::PutAway
                && !cr.anim_fsm.runner.finished;
            if still_putting_away
                && let Some(baked) = cr.get_or_bake_gun_model(&store, &put_gun_id).cloned()
            {
                let fov_s = hand_fov_scale(
                    cr.assets
                        .resolve_gun_display(&store, &put_gun_id)
                        .map(|d| (d.model_fov, d.zoom_model_fov)),
                    0.0,
                );
                cr.anim_fsm.bind_model(&baked);
                let cr_ref = &mut *cr;
                render_first_person_gun(
                    event.draw,
                    &baked,
                    &cr_ref.anim_fsm,
                    put_sprite.as_deref(),
                    0.0,
                    1.2,
                    0.0,
                    0.0,
                    WeaponSwayOutput::default(),
                    false,
                    0.0,
                    put_ammo,
                    cr_ref.cached_arm_skin.as_ref().map(|(s, slim)| (s.as_str(), *slim)),
                    None,
                    fov_s,
                    &cr_ref.putting_away_mounted,
                    None,
                    None,
                    &mut cr_ref.fp_scratch,
                );
                return Flow::Cancel;
            }
            return if cr.pending_draw_gun.is_some() || self.holding_gun_item(host) {
                Flow::Cancel
            } else {
                Flow::Continue
            };
        }

        if let Some(stack) = event.render.stack
            && Some(stack.item()) == self.runtime.ammo_box_key.get().copied()
            && !(event.render.hand == Hand::Off && self.holding_gun_item(host))
        {
            let picture = ammo_box::BoxData::read(stack).picture();
            let left = event.render.hand == Hand::Off;
            let (equip, swing) = (event.render.equip, event.render.swing);
            drop(cr);
            return if crate::client_render::bench::render_held_box(&self.runtime, picture, left, equip, swing, event.draw) {
                Flow::Cancel
            } else {
                Flow::Continue
            };
        }

        if let Some(tier) = event.render.stack.and_then(|stack| {
            self.storage_item_keys.get()?.iter().position(|key| *key == stack.item())
        }) && !(event.render.hand == Hand::Off && self.holding_gun_item(host))
        {
            let left = event.render.hand == Hand::Off;
            let (equip, swing) = (event.render.equip, event.render.swing);
            drop(cr);
            return if crate::client_render::bench::render_held_storage(&self.runtime, tier, left, equip, swing, event.draw) {
                Flow::Cancel
            } else {
                Flow::Continue
            };
        }

        let held_bench = event.render.stack.and_then(|stack| {
            self.bench_item_keys.get()?.iter().position(|key| *key == stack.item())
        });
        if let Some(at) = held_bench
            && !(event.render.hand == Hand::Off && self.holding_gun_item(host))
        {
            let left = event.render.hand == Hand::Off;
            let (equip, swing) = (event.render.equip, event.render.swing);
            drop(cr);
            return if crate::client_render::bench::render_held(&self.runtime, at, left, equip, swing, event.draw) {
                Flow::Cancel
            } else {
                Flow::Continue
            };
        }

        if let Some(stack) = event.render.stack
            && !(event.render.hand == Hand::Off && self.holding_gun_item(host))
        {
            let item_id = stack.item().id(host);
            if crate::client_render::props::is_interactive_prop(&item_id) {
                let left = event.render.hand == Hand::Off;
                let (equip, swing) = (event.render.equip, event.render.swing);
                drop(cr);
                return if crate::client_render::props::render_held_prop(
                    &self.runtime,
                    &item_id,
                    left,
                    equip,
                    swing,
                    event.draw,
                ) {
                    Flow::Cancel
                } else {
                    Flow::Continue
                };
            }
        }

        let Some(item) = self.held_gun_item_state(host) else {
            crate::client_render::pip_scope::clear_camera_request();
            crate::client_render::pip_scope::clear_draw_frame();
            // A gun item whose state is not written yet draws nothing (never the vanilla icon).
            return if self.holding_gun_item(host) && event.render.hand == Hand::Main {
                Flow::Cancel
            } else {
                Flow::Continue
            };
        };
        if event.render.hand == Hand::Off {
            return Flow::Cancel;
        }
        // Trigger `draw` immediately before the very first frame renders when switching onto a gun
        // slot, avoiding any 1-frame..0.5s static `idle` flash before `client_tick_post` runs.
        let mut switched_gun = false;
        if cr.last_held_gun.as_ref() != Some(&item.gun_id) {
            if let Some(gd) = store.get_gun_data(&item.gun_id) {
                let max_ammo = effective_max_ammo(gd, &item, Some(&store));
                cr.set_held_item_env(&item, max_ammo);
                cr.anim_fsm.env.put_away_time = gd.put_away_time.max(0.0) as f64;
            }
            cr.switch_held_gun(Some(host), &store, &item.gun_id);
            if let Some(gd) = store.get_gun_data(&item.gun_id) {
                let has_reserve = host
                    .local_player()
                    .is_some_and(|p| {
                        p.has_infinite_materials(host) == Some(true)
                            || self.ammo_item_key.get().copied().is_some_and(|ammo_key| {
                                let boxed = self.runtime.ammo_box_key.get().copied();
                                p.inventory(host)
                                    .unwrap_or_default()
                                    .iter()
                                    .any(|s| crate::ammo_box::rounds_in(s, ammo_key, boxed, &gd.ammo) > 0)
                            })
                    });
                cr.sync_held_gun_env_from_store(&store, &item, has_reserve);
            }
            cr.pending_draw_packet = true;
            cr.is_aiming = false;
            switched_gun = true;
        } else if host.playing() {
            cr.advance_render_frame(Some(host), &store);
        }
        // `f2` (spring) drives first-person gun transform, constraints, and sway;
        // `f1` (`cr.aim_progress`, linear) drives FOV, mouse sensitivity, recoil, and Lua.
        let ads = cr.ads_dynamics.value();
        let ads_linear = cr.aim_progress;
        // Match `FirstPersonRenderGunEvent.java:279-288`: 300 ms `easeOutCubic` Perlin shoot sway
        // & Y-rotation noise replace synthetic exponential kick/pitch decay.
        let ([shoot_sx, shoot_sy], shoot_ry_deg) = cr.recoil.shoot_sway_offset(ads);
        let kick = 0.0;
        let pitch = 0.0;
        let mut sway = cr.sway.frame(event.render.partial, ads);
        sway.translation[0] += shoot_sx;
        sway.translation[1] += shoot_sy;
        sway.rotation_deg[1] += shoot_ry_deg;
        let gun_disp = cr.assets.resolve_gun_display(&store, &item.gun_id).cloned();
        let ads_zoom = item
            .attachments
            .get(&crate::gunpack::item_data::AttachmentType::Scope)
            .and_then(|att| {
                let idx = store.attachments_index.get(&att.attachment_id)?;
                let disp = cr.assets.attachment_displays.get(&idx.display)?;
                let z_idx = (att.zoom_number as usize) % disp.zoom.len().max(1);
                disp.zoom.get(z_idx).copied().filter(|z| *z > 1.0)
            })
            .unwrap_or_else(|| gun_disp.as_ref().map(|d| d.iron_zoom).unwrap_or(1.2));
        let silenced = item
            .attachments
            .get(&crate::gunpack::item_data::AttachmentType::Muzzle)
            .is_some_and(|att| {
                store
                    .attachments_index
                    .get(&att.attachment_id)
                    .and_then(|idx| store.attachments_data.get(&idx.data))
                    .or_else(|| store.attachments_data.get(&att.attachment_id))
                    .and_then(|d| d.silence.as_ref())
                    .is_some_and(|s| s.use_silence_sound)
            });
        let renew_flash = gun_disp
            .as_ref()
            .and_then(|d| d.muzzle_flash.as_ref())
            .is_some_and(|m| m.flash_type.as_deref() == Some("renew"));
        let has_world_flash_pipeline = cr.pipeline_muzzle_flash.is_some();
        // Legacy hand-pass flash quad only if neither `renew` nor our additive WGSL pipeline is active.
        let flash = !silenced
            && !renew_flash
            && !has_world_flash_pipeline
            && now_millis() <= cr.muzzle_flash_until_ms;
        let muzzle_light_intensity = if silenced {
            0.0
        } else {
            ((cr.muzzle_light_until_ms - now_millis()) as f32 / 55.0).clamp(0.0, 1.0)
        };
        let ammo = item.ammo_count;
        let uploaded_len = cr.uploaded_hud_textures.len();
        let flash_cache_hit = cr
            .cached_flash_tex
            .as_ref()
            .is_some_and(|(gid, ulen, _)| gid == &item.gun_id && *ulen == uploaded_len);
        if !flash_cache_hit {
            let computed: Option<(String, f32)> = gun_disp
                .as_ref()
                .and_then(|d| d.muzzle_flash.as_ref())
                .and_then(|m| {
                    let wanted = m.texture.as_ref()?;
                    (cr.active_flash_slot_source.as_ref() == Some(wanted)
                        && cr.active_flash_slot_ready)
                        .then(|| ("tacz:fx/muzzle_flash_active".to_owned(), m.scale))
                });
            cr.cached_flash_tex = Some((item.gun_id.clone(), uploaded_len, computed));
        }
        let refit = gui::refit_camera(host.mod_screen() == Some(MOD_ID), now_millis());
        let hide_arms = refit.as_ref().is_some_and(|c| c.weight >= 0.5);
        let uploaded_gen = cr.uploaded_textures_gen;
        let mounted_hit = cr
            .cached_mounted_key
            .as_ref()
            .is_some_and(|k| crate::client_render::mounted_key_matches(k, &item, uploaded_gen));
        if !mounted_hit {
            let built = crate::client_render::mounted::mounted_on(&mut cr, &store, &item);
            cr.cached_mounted_key = Some(crate::client_render::make_mounted_key(&item, uploaded_gen));
            cr.cached_mounted = built;
        }
        let aim_fov = cr.cached_mounted.iter().find_map(|m| m.aim_fov);
        let fov_ads = if refit.is_some() { 0.0 } else { ads_linear };
        let fov_scale = hand_fov_scale(
            gun_disp.as_ref().map(|d| (d.model_fov, aim_fov.unwrap_or(d.zoom_model_fov))),
            fov_ads,
        );
        if let Some(baked) = cr.get_or_bake_gun_model(&store, &item.gun_id).cloned() {
            cr.anim_fsm.bind_model(&baked);
            let cr_ref = &mut *cr;
            // PiP lens/reticle projection reads Horizon's exact `HandDrawn::view_proj` directly.
            cr_ref.fp_scratch.view_bob = None;
            let arm_skin = if hide_arms {
                None
            } else {
                cr_ref.cached_arm_skin.as_ref().map(|(s, slim)| (s.as_str(), *slim))
            };
            let flash_tex = cr_ref
                .cached_flash_tex
                .as_ref()
                .and_then(|(_, _, f)| f.as_ref().map(|(s, sc)| (s.as_str(), *sc)));
            let muzzle = render_first_person_gun(
                event.draw,
                &baked,
                &cr_ref.anim_fsm,
                cr_ref.active_gun_uv_sprite.as_deref(),
                ads,
                ads_zoom,
                kick,
                pitch,
                sway,
                flash,
                muzzle_light_intensity,
                ammo,
                arm_skin,
                flash_tex,
                fov_scale,
                &cr_ref.cached_mounted,
                refit,
                gun_disp.as_ref().map(|d| &d.text_show),
                &mut cr_ref.fp_scratch,
            );
            cr.last_muzzle_view = muzzle.muzzle;
            cr.last_shell_view = muzzle.shell;
            if let Some(lens) = muzzle.pip_lens
                && crate::client_render::pip_scope::is_pip_enabled()
                && let Some(scope_m) = cr
                    .cached_mounted
                    .iter()
                    .find(|m| {
                        m.kind == crate::gunpack::item_data::AttachmentType::Scope
                            && m.lens_shade.is_some()
                    })
            {
                // Fully opaque once `first_person` snaps past `ads >= 0.88` (no semi-transparent
                // lens ghosting over the rifle receiver).
                let (cam_yaw, cam_pitch) = host
                    .camera()
                    .map(|c| (c.yaw, c.pitch))
                    .or_else(|| {
                        host.local_player()
                            .and_then(|p| p.entity().rotation(host))
                            .map(|r| (r[0], r[1]))
                    })
                    .unwrap_or((0.0, 0.0));
                crate::client_render::pip_scope::set_draw_frame(
                    crate::client_render::pip_scope::PipDrawFrame {
                        active: true,
                        center_ratio: lens.center_ratio,
                        radius_ratio: lens.radius_ratio,
                        lens_center_view: lens.lens_center_view,
                        lens_edge_view: lens.lens_edge_view,
                        cam_yaw,
                        cam_pitch,
                        scope_mat: lens.scope_mat,
                        hand_fov_deg: HORIZON_HAND_FOV_DEG,
                        opening: 1.0,
                        time_s: cr.elapsed_s,
                        params: scope_m.lens_params,
                        reticle: scope_m.reticle_data.clone(),
                    },
                );
            } else {
                crate::client_render::pip_scope::clear_draw_frame();
            }
            let shell_poses = muzzle.shell_poses;
            cr.last_depth_scale = muzzle.depth_scale;

            // Drain Lua `context:popShellFrom(idx)` events and spawn 3D casings in hand space
            // (1:1 with TaCZ `ShellRender` — respects bolt/pump timing and `gun_disp.shell == None`).
            let mut shell_events = std::mem::take(&mut cr.anim_fsm.shell_events);
            if shell_events.is_empty() && cr.fx_pending_shot && cr.anim_fsm.sm.0.is_none() {
                shell_events.push(0);
            }
            if !shell_events.is_empty()
                && let Some(shell_cfg) = gun_disp.as_ref().and_then(|d| d.shell.clone())
            {
                let ammo_disp = store
                    .get_gun_data(&item.gun_id)
                    .and_then(|g| store.ammo_index.get(&g.ammo))
                    .and_then(|i| cr.assets.ammo_displays.get(&i.display).cloned());
                let model_id = ammo_disp
                    .as_ref()
                    .and_then(|a| a.shell.as_ref())
                    .and_then(|s| s.model.clone())
                    .or_else(|| shell_cfg.model.clone());
                let shell_model = model_id
                    .as_ref()
                    .and_then(|mid| cr.get_or_bake_shell_model(mid));
                let tex_id = ammo_disp
                    .as_ref()
                    .and_then(|a| a.shell.as_ref())
                    .and_then(|s| s.texture.clone())
                    .or_else(|| shell_cfg.texture.clone());
                let sprite = tex_id
                    .as_ref()
                    .and_then(|t| cr.shell_sprites.get(&t.to_string()).cloned());
                let color = tex_id
                    .and_then(|t| cr.assets.get_texture(&t).map(crate::runtime::average_rgb))
                    .unwrap_or(0xD4AF37);
                for raw_idx in shell_events {
                    let idx = raw_idx.max(0) as usize;
                    let pose = shell_poses
                        .get(idx)
                        .and_then(|p| *p)
                        .or_else(|| shell_poses.first().and_then(|p| *p))
                        .unwrap_or([
                            1.0, 0.0, 0.0, 0.0,
                            0.0, 1.0, 0.0, 0.0,
                            0.0, 0.0, 1.0, 0.0,
                            0.18 * muzzle.depth_scale,
                            -0.08 * muzzle.depth_scale,
                            -0.45 * muzzle.depth_scale,
                            1.0,
                        ]);
                    cr.hand_shells.spawn(pose, &shell_cfg, color, shell_model.clone());
                    if let Some(shell) = cr.hand_shells.shells.back_mut() {
                        shell.sprite = sprite.clone();
                    }
                }
            }
            cr.last_shell_poses = shell_poses;
            cr.hand_shells.draw(event.draw, muzzle.depth_scale);

            // World-space additive muzzle flash & soft rising detached smoke (rendered in `AfterLevel`).
            let dt = cr.last_dt;
            cr.fx.tick(dt);
            if cr.fx_pending_shot {
                cr.fx_pending_shot = false;
                if let Some(m) = muzzle.muzzle
                    && let Some(player) = host.local_player()
                    && let (Some(pos), Some(rot)) =
                        (player.entity().position(host), player.entity().rotation(host))
                {
                    let eye = player.entity().eye_height(host).unwrap_or(1.62);
                    let origin = [pos[0], pos[1] + eye, pos[2]];
                    let yaw = (rot[0] as f64).to_radians();
                    let pitch_r = (rot[1] as f64).to_radians();
                    let fwd = [
                        -yaw.sin() * pitch_r.cos(),
                        -pitch_r.sin(),
                        yaw.cos() * pitch_r.cos(),
                    ];
                    let right = [-yaw.cos(), 0.0, -yaw.sin()];
                    let mut up = [
                        right[1] * fwd[2] - right[2] * fwd[1],
                        right[2] * fwd[0] - right[0] * fwd[2],
                        right[0] * fwd[1] - right[1] * fwd[0],
                    ];
                    if up[1] < 0.0 {
                        up = [-up[0], -up[1], -up[2]];
                    }
                    // Map 70° hand-FOV muzzle offset into the current world FOV (TaCZ tan-ratio trick).
                    let k = ((cr.last_world_fov_deg * 0.5).to_radians().tan()
                        / (HORIZON_HAND_FOV_DEG * 0.5).to_radians().tan()) as f64;
                    let sx = m[0] as f64 * k;
                    let sy = m[1] as f64 * k;
                    let sz = -(m[2] as f64) + 0.08;
                    let muzzle_world = [
                        origin[0] + right[0] * sx + up[0] * sy + fwd[0] * sz,
                        origin[1] + right[1] * sx + up[1] * sy + fwd[1] * sz,
                        origin[2] + right[2] * sx + up[2] * sy + fwd[2] * sz,
                    ];
                    cr.world_fx.emit_shot(
                        muzzle_world,
                        right,
                        up,
                        fwd,
                        gun_disp.as_ref().and_then(|d| d.muzzle_flash.as_ref()),
                        silenced,
                    );
                }
                // Fallback hand-pass Snowstorm particles only if our WGSL pipelines are unavailable.
                if !has_world_flash_pipeline && renew_flash && !silenced && let Some(m) = muzzle.muzzle {
                    cr.ensure_fx_defs();
                    let md = gun_disp
                        .as_ref()
                        .and_then(|d| d.muzzle_flash.clone())
                        .unwrap_or_default();
                    let mut vars = std::collections::HashMap::new();
                    vars.insert("muzzle_scale".to_owned(), md.scale as f64);
                    vars.insert("smoke_count".to_owned(), md.smoke_particle_count.unwrap_or(0.0) as f64);
                    vars.insert("smoke_size".to_owned(), md.smoke_scale.unwrap_or(0.0) as f64);
                    vars.insert("smoke_vel".to_owned(), md.initial_speed_scale.unwrap_or(0.0) as f64);
                    for id in ["tacz:muzzle_flash", "tacz:muzzle_flash_smoke"] {
                        if let Some(def) = cr.fx.def_index(id) {
                            cr.fx.emit(def, m, &vars);
                        }
                    }
                }
            }
            if !cr.fx.is_empty() {
                let bb = cr.fx.billboards();
                crate::client_render::first_person::draw_particles(event.draw, &bb, &cr.fx.defs, &cr.fx_sprites);
            }
            drop(cr);
            if switched_gun
                && let Ok(mut input) = self.client_input.lock()
            {
                input.is_aiming = false;
            }
            return Flow::Cancel;
        }
        drop(cr);
        if switched_gun
            && let Ok(mut input) = self.client_input.lock()
        {
            input.is_aiming = false;
        }
        // Model not available (yet): draw nothing rather than the vanilla placeholder icon.
        Flow::Cancel
    }

    pub(crate) fn on_player_turn(&self, host: &dyn ClientHost, event: &mut PlayerTurnEvent) -> Flow {
        if let Some(item) = self.held_gun_item_state(host) {
            let store = self.runtime.store.load_full();
            let crawling = self.client_input.lock().is_ok_and(|i| i.is_crawling);
            if let Ok(cr) = self.runtime.client_render.lock() {
                let ads = cr.aim_progress;
                let zoom = held_zoom(&cr, &store, &item);
                let by = f64::from(zoom_sensitivity(cr.base_world_fov_deg, zoom, ads));
                event.xo *= by;
                event.yo *= by;
                if crawling
                    && let Some(p) = host.local_player()
                    && let Some(rot) = p.entity().rotation(host)
                {
                    event.yo = crate::client_render::camera::clamp_crawl_pitch_delta(
                        rot[1],
                        event.yo,
                        config::DEFAULT_CRAWL_MAX_UP_ANGLE,
                        config::DEFAULT_CRAWL_MAX_DOWN_ANGLE,
                    );
                }
            }
        }
        Flow::Continue
    }

    pub(crate) fn on_compute_fov(&self, host: &dyn ClientHost, event: &mut ComputeFovEvent) {
        let Some(item) = self.held_gun_item_state(host) else {
            crate::client_render::pip_scope::clear_camera_request();
            crate::client_render::pip_scope::clear_draw_frame();
        if let Ok(mut cr) = self.runtime.client_render.lock() {
                cr.last_world_fov_deg = event.degrees;
            }
            return;
        };
        let store = self.runtime.store.load_full();
        let Ok(mut cr) = self.runtime.client_render.lock() else {
            return;
        };
        let ads = cr.aim_progress;
        let zoom = held_zoom(&cr, &store, &item);
        cr.base_world_fov_deg = event.degrees;
        let pip_scope = if cr.cached_mounted_key.as_ref().is_some_and(|(gid, atts, _)| {
            gid == &item.gun_id
                && atts.len() == item.attachments.len()
                && atts.iter().all(|(k, id, z, _)| {
                    item.attachments
                        .get(k)
                        .is_some_and(|s| &s.attachment_id == id && s.zoom_number == *z)
                })
        }) {
            cr.cached_mounted.iter().find(|m| {
                m.kind == crate::gunpack::item_data::AttachmentType::Scope && m.lens_shade.is_some()
            })
        } else {
            None
        };
        if let Some(scope_m) = pip_scope
            && ads > 0.02
            && crate::client_render::pip_scope::is_pip_enabled()
            && let Some(player) = host.local_player()
            && let (Some(pos), Some(rot)) =
                (player.entity().position(host), player.entity().rotation(host))
        {
            let eye = player.entity().eye_height(host).unwrap_or(1.62);
            let pip_fov = crate::client_render::pip_scope::compute_pip_fov_deg(
                event.degrees,
                zoom,
                crate::client_render::pip_scope::last_lens_radius_ratio(),
            );
            crate::client_render::pip_scope::set_camera_request(
                crate::client_render::pip_scope::PipCameraRequest {
                    active: true,
                    camera: [pos[0], pos[1] + eye, pos[2]],
                    yaw: rot[0],
                    pitch: rot[1],
                    roll: 0.0,
                    fov_deg: pip_fov,
                    size: crate::client_render::pip_scope::DEFAULT_PIP_SIZE,
                    thermal_mode: scope_m.lens_params.vision_mode,
                },
            );
            // True Picture-in-Picture: keep outer world FOV unzoomed while the lens magnifies.
            cr.last_world_fov_deg = event.degrees;
        } else {
            crate::client_render::pip_scope::clear_camera_request();
            let target_fov = compute_gun_fov(event.degrees, zoom, ads);
            let dt = cr.last_dt.clamp(0.001, 0.05);
            let smoothed = cr.world_fov_dynamics.update(dt, target_fov);
            event.degrees = if smoothed.is_finite() { smoothed.clamp(1.0, 179.0) } else { target_fov };
            cr.last_world_fov_deg = event.degrees;
        }
    }

    pub(crate) fn on_get_arm_pose(
        &self,
        host: &dyn ClientHost,
        event: &mut GetArmPoseEvent<'_>,
    ) -> Option<ArmPose> {
        let gun_key = *self.gun_item_key.get()?;
        if event.hand != Hand::Main || event.stack.item() != gun_key {
            return None;
        }
        let item = GunItemState::read_from_stack(event.stack)?;
        let is_local = host
            .local_player()
            .is_some_and(|p| p.entity().id() == event.entity_id);
        let (is_aiming, is_reloading) = if let Ok(mut cr) = self.runtime.client_render.lock() {
            cr.third_person_held
                .insert(event.entity_id, (item, event.humanoid.main_arm_left));
            if is_local {
                (cr.is_aiming || cr.aim_progress > 0.35, cr.anim_fsm.is_reloading())
            } else {
                (false, false)
            }
        } else {
            (false, false)
        };
        let pose = if is_reloading {
            self.arm_pose_reload.get().copied()
        } else if is_aiming {
            self.arm_pose_aim.get().copied()
        } else {
            self.arm_pose_hold.get().copied()
        };
        pose.map(ArmPose::Custom)
    }

    pub(crate) fn on_arm_pose_transform(
        &self,
        host: &dyn ClientHost,
        event: &mut ArmPoseTransformEvent<'_>,
    ) {
        let pose_kind = if Some(event.pose) == self.arm_pose_reload.get().copied() {
            ThirdPersonGunPose::Reload
        } else if Some(event.pose) == self.arm_pose_aim.get().copied() {
            ThirdPersonGunPose::Aim
        } else if Some(event.pose) == self.arm_pose_hold.get().copied() {
            ThirdPersonGunPose::Hold
        } else {
            return;
        };

        let store = self.runtime.store.load_full();
        let is_pistol = event
            .humanoid
            .main_hand
            .and_then(GunItemState::read_from_stack)
            .map(|st| {
                let cid = store
                    .normalize_gun_id(&st.gun_id)
                    .unwrap_or(st.gun_id);
                store
                    .guns_index
                    .get(&cid)
                    .is_some_and(|idx| idx.gun_type.eq_ignore_ascii_case("pistol"))
            })
            .unwrap_or(false);

        let pitch_rad = host
            .local_player()
            .and_then(|p| p.entity().rotation(host))
            .map(|rot| rot[1].to_radians())
            .unwrap_or(0.0);

        let (head_yaw_rad, reload_phase) = self
            .runtime
            .client_render
            .lock()
            .map(|cr| (cr.last_tp_head_yaw_rad, (cr.elapsed_s * 1.2).fract()))
            .unwrap_or((0.0, 0.0));

        let (right, left) = compute_third_person_arm_angles(
            head_yaw_rad,
            pitch_rad,
            pose_kind,
            is_pistol,
            event.humanoid.main_arm_left,
            reload_phase,
        );
        event.angles.right = right;
        event.angles.left = left;
    }

    pub(crate) fn on_render_player_post(&self, host: &dyn ClientHost, event: &mut RenderPlayerPostEvent<'_>) {
        let Some(parts) = event.parts else {
            return;
        };
        let store = self.runtime.store.load_full();
        let Ok(mut cr) = self.runtime.client_render.lock() else {
            return;
        };
        if event.who.local {
            cr.last_tp_head_yaw_rad = event.player.head_yaw.to_radians();
        }
        let (item, main_arm_left) = if event.who.local {
            let Some(st) = self.held_gun_item_state(host) else {
                cr.third_person_held.remove(&event.player.id);
                return;
            };
            let left = cr
                .third_person_held
                .get(&event.player.id)
                .map(|(_, l)| *l)
                .unwrap_or(false);
            (st, left)
        } else if let Some((st, left)) = cr.third_person_held.get(&event.player.id).cloned() {
            (st, left)
        } else {
            return;
        };

        let tp_scale = cr
            .assets
            .resolve_gun_display(&store, &item.gun_id)
            .map(|d| d.transform.scale.thirdperson)
            .unwrap_or([0.6, 0.6, 0.6]);
        let gun_sprite = if event.who.local {
            cr.active_gun_uv_sprite.clone()
        } else {
            let spr = cr.resolve_remote_gun_sprite(&store, &item.gun_id);
            if spr.is_none() {
                // Wait one tick for `ensure_remote_gun_uv_textures` instead of flashing white.
                return;
            }
            spr
        };
        let Some(baked) = cr.get_or_bake_gun_model(&store, &item.gun_id).cloned() else {
            return;
        };
        let is_reloading = event.who.local && cr.anim_fsm.is_reloading();
        // Reuse the local player's cached attachment list for `who.local`, and a separate
        // per-entity cache for each remote player (never mixing local attachments onto others).
        let uploaded_gen = cr.uploaded_textures_gen;
        let mounted: &[crate::client_render::mounted::Mounted] = if event.who.local {
            let reuse_cached = cr
                .cached_mounted_key
                .as_ref()
                .is_some_and(|k| crate::client_render::mounted_key_matches(k, &item, uploaded_gen));
            if !reuse_cached {
                let built = crate::client_render::mounted::mounted_on(&mut cr, &store, &item);
                cr.cached_mounted_key =
                    Some(crate::client_render::make_mounted_key(&item, uploaded_gen));
                cr.cached_mounted = built;
            }
            &cr.cached_mounted
        } else {
            let ent_id = event.player.id;
            let reuse_remote = cr
                .remote_mounted_cache
                .get(&ent_id)
                .is_some_and(|(k, _)| crate::client_render::mounted_key_matches(k, &item, uploaded_gen));
            if !reuse_remote {
                let built = crate::client_render::mounted::mounted_on(&mut cr, &store, &item);
                let key = crate::client_render::make_mounted_key(&item, uploaded_gen);
                cr.remote_mounted_cache.insert(ent_id, (key, built));
            }
            &cr.remote_mounted_cache[&ent_id].1
        };
        render_third_person_gun(
            event.draw,
            &baked,
            gun_sprite.as_deref(),
            tp_scale,
            parts,
            main_arm_left,
            item.ammo_count,
            is_reloading,
            mounted,
        );
    }

    pub(crate) fn on_camera_pose(&self, host: &dyn ClientHost, event: &mut CameraPoseEvent<'_>) {
        let Some(item) = self.held_gun_item_state(host) else {
            return;
        };
        let store = self.runtime.store.load_full();
        if let Ok(cr) = self.runtime.client_render.lock() {
            let ads = cr.ads_dynamics.value().clamp(0.0, 1.0);
            let zoom = held_zoom(&cr, &store, &item);
            let ads_scale = (1.0 - ads) + ads / zoom.max(1.0).sqrt();
            let cam_rot = cr.anim_fsm.sample_bone("camera").rotation;
            let (sub_dp, sub_dy) = cr.recoil.subtick_visual_offset();
            event.pitch = (event.pitch + sub_dp + cam_rot[0] * ads_scale).clamp(-90.0, 90.0);
            event.yaw += sub_dy + cam_rot[1] * ads_scale;
        }
    }

    pub(crate) fn on_camera_roll(&self, host: &dyn ClientHost, event: &mut CameraRollEvent) {
        let Some(item) = self.held_gun_item_state(host) else {
            return;
        };
        let store = self.runtime.store.load_full();
        if let Ok(cr) = self.runtime.client_render.lock() {
            let ads = cr.ads_dynamics.value().clamp(0.0, 1.0);
            let zoom = held_zoom(&cr, &store, &item);
            let ads_scale = (1.0 - ads) + ads / zoom.max(1.0).sqrt();
            let cam_rot = cr.anim_fsm.sample_bone("camera").rotation;
            // TaCZ `CameraRotateListener` negates roll relative to Bedrock Z rotation.
            event.roll += -cam_rot[2] * ads_scale;
        }
    }

    pub(crate) fn on_render_level_stage(&self, host: &dyn ClientHost, event: &mut RenderLevelStageEvent<'_>) {
        let camera_basis = || -> Option<([f64; 3], [f64; 3], [f64; 3])> {
            let player = host.local_player()?;
            let rot = player.entity().rotation(host)?;
            let yaw = (rot[0] as f64).to_radians();
            let pitch = (rot[1] as f64).to_radians();
            let fwd = [-yaw.sin() * pitch.cos(), -pitch.sin(), yaw.cos() * pitch.cos()];
            let right = [-yaw.cos(), 0.0, -yaw.sin()];
            let up = [
                right[1] * fwd[2] - right[2] * fwd[1],
                right[2] * fwd[0] - right[0] * fwd[2],
                right[0] * fwd[1] - right[1] * fwd[0],
            ];
            let up = if up[1] < 0.0 { [-up[0], -up[1], -up[2]] } else { up };
            Some((right, up, fwd))
        };

        if event.stage == RenderLevelStage::AfterTranslucentBlocks {
        if let Ok(mut cr) = self.runtime.client_render.lock() {
                let cr = &mut *cr;
                if config::BULLET_TRACER.get() {
                    cr.tracers.draw(event.draw);
                }
                cr.scratch_world_quads.clear();
                cr.shells.fill_quads(&mut cr.scratch_world_quads);
                let mut holes_drawn_by_pipeline = false;
                if let Some(pipe) = cr.pipeline_bullet_hole
                    && !cr.bullet_holes.holes.is_empty()
                {
                    cr.scratch_pipeline_quads.clear();
                    cr.bullet_holes.fill_pipeline_quads(&mut cr.scratch_pipeline_quads);
                    if event.draw.pipeline_quads(pipe, &cr.scratch_pipeline_quads).is_ok() {
                        holes_drawn_by_pipeline = true;
                    }
                }
                if !holes_drawn_by_pipeline {
                    cr.bullet_holes.fill_quads(&mut cr.scratch_world_quads);
                }
                if !cr.dust.puffs.is_empty()
                    && let Some((right, up, _fwd)) = camera_basis()
                {
                    cr.dust.fill_quads(right, up, &mut cr.scratch_world_quads);
                }
                if !cr.scratch_world_quads.is_empty() {
                    let _ = event.draw.quads(&cr.scratch_world_quads);
                }
                if let Some(props) = cr.props.as_ref().cloned() {
                    let cart_key = *self.runtime.target_minecart_entity_key.get_or_init(|| {
                        host.registry_entry("minecraft:entity_type", crate::props::ENTITY_TARGET_MINECART_ID)
                            .and_then(|re| re.as_entity_type_key(host))
                    });
                    let tracked = self
                        .runtime
                        .target_carts
                        .lock()
                        .map(|v| v.clone())
                        .unwrap_or_default();
                    crate::client_render::props::draw_target_minecarts(
                        host,
                        &props,
                        cart_key,
                        &tracked,
                        &mut cr.scratch_world_quads,
                        event.draw,
                    );
                }
                crate::client_render::pip_scope::sync_world_effects(&cr.bullet_holes, &cr.dust);
            }
            return;
        }

        if event.stage == RenderLevelStage::AfterLevel
            && let Ok(cr) = self.runtime.client_render.lock()
            && !cr.world_fx.is_empty()
            && let Some((right, up, fwd)) = camera_basis()
        {
            let smoke_pquads = cr.world_fx.smoke_pipeline_quads(right, up);
            if !smoke_pquads.is_empty() && config::MUZZLE_SMOKE.get() {
                let drew_smoke = cr
                    .pipeline_muzzle_smoke
                    .is_some_and(|pipe| event.draw.pipeline_quads(pipe, &smoke_pquads).is_ok());
                if !drew_smoke {
                    let fallback = cr.world_fx.smoke_fallback_quads(right, up);
                    if !fallback.is_empty() {
                        let _ = event.draw.quads(&fallback);
                    }
                }
            }
            let flash_pquads = cr.world_fx.flash_pipeline_quads(right, up, fwd);
            if !flash_pquads.is_empty()
                && let Some(pipe) = cr.pipeline_muzzle_flash
            {
                let _ = event.draw.pipeline_quads(pipe, &flash_pquads);
            }
        }
    }

    pub(crate) fn on_gui_layer_pre(&self, host: &dyn ClientHost, event: &mut GuiLayerPreEvent<'_>) -> Flow {
        if event.layer == "minecraft:crosshair"
            && let Some(item) = self.held_gun_item_state(host)
        {
            if host.mod_screen() == Some(MOD_ID) {
                return Flow::Cancel;
            }
            let store = self.runtime.store.load_full();
            let Ok(cr) = self.runtime.client_render.lock() else {
                return Flow::Cancel;
            };
            let show_crosshair = cr
                .assets
                .resolve_gun_display(&store, &item.gun_id)
                .map(|d| d.show_crosshair)
                .unwrap_or(false);
            let ch_name = crosshair_type_name(config::CROSSHAIR_TYPE.get().round().max(0.0) as usize);
            let ch_sprite_key = crosshair_sprite_id(ch_name);
            let ch_atlas_key = format!("crosshair/normal/{ch_name}");
            let crosshair_sprite = (ch_name != "empty")
                .then(|| {
                    cr.ui_atlas_sprite(&ch_atlas_key).or_else(|| {
                        cr.hud_texture_dims
                            .get(&ch_sprite_key)
                            .map(|&(w, h)| (ch_sprite_key.as_str(), w, h))
                    })
                })
                .flatten();
            let hit_marker_sprite = cr
                .ui_atlas_sprite("crosshair/hit/hit_marker")
                .or_else(|| {
                    cr.hud_texture_dims
                        .get(HIT_MARKER_SPRITE_ID)
                        .map(|&(w, h)| (HIT_MARKER_SPRITE_ID, w, h))
                });
            let hit_marker = self
                .runtime
                .hud_feedback
                .lock()
                .map(|h| h.hit_marker)
                .unwrap_or_default();
            let hide_crosshair = cr.aim_progress > 0.9
                || cr.anim_fsm.is_reloading()
                || cr.anim_fsm.hide_crosshair;
            draw_crosshair_and_markers(
                event.draw,
                now_millis(),
                hide_crosshair,
                show_crosshair && !cr.anim_fsm.hide_crosshair && !cr.anim_fsm.is_reloading(),
                4.0 + cr.recoil.visual_kick * 6.0,
                ch_name == "empty",
                crosshair_sprite,
                &hit_marker,
                hit_marker_sprite,
            );
            return Flow::Cancel;
        }
        Flow::Continue
    }

    pub(crate) fn on_screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        if let Some(keys) = self.screen_keys() {
            let store = self.runtime.store.load_full();
            let creative = local_player_is_creative(host);
            if let Ok(cr) = self.runtime.client_render.lock() {
                if storage_screen::active(host) {
                    if let Some(keys) = self.storage_keys() {
                        storage_screen::draw(host, event.draw, event.screen.mouse, &keys, &store, &cr);
                    }
                } else {
                    gui::draw(host, event.draw, event.screen.mouse, &store, keys, creative, &cr);
                }
            }
        }
    }

    pub(crate) fn on_screen_mouse_button_pressed_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        let Some(keys) = self.screen_keys() else {
            return Flow::Continue;
        };
        if event.button != 0 {
            return Flow::Continue;
        }
        let store = self.runtime.store.load_full();
        let Ok(cr) = self.runtime.client_render.lock() else {
            return Flow::Continue;
        };
        if storage_screen::active(host) {
            if let Some(keys) = self.storage_keys()
                && let Some((pos, op, slot, ammo)) = storage_screen::click(host, event.screen.mouse, &keys)
            {
                crate::net_handlers::send_storage(host, pos, op, slot, ammo);
            }
            return Flow::Cancel;
        }
        if gui::click(host, event.screen.mouse, &store, keys, &cr) {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    pub(crate) fn on_right_click_block(&self, host: HostSide<'_>, event: &mut RightClickBlockEvent<'_>) -> Flow {
        let pos = event.click.pos;
        if let HostSide::Server(shost) = host {
            let Some(player) = shost.player(event.click.player) else {
                return Flow::Continue;
            };
            let Some(level) = player.entity().level(shost) else {
                return Flow::Continue;
            };
            let held_stack = shost
                .living(player.entity())
                .and_then(|l| l.hand_item(shost, Hand::Main));
            let held_key = held_stack.as_ref().map(|s| s.item());
            let sneaking = player.entity().is_crouching(shost).unwrap_or(false);
            if held_key.is_some() && held_key == self.runtime.target_minecart_item_key.get().copied() {
                let face = event.click.hit.face;
                let spawn_pos = [
                    pos[0] as f64 + 0.5 + f64::from(face[0]),
                    pos[1] as f64 + if face[1] > 0 { 1.0 } else { 0.05 },
                    pos[2] as f64 + 0.5 + f64::from(face[2]),
                ];
                if sneaking
                    && self
                        .runtime
                        .remove_tracked_cart_near(level, [pos[0] as f64 + 0.5, pos[1] as f64 + 0.5, pos[2] as f64 + 0.5], 2.0)
                {
                    return Flow::Cancel;
                }
                let yaw = player.entity().rotation(shost).map(|r| r[0] + 180.0).unwrap_or(0.0);
                if !crate::props::spawn_target_minecart(shost, level, spawn_pos, yaw) {
                    self.runtime.spawn_tracked_cart(level, spawn_pos, yaw);
                    if !self.runtime.is_creative(shost, player)
                        && let Some(l) = shost.living(player.entity())
                    {
                        let _ = l.set_hand_item(shost, Hand::Main, None);
                    }
                }
                return Flow::Cancel;
            }
            if sneaking
                && held_stack.is_none()
                && self.runtime.remove_tracked_cart_near(
                    level,
                    [pos[0] as f64 + 0.5, pos[1] as f64 + 0.5, pos[2] as f64 + 0.5],
                    2.0,
                )
            {
                if !self.runtime.is_creative(shost, player)
                    && let Some(&k) = self.runtime.target_minecart_item_key.get()
                    && let Some(st) = ItemStack::new(k, 1)
                {
                    let _ = player.give_stack(shost, st);
                }
                return Flow::Cancel;
            }
            let Some(state) = level.block_state(shost, pos) else {
                return Flow::Continue;
            };
            let Some(name) = shost.block_state_string(state) else {
                return Flow::Continue;
            };
            let gun_key = self.runtime.gun_key.get().copied();
            let place_or_take_gun = |shost: &mut dyn mod_api::ServerHost, be: mod_api::BlockEntityRef, current_nbt: &mod_api::Compound| -> bool {
                let displayed = crate::props::read_displayed_gun_id(current_nbt);
                if displayed.is_none()
                    && let Some(st) = held_stack.as_ref()
                    && Some(st.item()) == gun_key
                    && let Some(gun_state) = GunItemState::read_from_stack(st)
                {
                    let mut nbt = mod_api::Compound::new();
                    nbt.insert("DisplayedGunId".into(), mod_api::Tag::String(gun_state.gun_id.to_string().as_str().into()));
                    if let Ok(json) = serde_json::to_string(&gun_state) {
                        nbt.insert("DisplayedGunState".into(), mod_api::Tag::String(json.as_str().into()));
                    }
                    let _ = be.merge_data(shost, nbt);
                    if let Some(l) = shost.living(player.entity()) {
                        let _ = l.set_hand_item(shost, Hand::Main, None);
                    }
                    true
                } else if let Some(gid_str) = displayed
                    && held_stack.is_none()
                {
                    if let Some(gk) = gun_key
                        && let Some(mut restored) = ItemStack::new(gk, 1)
                    {
                        let store = self.runtime.store.load_full();
                        let state_opt = crate::props::read_displayed_gun_state(current_nbt)
                            .and_then(|j| serde_json::from_str::<GunItemState>(&j).ok());
                        if let Some(gs) = state_opt {
                            let max = store
                                .get_gun_data(&gs.gun_id)
                                .map(|g| crate::gun_fsm::reload_bolt::effective_max_ammo(g, &gs, Some(&store)))
                                .unwrap_or(gs.ammo_count);
                            gs.write_to_stack(Some(shost), &mut restored, max);
                        } else if let Ok(gid) = crate::gunpack::ResourceId::parse(&gid_str) {
                            crate::gun_fsm::item_state::write_gun_request(Some(shost), &mut restored, &gid);
                        }
                        if let Some(l) = shost.living(player.entity()) {
                            let _ = l.set_hand_item(shost, Hand::Main, Some(restored));
                        }
                    }
                    let mut nbt = mod_api::Compound::new();
                    crate::props::write_displayed_gun(&mut nbt, None);
                    let _ = be.merge_data(shost, nbt);
                    true
                } else {
                    false
                }
            };
            if let Some((facing, locked, open)) = crate::props::parse_display_case(&name) {
                // Match `GunDisplayCaseBlock.java:190-196, 320-338`: sneak + empty hand toggles
                // `locked` across all connected display cases sharing the same facing (up to 512).
                if sneaking && held_key.is_none() {
                    let target_locked = !locked;
                    let group = crate::props::collect_connected_display_cases(pos, |p| {
                        let mut out = Vec::new();
                        for d in [
                            [1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1],
                        ] {
                            let np = [p[0] + d[0], p[1] + d[1], p[2] + d[2]];
                            if let Some(ns) = level.block_state(shost, np)
                                && let Some(nname) = shost.block_state_string(ns)
                                && let Some((nf, _, _)) = crate::props::parse_display_case(&nname)
                                && nf == facing
                            {
                                out.push(np);
                            }
                        }
                        out
                    });
                    let mut changed = false;
                    for gp in group {
                        if let Some(gs) = level.block_state(shost, gp)
                            && let Some(gname) = shost.block_state_string(gs)
                            && let Some((gf, _gl, go)) = crate::props::parse_display_case(&gname)
                        {
                            let next = format!(
                                "{}[facing={},locked={},open={}]",
                                crate::props::BLOCK_GUN_DISPLAY_CASE,
                                crate::workbench::FACINGS[gf],
                                target_locked,
                                go
                            );
                            if let Some(next_id) = shost.block_state_id(&next) {
                                let _ = level.set_block(
                                    shost,
                                    gp,
                                    next_id,
                                    mod_api::BlockUpdateFlags::CLIENTS
                                        | mod_api::BlockUpdateFlags::KNOWN_SHAPE,
                                );
                                changed = true;
                            }
                        }
                    }
                    if changed {
                        return Flow::Cancel;
                    }
                }
                if !locked {
                    if !sneaking
                        && open
                        && let Some(be) = shost.block_entity(level, pos)
                    {
                        let nbt = be.data(shost).unwrap_or_default();
                        if place_or_take_gun(shost, be, &nbt) {
                            return Flow::Cancel;
                        }
                    }
                    let next = format!(
                        "{}[facing={},locked={},open={}]",
                        crate::props::BLOCK_GUN_DISPLAY_CASE,
                        crate::workbench::FACINGS[facing],
                        locked,
                        !open
                    );
                    if let Some(next_id) = shost.block_state_id(&next) {
                        let _ = level.set_block(
                            shost,
                            pos,
                            next_id,
                            mod_api::BlockUpdateFlags::CLIENTS
                                | mod_api::BlockUpdateFlags::KNOWN_SHAPE,
                        );
                        return Flow::Cancel;
                    }
                }
            } else if let Some((glow, facing, _dyed)) = crate::props::parse_pegboard(&name) {
                if let Some(item_key) = held_key
                    && let Some(rgb) = self
                        .runtime
                        .dye_keys
                        .get()
                        .and_then(|v| v.iter().find(|(k, _)| *k == item_key).map(|(_, c)| *c))
                {
                    let base = if glow {
                        crate::props::BLOCK_GLOW_GUN_PEGBOARD
                    } else {
                        crate::props::BLOCK_GUN_PEGBOARD
                    };
                    let next = format!("{base}[facing={},dyed=true]", crate::workbench::FACINGS[facing]);
                    if let Some(next_id) = shost.block_state_id(&next) {
                        let _ = level.set_block(
                            shost,
                            pos,
                            next_id,
                            mod_api::BlockUpdateFlags::CLIENTS
                                | mod_api::BlockUpdateFlags::KNOWN_SHAPE,
                        );
                        if let Some(be) = shost.block_entity(level, pos) {
                            let mut nbt = mod_api::Compound::new();
                            nbt.insert("Color".into(), mod_api::Tag::Int(rgb as i32));
                            let _ = be.merge_data(shost, nbt);
                        }
                        if player.has_infinite_materials(shost) != Some(true)
                            && let Some(living) = shost.living(player.entity())
                            && let Some(hand_stack) = living.hand_item(shost, Hand::Main)
                        {
                            let _ = living.set_hand_item(shost, Hand::Main, hand_stack.shrink(1));
                        }
                        return Flow::Cancel;
                    }
                } else if let Some(be) = shost.block_entity(level, pos) {
                    let nbt = be.data(shost).unwrap_or_default();
                    if place_or_take_gun(shost, be, &nbt) {
                        return Flow::Cancel;
                    }
                }
            }
            return Flow::Continue;
        }
        let HostSide::Client(host) = host else {
            return Flow::Continue;
        };
        if self.use_storage(host, pos) {
            return Flow::Cancel;
        }
        let block = host
            .local_player()
            .and_then(|p| p.entity().level(host))
            .and_then(|level| level.block_state(host, pos))
            .and_then(|state| host.block_state_string(state))
            .map(|name| name.split('[').next().unwrap_or_default().to_owned())
            .filter(|name| {
                ["tacz:gun_smith_table", "tacz:ammo_workbench", "tacz:attachment_workbench"].contains(&name.as_str())
            });
        if let Some(block) = block
            && !host.is_key_down("key.keyboard.left.shift")
        {
            if let Some(keys) = self.screen_keys()
                && let Ok(mut cr) = self.runtime.client_render.lock()
            {
                let store = self.runtime.store.load_full();
                gui::open(host, gui::Screen::SmithTable(block), &store, keys, &mut cr);
            }
            return Flow::Cancel;
        }
        Flow::Continue
    }

    pub(crate) fn on_screen_mouse_scrolled_pre(&self, host: &dyn ClientHost, event: &mut ScreenMouseScrolledPreEvent<'_>) -> Flow {
        let store = self.runtime.store.load_full();
        if gui::scroll(host, event.scroll[1], event.screen.mouse, &store) {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    pub(crate) fn on_gui_layer_draw(&self, host: &dyn ClientHost, event: &mut GuiLayerDrawEvent<'_>) {
        if event.layer != GUN_HUD_LAYER_ID
            || !config::GUN_HUD.get()
            || host.mod_screen() == Some(MOD_ID)
        {
            return;
        }
        let Some(item) = self.held_gun_item_state(host) else {
            return;
        };
        let store = self.runtime.store.load_full();
        let Some(gd) = store.get_gun_data(&item.gun_id) else {
            return;
        };
        let max_ammo = effective_max_ammo(gd, &item, Some(&store));

        let (reserve_snap, infinite_reserve, kill_streak) = self
            .runtime
            .hud_feedback
            .lock()
            .map(|h| (h.reserve_ammo.clone(), h.infinite_reserve, h.kill_streak))
            .unwrap_or_default();
        let Ok(cr) = self.runtime.client_render.lock() else {
            return;
        };
        let reserve = if infinite_reserve {
            9999
        } else if item.uses_dummy_ammo() {
            item.dummy_ammo
        } else {
            match &reserve_snap {
                Some((ammo, count)) if ammo == &gd.ammo => *count,
                // First frame with this gun: the tick has not counted its ammo yet.
                _ => self.count_reserve_ammo(host, &gd.ammo),
            }
        };
        let disp = cr.assets.resolve_gun_display(&store, &item.gun_id);
        let ammo_style = disp.map(|d| d.ammo_count_style).unwrap_or_default();
        let has_empty = disp.and_then(|d| d.hud_empty.as_ref()).is_some();
        let empty_matches = disp
            .and_then(|d| d.hud_empty.as_ref())
            .is_some_and(|id| cr.active_hud_empty_slot_source.as_ref() == Some(id));
        let normal_matches = disp
            .and_then(|d| d.hud.as_ref())
            .is_some_and(|id| cr.active_hud_slot_source.as_ref() == Some(id));

        let chosen_id = if item.ammo_count == 0 && empty_matches {
            Some("tacz:hud_empty_active")
        } else if normal_matches {
            Some("tacz:hud_active")
        } else {
            None
        };
        let hud_sprite = chosen_id.and_then(|id| {
            cr.hud_texture_dims
                .get(id)
                .map(|&(w, h)| (id, w, h))
        });

        let has_heat = gd.heat.is_some();
        let heat_max = gd.heat.as_ref().map(|h| h.max).unwrap_or(100.0).max(1.0);

        let fm_id = fire_mode_sprite_id(item.fire_mode);
        let fm_atlas_key = fm_id.strip_prefix("tacz:").unwrap_or(fm_id);
        let fire_mode_sprite = cr.ui_atlas_sprite(fm_atlas_key).or_else(|| {
            cr.hud_texture_dims
                .get(fm_id)
                .map(|&(w, h)| (fm_id, w, h))
        });
        let heat_base_sprite = cr.ui_atlas_sprite("hud/heat_base").or_else(|| {
            cr.hud_texture_dims
                .get(HEAT_BASE_SPRITE_ID)
                .map(|&(w, h)| (HEAT_BASE_SPRITE_ID, w, h))
        });
        let heat_bar_sprite = cr.ui_atlas_sprite("hud/heat_bar").or_else(|| {
            cr.hud_texture_dims
                .get(HEAT_BAR_SPRITE_ID)
                .map(|&(w, h)| (HEAT_BAR_SPRITE_ID, w, h))
        });

        draw_gun_hud(
            event.draw,
            &GunHudDrawInput {
                ammo: item.ammo_count,
                max_ammo,
                reserve,
                infinite_reserve,
                ammo_style,
                fire_mode: item.fire_mode,
                hud_sprite,
                has_hud_empty: has_empty,
                has_heat,
                heat_ratio: item.heat_amount / heat_max,
                overheated: item.overheated,
                fire_mode_sprite,
                heat_base_sprite,
                heat_bar_sprite,
            },
        );
        if config::KILL_AMOUNT_ENABLE.get() {
            draw_kill_amount(
                event.draw,
                now_millis(),
                &kill_streak,
                config::KILL_AMOUNT_DURATION_SECOND.get(),
            );
        }
    }
}
