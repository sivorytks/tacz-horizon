//! Timeless and Classics Zero (TaCZ 1.2.0) — native Horizon SDK port.
//!
//! Licensed under `GPL-3.0-only`, ported from upstream `MCModderAnchor/TACZ`.
//! External gunpacks are loaded at runtime from `<gamedir>/tacz/` and are never
//! embedded into the `.hmod` archive.

pub mod ballistics;
pub mod client_render;
pub mod config;
pub mod gun_fsm;
pub mod gunpack;
pub mod network;
pub mod registry;
pub mod runtime;
pub mod workshop;
pub mod ammo_box;
pub mod storage;
pub mod workbench;

use std::sync::{Arc, Mutex, OnceLock};

use mod_api::{
    ArmPose, ArmPoseTransformEvent, BlocksEvent, CameraPoseEvent, CameraRollEvent, ClickInput,
    ClientClickInputEvent, ClientHost, ClientResourcesReloadedEvent, ClientSetupEvent,
    ClientTickPostEvent, ComputeFovEvent, CustomArmPose, Flow, GetArmPoseEvent, GuiLayer,
    GuiLayerDrawEvent, GuiLayerPlacement, GuiLayerPreEvent, Hand, Hooks, Identifier,
    InteractionKeyMappingTriggeredEvent, ItemKey, ItemStack, ItemsEvent, PipelineBlend, PlayerTurnEvent,
    RegisterGuiLayersEvent, RegisterRenderPipelinesEvent, Registrar, RegistrationContext,
    RenderHandEvent, RenderLevelStage, RenderLevelStageEvent, RenderPipeline,
    HostSide, RenderPlayerPostEvent, RightClickBlockEvent, ScreenMouseButtonPressedPreEvent, ScreenMouseScrolledPreEvent,
    ScreenRenderPostEvent, ServerHost, ServerTickEvent, ServerTickPhase, WorldDepth,
};

use crate::client_render::storage_screen;
use crate::client_render::camera::{compute_gun_fov, zoom_sensitivity};
use crate::client_render::crosshair::draw_crosshair_and_markers;
use crate::client_render::first_person::render_first_person_gun;
use crate::client_render::hud::{
    GUN_HUD_LAYER_ID, GunHudDrawInput, draw_gun_hud, dynamic_hud_sprite_id,
};
use crate::client_render::gui;
use crate::client_render::now_millis;
use crate::client_render::sway::WeaponSwayOutput;
use crate::client_render::third_person::{
    ThirdPersonGunPose, compute_third_person_arm_angles, render_third_person_gun,
};
use crate::gun_fsm::input::{
    ClientGunInputState, handle_client_click_input, handle_interaction_key_mapping_triggered,
    poll_client_keybinds, register_key_mappings,
};
use crate::gun_fsm::item_state::GunItemState;
use crate::gun_fsm::reload_bolt::effective_max_ammo;
use crate::gunpack::meta::Version;
use crate::network::handlers::{
    NetworkPacketDispatcher, RegisteredPayloads, register_payloads_with_dispatcher,
};
use crate::network::packets::ClientMessagePlayerDraw;
use crate::runtime::TaczRuntime;

/// The hand pass of Horizon renders with vanilla's fixed 70 degree hand FOV, independent of the
/// world FOV setting, so the view model is scaled only by the gun's own `model_fov`.
pub const HORIZON_HAND_FOV_DEG: f32 = 70.0;

/// Scale that makes a gun authored for `model_fov` (`zoom_model_fov` while aiming) fill the
/// fixed hand FOV the way TaCZ's per-gun item FOV does.
pub fn hand_fov_scale(fovs: Option<(f32, f32)>, ads: f32) -> f32 {
    let (hip, zoom) = fovs.unwrap_or((60.0, 60.0));
    let ads = ads.clamp(0.0, 1.0);
    let model_fov = (hip + (zoom - hip) * ads).clamp(5.0, 110.0);
    ((HORIZON_HAND_FOV_DEG * 0.5).to_radians().tan() / (model_fov * 0.5).to_radians().tan())
        .clamp(0.75, 8.0)
}

/// The attachment type a creative tab `tacz:NN_<name>` lists.
fn attachment_tab(name: &str) -> Option<crate::gunpack::item_data::AttachmentType> {
    use crate::gunpack::item_data::AttachmentType as T;
    Some(match name {
        "scope" => T::Scope,
        "muzzle" => T::Muzzle,
        "stock" => T::Stock,
        "grip" => T::Grip,
        "extended_mag" => T::ExtendedMag,
        "laser" => T::Laser,
        _ => return None,
    })
}

/// Creative players, as the client knows them from the player list.
fn local_player_is_creative(host: &dyn ClientHost) -> bool {
    let Some(uuid) = host.local_player().map(|p| p.uuid()) else {
        return false;
    };
    host.client_session().client_tab_list().is_some_and(|list| {
        list.entries
            .iter()
            .any(|e| e.uuid == uuid && e.game_mode == mod_api::GameMode::Creative)
    })
}

/// Mod identifier matching `horizon-mod.toml`.
pub const MOD_ID: &str = "tacz";

/// Full namespaced item ID for `modern_kinetic_gun`.
pub const ITEM_MODERN_KINETIC_GUN_ID: &str = "tacz:modern_kinetic_gun";

/// Root Horizon mod entrypoint.
#[derive(Default)]
pub struct TaczMod {
    gun_item_key: OnceLock<ItemKey>,
    bench_item_keys: OnceLock<[ItemKey; 3]>,
    storage_item_keys: OnceLock<[ItemKey; 3]>,
    ammo_item_key: OnceLock<ItemKey>,
    attachment_item_key: OnceLock<ItemKey>,
    arm_pose_hold: OnceLock<CustomArmPose>,
    arm_pose_aim: OnceLock<CustomArmPose>,
    arm_pose_reload: OnceLock<CustomArmPose>,
    payloads: OnceLock<Arc<RegisteredPayloads>>,
    client_input: Mutex<ClientGunInputState>,
    runtime: Arc<TaczRuntime>,
}

impl TaczMod {
    fn screen_keys(&self) -> Option<gui::Keys> {
        Some(gui::Keys {
            gun: *self.gun_item_key.get()?,
            ammo: *self.ammo_item_key.get()?,
            attachment: *self.attachment_item_key.get()?,
        })
    }

    fn storage_keys(&self) -> Option<storage::Keys> {
        Some(storage::Keys {
            ammo: *self.ammo_item_key.get()?,
            boxed: *self.runtime.ammo_box_key.get()?,
        })
    }

    /// Right click on an ammo storage: a held box fills from it (sneaking unloads it into it), else
    /// the screen opens. Sneaking with anything else is left to the game.
    fn use_storage(&self, host: &mut dyn ClientHost, pos: [i32; 3]) -> bool {
        let is_storage = host
            .local_player()
            .and_then(|p| p.entity().level(host))
            .and_then(|level| level.block_state(host, pos))
            .and_then(|state| host.block_state_string(state))
            .is_some_and(|name| storage::parse(&name).is_some());
        let Some(keys) = self.storage_keys().filter(|_| is_storage) else {
            return false;
        };
        let sneaking = host.is_key_down("key.keyboard.left.shift");
        let boxed = host
            .local_player()
            .and_then(|p| host.living(p.entity()))
            .and_then(|l| l.hand_item(host, Hand::Main))
            .is_some_and(|s| s.item() == keys.boxed);
        if boxed {
            let op = if sneaking { storage::OP_UNLOAD_BOX } else { storage::OP_FILL_BOX };
            send_storage(host, pos, op, 0, String::new());
        } else if sneaking {
            return false;
        } else if let Ok(mut cr) = self.runtime.client_render.lock() {
            let store = self.runtime.store.load_full();
            storage_screen::open(host, pos, &keys, &store, &mut cr);
        }
        true
    }

    fn holding_gun_item(&self, host: &dyn ClientHost) -> bool {
        let Some(gun_key) = self.gun_item_key.get().copied() else {
            return false;
        };
        host.local_player()
            .and_then(|p| host.living(p.entity()))
            .and_then(|l| l.hand_item(host, Hand::Main))
            .is_some_and(|s| s.item() == gun_key)
    }

    fn count_reserve_ammo(&self, host: &dyn ClientHost, ammo: &crate::gunpack::ResourceId) -> u32 {
        let (Some(ammo_key), Some(player)) = (self.ammo_item_key.get().copied(), host.local_player())
        else {
            return 0;
        };
        let boxed = self.runtime.ammo_box_key.get().copied();
        player
            .inventory(host)
            .unwrap_or_default()
            .iter()
            .map(|s| ammo_box::rounds_in(s, ammo_key, boxed, ammo))
            .sum()
    }

    fn held_gun_item_state(&self, host: &dyn ClientHost) -> Option<GunItemState> {
        let gun_key = *self.gun_item_key.get()?;
        let player = host.local_player()?;
        let stack = host
            .living(player.entity())?
            .hand_item(host, Hand::Main)
            .filter(|s| s.item() == gun_key)?;
        let mut item = GunItemState::read_from_stack(&stack)?;
        // An inventory-fed gun's "magazine" is what the player carries.
        let store = self.runtime.store.load_full();
        if let Some(gd) = store.get_gun_data(&item.gun_id)
            && gd.reload.fed_from_inventory()
        {
            item.ammo_count = if !config::CREATIVE_CONSUMES_AMMO.get() && local_player_is_creative(host) {
                9999
            } else {
                self.count_reserve_ammo(host, &gd.ammo)
            };
        }
        Some(item)
    }
}

/// The magnification of the held gun's sight: its scope's current level, else the iron sights'.
fn held_zoom(
    cr: &crate::client_render::ClientRenderState,
    store: &crate::gunpack::store::GunPackStore,
    item: &GunItemState,
) -> f32 {
    let scope_zoom = item
        .attachments
        .get(&crate::gunpack::item_data::AttachmentType::Scope)
        .and_then(|att| {
            let idx = store.attachments_index.get(&att.attachment_id)?;
            let disp = cr.assets.attachment_displays.get(&idx.display)?;
            let z_idx = (att.zoom_number as usize) % disp.zoom.len().max(1);
            disp.zoom.get(z_idx).copied().filter(|z| *z > 1.0)
        });
    scope_zoom.unwrap_or_else(|| {
        cr.assets.resolve_gun_display(store, &item.gun_id).map(|d| d.iron_zoom).unwrap_or(1.2)
    })
}

#[mod_api::horizon_mod]
impl Hooks for TaczMod {
    fn blocks(&self, _cx: &RegistrationContext, event: &mut BlocksEvent<'_>) {
        registry::declare_blocks(event);
        registry::declare_storages(event);
    }

    fn items(&self, _cx: &RegistrationContext, event: &mut ItemsEvent<'_>) {
        registry::declare_items(event);
    }

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        registry::register_content(r);
        let _ = runtime::EXPLOSION_PARTICLE.set(r.particle_key("minecraft:explosion_emitter"));
        let gun_key = r.item_key(ITEM_MODERN_KINETIC_GUN_ID);
        let ammo_key = r.item_key("tacz:ammo");
        let _ = self.gun_item_key.set(gun_key);
        let _ = self.ammo_item_key.set(ammo_key);
        let _ = self.runtime.gun_key.set(gun_key);
        let _ = self.runtime.ammo_key.set(ammo_key);
        let ammo_box_key = r.item_key(ammo_box::ITEM);
        let _ = self.runtime.ammo_box_key.set(ammo_box_key);
        r.item_part(ammo_box_key, crate::client_render::bench::AmmoBoxPart { runtime: self.runtime.clone() });
        let benches = workbench::BENCHES.map(|b| b.0.trim_start_matches("tacz:"));
        let bench_type = r.block_entity_type("tacz:workbench").blocks(&benches).build();
        if let Err(e) = r.block_entity_part(&bench_type, crate::client_render::bench::BenchRender { runtime: self.runtime.clone() }) {
            log::warn!("[tacz] workbench renderer refused: {e}");
        }
        for (at, (id, _)) in workbench::BENCHES.iter().enumerate() {
            let block = r.block_key(id);
            r.block_part(block, workbench::BenchBlock);
            let item = r.item_key(id);
            r.item_part(item, crate::client_render::bench::BenchIcon { at });
            r.item_part(item, workbench::BenchBlock);
        }
        let storages = storage::STORAGES.map(|s| s.0.trim_start_matches("tacz:"));
        let storage_type = r.block_entity_type("tacz:ammo_storage").blocks(&storages).build();
        if let Err(e) = r.block_entity_part(&storage_type, crate::client_render::bench::StorageRender { runtime: self.runtime.clone() }) {
            log::warn!("[tacz] ammo storage renderer refused: {e}");
        }
        for (tier, (id, _)) in storage::STORAGES.iter().enumerate() {
            let block = r.block_key(id);
            r.block_part(block, storage::StorageBlock);
            let item = r.item_key(id);
            r.item_part(item, crate::client_render::bench::StorageItem { tier });
        }
        let _ = self.storage_item_keys.set(storage::STORAGES.map(|(id, _)| r.item_key(id)));
        let _ = self.bench_item_keys.set(workbench::BENCHES.map(|(id, _)| r.item_key(id)));
        let attachment_key = r.item_key("tacz:attachment");
        let _ = self.attachment_item_key.set(attachment_key);
        r.item_part(
            attachment_key,
            crate::client_render::attach_tip::AttachmentTip { runtime: self.runtime.clone(), gun_key },
        );
        let _ = self.runtime.attachment_key.set(attachment_key);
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
        for (tab, kind, id) in registry::TAB_ICONS {
            let key = r.item_key(&format!("tacz:icon_{tab}"));
            r.item_part(
                key,
                crate::client_render::slot_icon::TabIconPart {
                    runtime: self.runtime.clone(),
                    kind,
                    id,
                },
            );
        }
        let dispatcher: Arc<dyn NetworkPacketDispatcher> = self.runtime.clone();
        let registered = Arc::new(register_payloads_with_dispatcher(r, Some(dispatcher)));
        let _ = self.payloads.set(registered.clone());
        let _ = self.runtime.payloads.set(registered);
        let _ = self
            .arm_pose_hold
            .set(r.register_arm_pose("tacz:gun_hold", true, true));
        let _ = self
            .arm_pose_aim
            .set(r.register_arm_pose("tacz:gun_aim", true, true));
        let _ = self
            .arm_pose_reload
            .set(r.register_arm_pose("tacz:gun_reload", true, true));
        register_key_mappings(r);
        config::register(r);
        workshop::register_materials(r);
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

    fn register_render_pipelines(
        &self,
        _cx: &RegistrationContext,
        event: &mut RegisterRenderPipelinesEvent<'_>,
    ) {
        for (id, blend) in [
            ("tacz:muzzle_flash", PipelineBlend::Additive),
            ("tacz:muzzle_smoke", PipelineBlend::Translucent),
            ("tacz:bullet_hole", PipelineBlend::Translucent),
        ] {
            let ident = Identifier::parse(id).unwrap();
            event.pipelines.push(
                RenderPipeline::new(ident.clone(), ident, blend, WorldDepth::Tested).optional(),
            );
        }
    }

    fn client_setup(&self, host: &mut dyn ClientHost, _event: &mut ClientSetupEvent) {
        if let Ok(mut cr) = self.runtime.client_render.lock() {
            cr.resolve_render_pipelines(host);
        }
    }

    fn client_resources_reloaded(
        &self,
        host: &mut dyn ClientHost,
        _event: &mut ClientResourcesReloadedEvent,
    ) {
        if let Ok(mut cr) = self.runtime.client_render.lock() {
            cr.resolve_render_pipelines(host);
        }
    }

    fn build_creative_mode_tab_contents(
        &self,
        host: &mut dyn ClientHost,
        event: &mut mod_api::BuildCreativeModeTabContentsEvent<'_>,
    ) {
        use crate::gun_fsm::item_state::{write_ammo_id_to_stack, write_attachment_id_to_stack, write_gun_request};
        let Some(tab) = event.tab.strip_prefix("tacz:").and_then(|t| t.split_once('_')).map(|(_, t)| t)
        else {
            return;
        };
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
        if tab == "ammo" {
            let mut ammo: Vec<_> = store.ammo_index.iter().collect();
            ammo.sort_by_key(|(id, i)| (i.sort, (*id).clone()));
            for (id, idx) in ammo {
                if let Some(mut st) = ItemStack::new(ammo_key, idx.stack_size.clamp(1, 64)) {
                    write_ammo_id_to_stack(Some(h), &mut st, id);
                    event.items.push(st);
                }
            }
            if let Some(boxed) = self.runtime.ammo_box_key.get().copied() {
                use ammo_box::BoxData;
                let tier = |level| BoxData { level, ..BoxData::default() };
                for data in [
                    tier(0),
                    tier(1),
                    tier(2),
                    BoxData { creative: true, ..BoxData::default() },
                    BoxData { all_types: true, ..BoxData::default() },
                ] {
                    if let Some(mut st) = ItemStack::new(boxed, 1) {
                        data.write(&mut st);
                        event.items.push(st);
                    }
                }
            }
        } else if let Some(kind) = attachment_tab(tab) {
            let mut atts: Vec<_> = store
                .attachments_index
                .iter()
                .filter(|(_, i)| !i.hidden && i.attachment_type == kind)
                .collect();
            atts.sort_by_key(|(id, i)| (i.sort, (*id).clone()));
            for (id, _) in atts {
                if let Some(mut st) = ItemStack::new(att_key, 1) {
                    write_attachment_id_to_stack(Some(h), &mut st, id);
                    event.items.push(st);
                }
            }
        } else {
            let mut guns: Vec<_> = store
                .guns_index
                .iter()
                .filter(|(_, i)| i.gun_type.eq_ignore_ascii_case(tab))
                .collect();
            guns.sort_by_key(|(id, i)| (i.sort, (*id).clone()));
            for (id, _) in guns {
                if let Some(mut st) = ItemStack::new(gun_key, 1) {
                    write_gun_request(Some(h), &mut st, id);
                    event.items.push(st);
                }
            }
        }
        // Slot textures need a mutable host to upload; do it now for every stack just added.
        let added: Vec<ItemStack> = event.items[before..].to_vec();
        if let Ok(mut cr) = self.runtime.client_render.lock() {
            cr.ensure_assets_loaded(&host.instance_dir().join("tacz"));
            crate::client_render::slot_icon::ensure_tab_icons_uploaded(host, &store, &mut cr);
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
        config::refresh(host);
        let tacz_dir = host.instance_dir().join("tacz");
        if self.runtime.store.load_full().guns_index.is_empty()
            && let Ok(ver) = Version::parse("1.21.1")
        {
            let _ = self.runtime.store.reload_from_dir(&tacz_dir, &ver);
        }
        let store = self.runtime.store.load_full();
        let Some(player) = host.local_player() else {
            if let Ok(mut input) = self.client_input.lock() {
                input.is_aiming = false;
                input.attack_up_streak = 0;
                input.is_crawling = false;
                input.use_up_streak = 0;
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
        if let Ok(mut cr) = self.runtime.client_render.lock() {
            cr.ensure_assets_loaded(&host.instance_dir().join("tacz"));
            crate::client_render::bench::prepare(host, &mut cr);
            cr.reserve_ammo = reserve;
            cr.infinite_reserve =
                !config::CREATIVE_CONSUMES_AMMO.get() && local_player_is_creative(host);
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
                cr.ensure_assets_loaded(&tacz_dir);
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

        // TaCZ `AutoReload`: one request per empty magazine.
        if config::AUTO_RELOAD.get()
            && let Some(item) = held.as_ref()
            && item.ammo_count == 0
            && !item.has_bullet_in_barrel
            && self.runtime.client_render.lock().is_ok_and(|cr| !cr.anim_fsm.is_reloading())
            && let Some(net) = self.payloads.get()
        {
            let base = self.client_input.lock().map(|i| i.base_timestamp_ms).unwrap_or(0);
            let _ = net.c2s_reload.send(
                host,
                &crate::network::packets::ClientMessageReloadGun {
                    timestamp: now_millis().saturating_sub(base),
                },
            );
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

        if held.is_some()
            && host.consume_click(MOD_ID, crate::gun_fsm::input::KEY_REFIT)
            && let Some(keys) = self.screen_keys()
            && let Ok(mut cr) = self.runtime.client_render.lock()
        {
            gui::open(host, gui::Screen::Refit, &store, keys, &mut cr);
        }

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
                        let pa_s = cr.anim_fsm.put_away_limit_s.unwrap_or(0.4).max(0.05);
                        cr.put_away_until_ms = now_millis() + (pa_s * 1000.0).round() as i64;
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
                if inspect_pressed
                    && !cr.is_aiming
                    && cr.ads_dynamics.value() < 0.99
                    && cr.anim_fsm.can_start_inspect()
                {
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
                    let pa_s = cr.anim_fsm.put_away_limit_s.unwrap_or(0.4).max(0.05);
                    cr.put_away_until_ms = now_millis() + (pa_s * 1000.0).round() as i64;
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
                    cr.anim_fsm.reset();
                }
            }
            if let Some(ref item) = held {
                if let Some(gd) = store.get_gun_data(&item.gun_id) {
                    let max_ammo = effective_max_ammo(gd, item, Some(&store));
                    cr.set_held_item_env(item, max_ammo);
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
                    let is_sprinting = player.entity().is_sprinting(host).unwrap_or(false);
                    let flying = player.abilities(host).is_some_and(|a| a.flying);
                    let on_ground = !flying && player.entity().on_ground(host).unwrap_or(true);
                    cr.set_movement_env([pos[0], pos[1], pos[2]], keys, is_sprinting, on_ground);
                }
            }
            cr.tick(Some(host), &store, now_millis());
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

    fn block_drops(&self, level: &dyn mod_api::LevelHost, event: &mut mod_api::BlockDropsEvent<'_>) -> Flow {
        if let Some(entity) = event.block_entity
            && level.state_string(event.state).and_then(|s| storage::parse(&s)).is_some()
            && let Some(data) = level.block_entity_data(entity)
        {
            for drop in event.drops.iter_mut() {
                storage::keep_contents(&data, &mut drop.stack);
            }
        }
        Flow::Continue
    }

    fn item_stacked_on_other(
        &self,
        _context: &dyn mod_api::LoopContext,
        event: &mut mod_api::ItemStackedOnOtherEvent<'_, '_>,
    ) -> Flow {
        let (Some(boxed), Some(loose)) = (
            self.runtime.ammo_box_key.get().copied(),
            self.ammo_item_key.get().copied(),
        ) else {
            return Flow::Continue;
        };
        if event.event.primary {
            return Flow::Continue;
        }
        let Some(mut carried) = event.event.carried.get().filter(|s| s.item() == boxed).cloned() else {
            return Flow::Continue;
        };
        let store = self.runtime.store.load_full();
        if !ammo_box::click(&store, loose, &mut carried, &mut *event.event.clicked) {
            return Flow::Continue;
        }
        event.event.carried.set(Some(carried));
        event.event.cancellation_result = true;
        event.cancelled = true;
        Flow::Cancel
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
            if host.playing() {
                cr.advance_render_frame(Some(host), &store);
            }
            let still_putting_away = now_millis() < cr.put_away_until_ms
                && cr.anim_fsm.state == crate::client_render::anim_fsm::GunAnimState::PutAway
                && !cr.anim_fsm.runner.finished;
            if still_putting_away
                && let Some(baked) = cr.get_or_bake_gun_model(&store, &put_gun_id).cloned()
            {
                render_first_person_gun(
                    event.draw,
                    &baked,
                    &cr.anim_fsm,
                    put_sprite.as_deref(),
                    0.0,
                    1.2,
                    0.0,
                    0.0,
                    WeaponSwayOutput::default(),
                    false,
                    0.0,
                    put_ammo,
                    arm_skin.as_ref().map(|(s, slim)| (s.as_str(), *slim)),
                    None,
                    hand_fov_scale(
                        cr.assets
                            .resolve_gun_display(&store, &put_gun_id)
                            .map(|d| (d.model_fov, d.zoom_model_fov)),
                        0.0,
                    ),
                    &[],
                    None,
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
        // Trigger `draw` immediately before the very first frame renders when switching onto a gun
        // slot, avoiding any 1-frame..0.5s static `idle` flash before `client_tick_post` runs.
        if cr.last_held_gun.as_ref() != Some(&item.gun_id) {
            if let Some(gd) = store.get_gun_data(&item.gun_id) {
                let max_ammo = effective_max_ammo(gd, &item, Some(&store));
                cr.set_held_item_env(&item, max_ammo);
                cr.anim_fsm.env.put_away_time = gd.put_away_time.max(0.0) as f64;
            }
            cr.switch_held_gun(Some(host), &store, &item.gun_id);
            cr.pending_draw_packet = true;
            cr.is_aiming = false;
        } else if host.playing() {
            cr.advance_render_frame(Some(host), &store);
        }
        let ads = cr.ads_dynamics.value();
        let kick = cr.recoil.visual_kick;
        let pitch = cr.recoil.visual_pitch;
        let sway = cr.sway.frame(event.render.partial, ads);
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
                let id = att.attachment_id.path().to_ascii_lowercase();
                id.contains("silence") || id.contains("suppress")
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
        let gun_sprite = cr.active_gun_uv_sprite.clone();
        let flash_tex: Option<(String, f32)> = gun_disp
            .as_ref()
            .and_then(|d| d.muzzle_flash.as_ref())
            .and_then(|m| {
                let id = dynamic_hud_sprite_id(m.texture.as_ref()?);
                cr.uploaded_hud_textures.contains(&id).then_some((id, m.scale))
            });
        let refit = gui::refit_camera(host.mod_screen() == Some(MOD_ID), now_millis());
        // The hands let go while the gun is being looked over.
        let arm_skin = arm_skin.filter(|_| refit.as_ref().is_none_or(|c| c.weight < 0.5));
        let mounted = crate::client_render::mounted::mounted_on(&mut cr, &store, &item);
        let aim_fov = mounted.iter().find_map(|m| m.aim_fov);
        let fov_scale = hand_fov_scale(
            gun_disp.as_ref().map(|d| (d.model_fov, aim_fov.unwrap_or(d.zoom_model_fov))),
            ads,
        );
        if let Some(baked) = cr.get_or_bake_gun_model(&store, &item.gun_id).cloned() {
            let muzzle = render_first_person_gun(
                event.draw,
                &baked,
                &cr.anim_fsm,
                gun_sprite.as_deref(),
                ads,
                ads_zoom,
                kick,
                pitch,
                sway,
                flash,
                muzzle_light_intensity,
                ammo,
                arm_skin.as_ref().map(|(s, slim)| (s.as_str(), *slim)),
                flash_tex.as_ref().map(|(s, scale)| (s.as_str(), *scale)),
                fov_scale,
                &mounted,
                refit,
            );
            cr.last_muzzle_view = muzzle.muzzle;
            cr.last_shell_view = muzzle.shell;
            cr.last_shell_poses = muzzle.shell_poses.clone();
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
                    let pose = muzzle
                        .shell_poses
                        .get(idx)
                        .and_then(|p| *p)
                        .or_else(|| muzzle.shell_poses.first().and_then(|p| *p))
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
            return Flow::Cancel;
        }
        // Model not available (yet): draw nothing rather than the vanilla placeholder icon.
        Flow::Cancel
    }

    fn player_turn(&self, host: &dyn ClientHost, event: &mut PlayerTurnEvent) -> Flow {
        if let Some(item) = self.held_gun_item_state(host) {
            let store = self.runtime.store.load_full();
            if let Ok(cr) = self.runtime.client_render.lock() {
                let ads = cr.ads_dynamics.value();
                let zoom = held_zoom(&cr, &store, &item);
                let by = f64::from(zoom_sensitivity(cr.base_world_fov_deg, zoom, ads));
                event.xo *= by;
                event.yo *= by;
            }
        }
        Flow::Continue
    }

    fn compute_fov(&self, host: &dyn ClientHost, event: &mut ComputeFovEvent) {
        let Some(item) = self.held_gun_item_state(host) else {
            if let Ok(mut cr) = self.runtime.client_render.lock() {
                cr.last_world_fov_deg = event.degrees;
            }
            return;
        };
        let store = self.runtime.store.load_full();
        let Ok(mut cr) = self.runtime.client_render.lock() else {
            return;
        };
        let ads = cr.ads_dynamics.value();
        let zoom = held_zoom(&cr, &store, &item);
        cr.base_world_fov_deg = event.degrees;
        event.degrees = compute_gun_fov(event.degrees, zoom, ads);
        cr.last_world_fov_deg = event.degrees;
    }

    fn get_arm_pose(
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
                (cr.is_aiming || cr.ads_dynamics.value() > 0.35, cr.anim_fsm.is_reloading())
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

    fn arm_pose_transform(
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

    fn render_player_post(&self, host: &dyn ClientHost, event: &mut RenderPlayerPostEvent<'_>) {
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
            None
        };
        let is_reloading = event.who.local && cr.anim_fsm.is_reloading();
        // Attachment textures are only uploaded for the gun in the local player's hand.
        let mounted = crate::client_render::mounted::mounted_on(&mut cr, &store, &item);
        let Some(baked) = cr.get_or_bake_gun_model(&store, &item.gun_id).cloned() else {
            return;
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
            &mounted,
        );
    }

    fn camera_pose(&self, host: &dyn ClientHost, event: &mut CameraPoseEvent<'_>) {
        let Some(item) = self.held_gun_item_state(host) else {
            return;
        };
        let store = self.runtime.store.load_full();
        if let Ok(cr) = self.runtime.client_render.lock() {
            let ads = cr.ads_dynamics.value().clamp(0.0, 1.0);
            let zoom = cr
                .assets
                .resolve_gun_display(&store, &item.gun_id)
                .map(|d| d.iron_zoom)
                .unwrap_or(1.2);
            let ads_scale = ((1.0 - ads) + ads / zoom.max(1.0).sqrt()).clamp(0.25, 1.0);
            let cam_rot = cr.anim_fsm.sample_bone("camera").rotation;
            let (sub_dp, sub_dy) = cr.recoil.subtick_visual_offset();
            event.pitch = (event.pitch + sub_dp + cam_rot[0] * ads_scale).clamp(-90.0, 90.0);
            event.yaw += sub_dy + cam_rot[1] * ads_scale;
        }
    }

    fn camera_roll(&self, host: &dyn ClientHost, event: &mut CameraRollEvent) {
        let Some(item) = self.held_gun_item_state(host) else {
            return;
        };
        let store = self.runtime.store.load_full();
        if let Ok(cr) = self.runtime.client_render.lock() {
            let ads = cr.ads_dynamics.value().clamp(0.0, 1.0);
            let zoom = cr
                .assets
                .resolve_gun_display(&store, &item.gun_id)
                .map(|d| d.iron_zoom)
                .unwrap_or(1.2);
            let ads_scale = ((1.0 - ads) + ads / zoom.max(1.0).sqrt()).clamp(0.25, 1.0);
            let cam_rot = cr.anim_fsm.sample_bone("camera").rotation;
            // TaCZ `CameraRotateListener` negates roll relative to Bedrock Z rotation.
            event.roll += -cam_rot[2] * ads_scale;
        }
    }

    fn render_level_stage(&self, host: &dyn ClientHost, event: &mut RenderLevelStageEvent<'_>) {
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
            if let Ok(cr) = self.runtime.client_render.lock() {
                if config::BULLET_TRACER.get() {
                    cr.tracers.draw(event.draw);
                }
                let mut quads = cr.shells.quads();
                let mut holes_drawn_by_pipeline = false;
                if let Some(pipe) = cr.pipeline_bullet_hole
                    && !cr.bullet_holes.holes.is_empty()
                {
                    let pquads = cr.bullet_holes.pipeline_quads();
                    if event.draw.pipeline_quads(pipe, &pquads).is_ok() {
                        holes_drawn_by_pipeline = true;
                    }
                }
                if !holes_drawn_by_pipeline {
                    quads.extend(cr.bullet_holes.quads());
                }
                if !cr.dust.puffs.is_empty()
                    && let Some((right, up, _fwd)) = camera_basis()
                {
                    quads.extend(cr.dust.quads(right, up));
                }
                if !quads.is_empty() {
                    let _ = event.draw.quads(&quads);
                }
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

    fn gui_layer_pre(&self, host: &dyn ClientHost, event: &mut GuiLayerPreEvent<'_>) -> Flow {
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
            draw_crosshair_and_markers(
                event.draw,
                now_millis(),
                cr.is_aiming || cr.anim_fsm.hide_crosshair,
                show_crosshair,
                4.0 + cr.recoil.visual_kick * 6.0,
                &cr.hit_marker,
            );
            return Flow::Cancel;
        }
        Flow::Continue
    }

    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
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

    fn screen_mouse_button_pressed_pre(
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
                send_storage(host, pos, op, slot, ammo);
            }
            return Flow::Cancel;
        }
        if gui::click(host, event.screen.mouse, &store, keys, &cr) {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    fn right_click_block(&self, host: HostSide<'_>, event: &mut RightClickBlockEvent<'_>) -> Flow {
        let HostSide::Client(host) = host else {
            return Flow::Continue;
        };
        let pos = event.click.pos;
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

    fn screen_mouse_scrolled_pre(&self, host: &dyn ClientHost, event: &mut ScreenMouseScrolledPreEvent<'_>) -> Flow {
        let store = self.runtime.store.load_full();
        if gui::scroll(host, event.scroll[1], event.screen.mouse, &store) {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    fn gui_layer_draw(&self, host: &dyn ClientHost, event: &mut GuiLayerDrawEvent<'_>) {
        if event.layer != GUN_HUD_LAYER_ID || !config::GUN_HUD.get() {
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

        let Ok(cr) = self.runtime.client_render.lock() else {
            return;
        };
        let reserve = match &cr.reserve_ammo {
            _ if cr.infinite_reserve => 9999,
            Some((ammo, count)) if ammo == &gd.ammo => *count,
            // First frame with this gun: the tick has not counted its ammo yet.
            _ => self.count_reserve_ammo(host, &gd.ammo),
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

fn send_storage(host: &dyn ClientHost, pos: [i32; 3], op: u8, slot: usize, ammo_id: String) {
    let packet = network::sync_packets::ClientMessageStorage {
        x: pos[0],
        y: pos[1],
        z: pos[2],
        op: i32::from(op),
        slot: slot as i32,
        ammo_id,
    };
    if let Ok(bytes) = mod_api::encode_payload(&packet, 4096) {
        let _ = host.queue_payload_to_server(&mod_api::PayloadId(network::sync_packets::ID_C2S_STORAGE.into()), mod_api::PayloadBytes(bytes));
    }
}
