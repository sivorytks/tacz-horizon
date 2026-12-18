//! Timeless and Classics Zero (TaCZ 1.2.0) — native Horizon SDK port.
//!
//! Licensed under `GPL-3.0-only`, ported from upstream `MCModderAnchor/TACZ`.
//! External gunpacks are loaded at runtime from `<gamedir>/tacz/` and are never
//! embedded into the `.hmod` archive.

pub mod ballistics;
pub mod client_render;
pub mod gun_fsm;
pub mod gunpack;
pub mod network;
pub mod registry;
pub mod runtime;

use std::sync::{Arc, Mutex, OnceLock};

use mod_api::{
    ItemStack, BlocksEvent, CameraShakeEvent, ClickInput, ClientClickInputEvent, ClientHost,
    ClientTickPostEvent, ComputeFovEvent, Flow, GuiLayer, GuiLayerDrawEvent, GuiLayerPlacement,
    GuiLayerPreEvent, Hand, Hooks, Identifier, InteractionKeyMappingTriggeredEvent, ItemKey,
    ItemsEvent, RegisterGuiLayersEvent, Registrar, RegistrationContext, RenderHandEvent,
    RenderLevelStage, RenderLevelStageEvent, ServerHost, ServerTickEvent, ServerTickPhase,
};

use crate::client_render::camera::compute_gun_fov;
use crate::client_render::crosshair::draw_crosshair_and_markers;
use crate::client_render::dynamics::smooth_noise_1d;
use crate::client_render::first_person::render_first_person_gun;
use crate::client_render::hud::{
    GUN_HUD_LAYER_ID, GunHudDrawInput, draw_gun_hud, dynamic_hud_sprite_id,
};
use crate::client_render::now_millis;
use crate::gun_fsm::input::{
    ClientGunInputState, handle_client_click_input, handle_interaction_key_mapping_triggered,
    poll_client_keybinds, register_key_mappings,
};
use crate::gun_fsm::item_state::{GunItemState, read_ammo_id_from_stack};
use crate::gun_fsm::reload_bolt::effective_max_ammo;
use crate::gunpack::meta::Version;
use crate::network::handlers::{
    NetworkPacketDispatcher, RegisteredPayloads, register_payloads_with_dispatcher,
};
use crate::network::packets::ClientMessagePlayerDraw;
use crate::runtime::TaczRuntime;

/// Mod identifier matching `horizon-mod.toml`.
pub const MOD_ID: &str = "tacz";

/// Full namespaced item ID for `modern_kinetic_gun`.
pub const ITEM_MODERN_KINETIC_GUN_ID: &str = "tacz:modern_kinetic_gun";

/// Root Horizon mod entrypoint.
#[derive(Default)]
pub struct TaczMod {
    gun_item_key: OnceLock<ItemKey>,
    ammo_item_key: OnceLock<ItemKey>,
    attachment_item_key: OnceLock<ItemKey>,
    payloads: OnceLock<Arc<RegisteredPayloads>>,
    client_input: Mutex<ClientGunInputState>,
    runtime: Arc<TaczRuntime>,
}

impl TaczMod {
    fn holding_gun_item(&self, host: &dyn ClientHost) -> bool {
        let Some(gun_key) = self.gun_item_key.get().copied() else {
            return false;
        };
        host.local_player()
            .and_then(|p| host.living(p.entity()))
            .and_then(|l| l.hand_item(host, Hand::Main))
            .is_some_and(|s| s.item() == gun_key)
    }

    fn held_gun_item_state(&self, host: &dyn ClientHost) -> Option<GunItemState> {
        let gun_key = *self.gun_item_key.get()?;
        let player = host.local_player()?;
        let stack = host
            .living(player.entity())?
            .hand_item(host, Hand::Main)
            .filter(|s| s.item() == gun_key)?;
        GunItemState::read_from_stack(&stack)
    }
}

#[mod_api::horizon_mod]
impl Hooks for TaczMod {
    fn blocks(&self, _cx: &RegistrationContext, event: &mut BlocksEvent<'_>) {
        registry::declare_blocks(event);
    }

    fn items(&self, _cx: &RegistrationContext, event: &mut ItemsEvent<'_>) {
        registry::declare_items(event);
    }

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        registry::register_content(r);
        let gun_key = r.item_key(ITEM_MODERN_KINETIC_GUN_ID);
        let ammo_key = r.item_key("tacz:ammo");
        let _ = self.gun_item_key.set(gun_key);
        let _ = self.ammo_item_key.set(ammo_key);
        let _ = self.runtime.gun_key.set(gun_key);
        let _ = self.runtime.ammo_key.set(ammo_key);
        let attachment_key = r.item_key("tacz:attachment");
        let _ = self.attachment_item_key.set(attachment_key);
        r.item_part(
            attachment_key,
            crate::client_render::slot_icon::SlotIconPart {
                runtime: self.runtime.clone(),
                kind: crate::client_render::slot_icon::SlotKind::Attachment,
            },
        );
        r.item_part(
            gun_key,
            crate::client_render::slot_icon::SlotIconPart {
                runtime: self.runtime.clone(),
                kind: crate::client_render::slot_icon::SlotKind::Gun,
            },
        );
        r.item_part(
            ammo_key,
            crate::client_render::slot_icon::SlotIconPart {
                runtime: self.runtime.clone(),
                kind: crate::client_render::slot_icon::SlotKind::Ammo,
            },
        );
        let dispatcher: Arc<dyn NetworkPacketDispatcher> = self.runtime.clone();
        let registered = Arc::new(register_payloads_with_dispatcher(r, Some(dispatcher)));
        let _ = self.payloads.set(registered.clone());
        let _ = self.runtime.payloads.set(registered);
        register_key_mappings(r);
    }

    fn register_gui_layers(
        &self,
        _cx: &RegistrationContext,
        event: &mut RegisterGuiLayersEvent<'_>,
    ) {
        event.layers.push(GuiLayer {
            id: GUN_HUD_LAYER_ID.to_owned(),
            placement: GuiLayerPlacement::Above("minecraft:hotbar".to_owned()),
        });
    }

    fn build_creative_mode_tab_contents(
        &self,
        host: &mut dyn ClientHost,
        event: &mut mod_api::BuildCreativeModeTabContentsEvent<'_>,
    ) {
        use crate::gun_fsm::item_state::{write_ammo_id_to_stack, write_attachment_id_to_stack, write_gun_request};
        let tab = event.tab;
        if tab != "minecraft:combat" && tab != "minecraft:ingredients" {
            return;
        }
        let (Some(gun_key), Some(ammo_key), Some(att_key)) = (
            self.gun_item_key.get().copied(),
            self.ammo_item_key.get().copied(),
            self.attachment_item_key.get().copied(),
        ) else {
            return;
        };
        if self.runtime.store.load_full().guns_index.is_empty()
            && let Ok(ver) = Version::parse("1.21.1")
        {
            let _ = self.runtime.store.reload_from_dir(&host.instance_dir().join("tacz"), &ver);
            crate::gunpack::lang::load_from_dir(&host.instance_dir().join("tacz"));
        }
        let store = self.runtime.store.load_full();
        let before = event.items.len();
        let h: &dyn mod_api::Host = &*host;
        if tab == "minecraft:combat" {
            let mut guns: Vec<_> = store.guns_index.iter().collect();
            guns.sort_by_key(|(id, i)| (i.sort, (*id).clone()));
            for (id, _) in guns {
                if let Some(mut st) = ItemStack::new(gun_key, 1) {
                    write_gun_request(Some(h), &mut st, id);
                    event.items.push(st);
                }
            }
        } else {
            let mut ammo: Vec<_> = store.ammo_index.iter().collect();
            ammo.sort_by_key(|(id, i)| (i.sort, (*id).clone()));
            for (id, idx) in ammo {
                if let Some(mut st) = ItemStack::new(ammo_key, idx.stack_size.clamp(1, 64)) {
                    write_ammo_id_to_stack(Some(h), &mut st, id);
                    event.items.push(st);
                }
            }
            let mut atts: Vec<_> = store.attachments_index.iter().filter(|(_, i)| !i.hidden).collect();
            atts.sort_by_key(|(id, i)| (i.sort, (*id).clone()));
            for (id, _) in atts {
                if let Some(mut st) = ItemStack::new(att_key, 1) {
                    write_attachment_id_to_stack(Some(h), &mut st, id);
                    event.items.push(st);
                }
            }
        }
        // Slot textures need a mutable host to upload; do it now for every stack just added.
        let added: Vec<ItemStack> = event.items[before..].to_vec();
        if let Ok(mut cr) = self.runtime.client_render.lock() {
            cr.ensure_assets_loaded(&host.instance_dir().join("tacz"));
            for st in &added {
                let kind = if st.item() == gun_key {
                    crate::client_render::slot_icon::SlotKind::Gun
                } else if st.item() == ammo_key {
                    crate::client_render::slot_icon::SlotKind::Ammo
                } else {
                    crate::client_render::slot_icon::SlotKind::Attachment
                };
                crate::client_render::slot_icon::ensure_slot_uploaded(host, kind, st, &store, &mut cr);
            }
        }
    }

    fn server_tick(&self, host: &mut dyn ServerHost, event: &mut ServerTickEvent<'_>) {
        if matches!(event.phase, ServerTickPhase::ServerTickEnd { .. }) {
            self.runtime.server_tick(host);
        }
    }

    fn client_click_input(
        &self,
        host: &mut dyn ClientHost,
        event: &mut ClientClickInputEvent,
    ) -> Option<ClickInput> {
        let mut input = self.client_input.lock().ok()?;
        let out = handle_client_click_input(
            host,
            event,
            self.gun_item_key.get().copied(),
            &mut input,
            self.payloads.get().map(|p| p.as_ref()),
        );
        if let Ok(mut cr) = self.runtime.client_render.lock() {
            cr.is_aiming = input.is_aiming;
        }
        out
    }

    fn interaction_key_mapping_triggered(
        &self,
        host: &mut dyn ClientHost,
        event: &mut InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        handle_interaction_key_mapping_triggered(host, event, self.gun_item_key.get().copied())
    }

    fn client_tick_post(&self, host: &mut dyn ClientHost, _event: &mut ClientTickPostEvent) {
        let tacz_dir = host.instance_dir().join("tacz");
        if self.runtime.store.load_full().guns_index.is_empty()
            && let Ok(ver) = Version::parse("1.21.1")
        {
            let _ = self.runtime.store.reload_from_dir(&tacz_dir, &ver);
        }
        let store = self.runtime.store.load_full();
        let held = self.held_gun_item_state(host);

        // Upload gunpack `slot` textures for every gun/ammo stack the player carries.
        if let (Some(gun_key), Some(ammo_key), Some(player)) = (
            self.gun_item_key.get().copied(),
            self.ammo_item_key.get().copied(),
            host.local_player(),
        ) {
            let stacks = player.inventory(&*host).unwrap_or_default();
            if let Ok(mut cr) = self.runtime.client_render.lock() {
                cr.ensure_assets_loaded(&tacz_dir);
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

        if let Ok(mut cr) = self.runtime.client_render.lock() {
            let cr = &mut *cr;
            cr.ensure_assets_loaded(&tacz_dir);

            if cr.putting_away.is_some() {
                cr.pending_draw_gun = held.as_ref().map(|h| h.gun_id.clone());
                if cr.anim_fsm.state == crate::client_render::anim_fsm::GunAnimState::PutAway
                    && cr.anim_fsm.runner.finished
                {
                    cr.putting_away = None;
                    if let Some(next_gun) = cr.pending_draw_gun.take() {
                        cr.switch_held_gun(Some(host), &store, &next_gun);
                        cr.ensure_gun_uv_texture_uploaded(host, &store, &next_gun);
                        if let Some(net) = self.payloads.get() {
                            let _ = net.c2s_draw.send(host, &ClientMessagePlayerDraw { slot: 0 });
                        }
                    } else {
                        cr.last_held_gun = None;
                        cr.is_aiming = false;
                    }
                }
            } else if let Some(ref item) = held {
                if cr.last_held_gun.as_ref() != Some(&item.gun_id) {
                    cr.anim_fsm.put_away_limit_s = cr
                        .last_held_gun
                        .as_ref()
                        .and_then(|g| store.get_gun_data(g))
                        .map(|g| g.put_away_time);
                    if let Some(old_gun) = cr.last_held_gun.clone()
                        && cr.anim_fsm.trigger_put_away()
                    {
                        cr.putting_away = Some((
                            old_gun,
                            cr.active_gun_uv_sprite.clone(),
                            cr.last_held_ammo,
                        ));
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
                if let Some(disp) = cr.assets.resolve_gun_display(&store, &item.gun_id).cloned() {
                    for tex_res in [
                        disp.hud.as_ref(),
                        disp.hud_empty.as_ref(),
                        disp.muzzle_flash.as_ref().and_then(|m| m.texture.as_ref()),
                    ]
                        .into_iter()
                        .flatten()
                    {
                        let sprite_id = dynamic_hud_sprite_id(tex_res);
                        if !cr.uploaded_hud_textures.contains(&sprite_id)
                            && !cr.failed_hud_textures.contains(&sprite_id)
                        {
                            let Some(mut tex) = cr.assets.get_texture(tex_res).cloned() else {
                                log::warn!(
                                    "[tacz] hud texture '{}' not found or failed to decode for '{}'",
                                    tex_res,
                                    item.gun_id
                                );
                                cr.failed_hud_textures.insert(sprite_id);
                                continue;
                            };
                            let Ok(ident) = Identifier::parse(&sprite_id) else {
                                log::warn!("[tacz] invalid hud sprite identifier '{}'", sprite_id);
                                cr.failed_hud_textures.insert(sprite_id);
                                continue;
                            };
                            // Keep the atlas half free for the gun's 512x512 skin: HUD and flash images stay small.
                            while tex.width > 128 || tex.height > 128 {
                                tex = crate::client_render::downscale_rgba_2x(&tex);
                            }
                            match host.create_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba) {
                                Ok(()) => {
                                    log::info!(
                                        "[tacz] uploaded hud texture '{}' ({}x{})",
                                        sprite_id,
                                        tex.width,
                                        tex.height
                                    );
                                    cr.uploaded_hud_textures.insert(sprite_id.clone());
                                    cr.hud_texture_dims
                                        .insert(sprite_id, (tex.width, tex.height));
                                }
                                Err(e) => {
                                    log::warn!(
                                        "[tacz] create_dynamic_texture('{}', {}x{}) failed: {:?}",
                                        sprite_id,
                                        tex.width,
                                        tex.height,
                                        e
                                    );
                                    cr.failed_hud_textures.insert(sprite_id);
                                }
                            }
                        }
                    }
                }
                if inspect_pressed {
                    let is_empty = item.ammo_count == 0;
                    cr.anim_fsm.trigger_inspect(is_empty);
                    let disp = cr.assets.resolve_gun_display(&store, &item.gun_id).cloned();
                    let key = if is_empty { "inspect_empty" } else { "inspect" };
                    cr.sound.play_gun_sound(
                        Some(host),
                        &mut cr.assets,
                        disp.as_ref(),
                        key,
                        0.8,
                        1.0,
                        true,
                    );
                }
            } else {
                cr.anim_fsm.put_away_limit_s = cr
                    .last_held_gun
                    .as_ref()
                    .and_then(|g| store.get_gun_data(g))
                    .map(|g| g.put_away_time);
                if let Some(old_gun) = cr.last_held_gun.clone()
                    && cr.anim_fsm.trigger_put_away()
                {
                    cr.putting_away = Some((
                        old_gun,
                        cr.active_gun_uv_sprite.clone(),
                        cr.last_held_ammo,
                    ));
                    cr.pending_draw_gun = None;
                    cr.is_aiming = false;
                } else {
                    cr.last_held_gun = None;
                    cr.is_aiming = false;
                }
            }
            if let Some(ref item) = held {
                if let Some(gd) = store.get_gun_data(&item.gun_id) {
                    let max_ammo = effective_max_ammo(gd, item, Some(&store));
                    cr.set_held_item_env(item, max_ammo);
                }
                cr.upload_fx_textures(host);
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
                    cr.set_movement_env([pos[0], pos[1], pos[2]], keys);
                }
            }
            cr.tick(Some(host), &store, now_millis());
        }
    }

    fn render_hand(&self, host: &dyn ClientHost, event: &mut RenderHandEvent<'_, '_>) -> Flow {
        let store = self.runtime.store.load_full();
        let Ok(mut cr) = self.runtime.client_render.lock() else {
            return Flow::Continue;
        };
        cr.ensure_assets_loaded(&host.instance_dir().join("tacz"));
        let arm_skin: Option<(String, bool)> = host
            .local_player_arm_skin()
            .map(|(sprite, slim)| (sprite.to_owned(), slim));

        // If a weapon is currently playing its `put_away` animation, keep rendering it until finished.
        if let Some((put_gun_id, put_sprite, put_ammo)) = cr.putting_away.clone() {
            if event.render.hand == Hand::Off {
                return Flow::Cancel;
            }
            cr.advance_render_frame(Some(host), &store);
            if cr.anim_fsm.state == crate::client_render::anim_fsm::GunAnimState::PutAway
                && !cr.anim_fsm.runner.finished
                && let Some(baked) = cr.get_or_bake_gun_model(&store, &put_gun_id).cloned()
            {
                render_first_person_gun(
                    event.draw,
                    &baked,
                    &cr.anim_fsm,
                    put_sprite.as_deref(),
                    0.0,
                    0.0,
                    0.0,
                    [0.0, 0.0],
                    false,
                    put_ammo,
                    arm_skin.as_ref().map(|(s, slim)| (s.as_str(), *slim)),
                    None,
                );
                return Flow::Cancel;
            }
            return Flow::Continue;
        }

        let Some(item) = self.held_gun_item_state(host) else {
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
        cr.advance_render_frame(Some(host), &store);
        let ads = cr.ads_dynamics.value();
        let kick = cr.recoil.visual_kick;
        let pitch = cr.recoil.visual_pitch;
        let sway = [
            smooth_noise_1d(cr.elapsed_s * 1.1) * 0.004,
            smooth_noise_1d(cr.elapsed_s * 0.9 + 17.0) * 0.004,
        ];
        let renew_flash = cr
            .assets
            .resolve_gun_display(&store, &item.gun_id)
            .and_then(|d| d.muzzle_flash.as_ref())
            .is_some_and(|m| m.flash_type.as_deref() == Some("renew"));
        // `renew` flashes are particle effects, not the geometry quad.
        let flash = !renew_flash && now_millis() <= cr.muzzle_flash_until_ms;
        let ammo = item.ammo_count;
        let gun_sprite = cr.active_gun_uv_sprite.clone();
        let flash_tex: Option<(String, f32)> = cr
            .assets
            .resolve_gun_display(&store, &item.gun_id)
            .and_then(|d| d.muzzle_flash.as_ref())
            .and_then(|m| {
                let id = dynamic_hud_sprite_id(m.texture.as_ref()?);
                cr.uploaded_hud_textures.contains(&id).then_some((id, m.scale))
            });
        if let Some(baked) = cr.get_or_bake_gun_model(&store, &item.gun_id).cloned() {
            let muzzle = render_first_person_gun(
                event.draw,
                &baked,
                &cr.anim_fsm,
                gun_sprite.as_deref(),
                ads,
                kick,
                pitch,
                sway,
                flash,
                ammo,
                arm_skin.as_ref().map(|(s, slim)| (s.as_str(), *slim)),
                flash_tex.as_ref().map(|(s, scale)| (s.as_str(), *scale)),
            );
            cr.last_muzzle_view = muzzle.muzzle;
            cr.last_shell_view = muzzle.shell;
            // Muzzle flash and smoke particles from the gunpack's particle definitions.
            cr.ensure_fx_defs();
            if cr.fx_pending_shot {
                cr.fx_pending_shot = false;
                if renew_flash && let Some(m) = muzzle.muzzle {
                    let md = cr
                        .assets
                        .resolve_gun_display(&store, &item.gun_id)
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
            let dt = cr.last_dt;
            cr.fx.tick(dt);
            if !cr.fx.is_empty() {
                let bb = cr.fx.billboards();
                crate::client_render::first_person::draw_particles(event.draw, &bb, &cr.fx.defs, &cr.fx_sprites);
            }
            return Flow::Cancel;
        }
        // Model not available (yet): draw nothing rather than the vanilla placeholder icon.
        Flow::Cancel
    }

    fn compute_fov(&self, host: &dyn ClientHost, event: &mut ComputeFovEvent) {
        let Some(item) = self.held_gun_item_state(host) else {
            return;
        };
        let store = self.runtime.store.load_full();
        let Ok(cr) = self.runtime.client_render.lock() else {
            return;
        };
        let ads = cr.ads_dynamics.value();
        let iron_zoom = cr
            .assets
            .resolve_gun_display(&store, &item.gun_id)
            .map(|d| d.iron_zoom)
            .unwrap_or(1.2);
        event.degrees = compute_gun_fov(event.degrees, iron_zoom, ads);
    }

    fn camera_shake(&self, host: &dyn ClientHost, event: &mut CameraShakeEvent<'_>) {
        if self.held_gun_item_state(host).is_none() {
            return;
        }
        if let Ok(cr) = self.runtime.client_render.lock() {
            event.shake.pitch += cr.recoil.current_pitch_offset;
            event.shake.yaw += cr.recoil.current_yaw_offset;
        }
    }

    fn render_level_stage(&self, host: &dyn ClientHost, event: &mut RenderLevelStageEvent<'_>) {
        if event.stage != RenderLevelStage::AfterTranslucentBlocks {
            return;
        }
        if let Ok(cr) = self.runtime.client_render.lock() {
            cr.tracers.draw(event.draw);
            // One quad submission per view: shells and bullet holes together.
            let mut quads = cr.shells.quads();
            quads.extend(cr.bullet_holes.quads());
            if !cr.dust.puffs.is_empty()
                && let Some(player) = host.local_player()
                && let Some(rot) = player.entity().rotation(host)
            {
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
                quads.extend(cr.dust.quads(right, up));
            }
            if !quads.is_empty() {
                let _ = event.draw.quads(&quads);
            }
        }
    }

    fn gui_layer_pre(&self, host: &dyn ClientHost, event: &mut GuiLayerPreEvent<'_>) -> Flow {
        if event.layer == "minecraft:crosshair"
            && let Some(item) = self.held_gun_item_state(host)
        {
            let store = self.runtime.store.load_full();
            let Ok(cr) = self.runtime.client_render.lock() else {
                return Flow::Cancel;
            };
            let show_crosshair = cr
                .assets
                .resolve_gun_display(&store, &item.gun_id)
                .map(|d| d.show_crosshair)
                .unwrap_or(false);
            draw_crosshair_and_markers(
                event.draw,
                now_millis(),
                cr.is_aiming,
                show_crosshair,
                4.0 + cr.recoil.visual_kick * 6.0,
                &cr.hit_marker,
            );
            return Flow::Cancel;
        }
        Flow::Continue
    }

    fn gui_layer_draw(&self, host: &dyn ClientHost, event: &mut GuiLayerDrawEvent<'_>) {
        if event.layer != GUN_HUD_LAYER_ID {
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

        let reserve = if let (Some(ammo_key), Some(player)) =
            (self.ammo_item_key.get().copied(), host.local_player())
        {
            player
                .inventory(host)
                .unwrap_or_default()
                .iter()
                .filter(|s| s.item() == ammo_key && read_ammo_id_from_stack(s).as_ref() == Some(&gd.ammo))
                .map(|s| s.count())
                .sum()
        } else {
            0
        };

        let Ok(cr) = self.runtime.client_render.lock() else {
            return;
        };
        let disp = cr.assets.resolve_gun_display(&store, &item.gun_id);
        let ammo_style = disp.map(|d| d.ammo_count_style).unwrap_or_default();
        let empty_id = disp.and_then(|d| d.hud_empty.as_ref()).map(dynamic_hud_sprite_id);
        let normal_id = disp.and_then(|d| d.hud.as_ref()).map(dynamic_hud_sprite_id);

        let chosen_id = if item.ammo_count == 0 {
            empty_id.as_deref().or(normal_id.as_deref())
        } else {
            normal_id.as_deref()
        };
        let hud_sprite = chosen_id.and_then(|id| {
            cr.hud_texture_dims
                .get(id)
                .map(|&(w, h)| (id, w, h))
        });

        let has_heat = gd.heat.is_some();
        let heat_max = gd.heat.as_ref().map(|h| h.max).unwrap_or(100.0).max(1.0);

        draw_gun_hud(
            event.draw,
            &GunHudDrawInput {
                ammo: item.ammo_count,
                max_ammo,
                reserve,
                infinite_reserve: false,
                ammo_style,
                fire_mode: item.fire_mode,
                hud_sprite,
                has_hud_empty: empty_id.is_some(),
                has_heat,
                heat_ratio: item.heat_amount / heat_max,
                overheated: item.overheated,
            },
        );
    }
}
