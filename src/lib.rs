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
pub mod props;
pub mod storage;
pub mod workbench;
mod client_hooks;
mod net_handlers;
#[cfg(test)]
mod qa_tests;

use std::sync::{Arc, Mutex, OnceLock};

use mod_api::{
    ArmPose, ArmPoseTransformEvent, BlocksEvent, CameraPoseEvent, CameraRollEvent, ClickInput,
    ClientClickInputEvent, ClientHost, ClientResourcesReloadedEvent, ClientSetupEvent,
    ClientTickPostEvent, ComputeFovEvent, CustomArmPose, Flow, GetArmPoseEvent, GuiLayer,
    GuiLayerDrawEvent, GuiLayerPlacement, GuiLayerPreEvent, Hand, Hooks, Identifier,
    InstanceDirectory, InteractionKeyMappingTriggeredEvent, ItemKey, ItemStack, ItemsEvent,
    PipelineBlend, PlayerTurnEvent, RegisterCommandsEvent, RegisterGuiLayersEvent,
    RegisterRenderPipelinesEvent, RegisterSpriteSourcesEvent, RegisterTextureAtlasesEvent,
    Registrar, RegistrationContext, RenderHandEvent, RenderLevelStageEvent, RenderPipeline,
    HostSide, RenderPlayerPostEvent, RightClickBlockEvent, RunModCommandEvent,
    ScreenMouseButtonPressedPreEvent, ScreenMouseScrolledPreEvent, ScreenRenderPostEvent,
    ServerHost, ServerTickEvent, ServerTickPhase, SpriteSourceEvent, TextureAtlas,
    TextureAtlasRegistration, TextureAtlasStitchedEvent, WorldDepth,
};

use crate::client_render::storage_screen;
use crate::client_render::hud::GUN_HUD_LAYER_ID;
use crate::client_render::gui;
use crate::gun_fsm::input::{
    ClientGunInputState, handle_client_click_input, handle_interaction_key_mapping_triggered,
    register_key_mappings,
};
use crate::gun_fsm::item_state::GunItemState;
use crate::net_handlers::send_storage;
use crate::network::handlers::{
    NetworkPacketDispatcher, RegisteredPayloads, register_payloads_with_dispatcher,
};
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
pub(crate) fn local_player_is_creative(host: &dyn ClientHost) -> bool {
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
    pub(crate) gun_item_key: OnceLock<ItemKey>,
    pub(crate) bench_item_keys: OnceLock<[ItemKey; 3]>,
    pub(crate) storage_item_keys: OnceLock<[ItemKey; 3]>,
    pub(crate) ammo_item_key: OnceLock<ItemKey>,
    pub(crate) attachment_item_key: OnceLock<ItemKey>,
    pub(crate) arm_pose_hold: OnceLock<CustomArmPose>,
    pub(crate) arm_pose_aim: OnceLock<CustomArmPose>,
    pub(crate) arm_pose_reload: OnceLock<CustomArmPose>,
    pub(crate) payloads: OnceLock<Arc<RegisteredPayloads>>,
    pub(crate) client_input: Mutex<ClientGunInputState>,
    pub(crate) runtime: Arc<TaczRuntime>,
}

impl TaczMod {
    pub(crate) fn screen_keys(&self) -> Option<gui::Keys> {
        Some(gui::Keys {
            gun: *self.gun_item_key.get()?,
            ammo: *self.ammo_item_key.get()?,
            attachment: *self.attachment_item_key.get()?,
        })
    }

    pub(crate) fn storage_keys(&self) -> Option<storage::Keys> {
        Some(storage::Keys {
            ammo: *self.ammo_item_key.get()?,
            boxed: *self.runtime.ammo_box_key.get()?,
        })
    }

    /// Right click on an ammo storage: a held box fills from it (sneaking unloads it into it), else
    /// the screen opens. Sneaking with anything else is left to the game.
    pub(crate) fn use_storage(&self, host: &mut dyn ClientHost, pos: [i32; 3]) -> bool {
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

    pub(crate) fn holding_gun_item(&self, host: &dyn ClientHost) -> bool {
        let Some(gun_key) = self.gun_item_key.get().copied() else {
            return false;
        };
        host.local_player()
            .and_then(|p| host.living(p.entity()))
            .and_then(|l| l.hand_item(host, Hand::Main))
            .is_some_and(|s| s.item() == gun_key)
    }

    pub(crate) fn count_reserve_ammo(&self, host: &dyn ClientHost, ammo: &crate::gunpack::ResourceId) -> u32 {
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

    pub(crate) fn held_gun_item_state(&self, host: &dyn ClientHost) -> Option<GunItemState> {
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
            item.ammo_count = if local_player_is_creative(host) {
                9999
            } else {
                self.count_reserve_ammo(host, &gd.ammo)
            };
        }
        Some(item)
    }
}

/// The magnification of the held gun's sight: its scope's current level, else the iron sights'.
pub(crate) fn held_zoom(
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
        registry::declare_props(event);
    }

    fn items(&self, _cx: &RegistrationContext, event: &mut ItemsEvent<'_>) {
        registry::declare_items(event);
    }

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        registry::register_content(r);
        let _ = runtime::EXPLOSION_PARTICLE.set(r.particle_key("minecraft:explosion_emitter"));
        let _ = runtime::BLOCK_PARTICLE.set(r.particle_key("minecraft:block"));
        let _ = runtime::LAVA_PARTICLE.set(r.particle_key("minecraft:lava"));
        let mut trail_keys = std::collections::HashMap::new();
        for name in [
            "campfire_signal_smoke",
            "campfire_cosy_smoke",
            "smoke",
            "large_smoke",
            "flame",
            "soul_fire_flame",
            "cloud",
            "crit",
            "end_rod",
            "explosion",
            "poof",
            "white_ash",
            "ash",
            "dragon_breath",
        ] {
            let full = format!("minecraft:{name}");
            trail_keys.insert(name.to_owned(), r.particle_key(&full));
        }
        let _ = runtime::TRAIL_PARTICLES.set(trail_keys);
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

        // Prop blocks (`target`, `statue`, `gun_pegboard`, `glow_gun_pegboard`, `gun_display_case`)
        // and `target_minecart` item.
        let target_type = r.block_entity_type("tacz:target").blocks(&["target"]).build();
        if let Err(e) = r.block_entity_part(
            &target_type,
            crate::client_render::props::TargetRender { runtime: self.runtime.clone() },
        ) {
            log::warn!("[tacz] target renderer refused: {e}");
        }
        let target_block = r.block_key(props::BLOCK_TARGET);
        let target_item = r.item_key(props::BLOCK_TARGET);
        r.block_part(target_block, props::FacingPropBlock);
        r.item_part(
            target_item,
            crate::client_render::props::PropIcon { sprite: "tacz:prop/target_icon", size: 32.0 },
        );

        let statue_type = r.block_entity_type("tacz:statue").blocks(&["statue"]).build();
        if let Err(e) = r.block_entity_part(
            &statue_type,
            crate::client_render::props::StatueRender { runtime: self.runtime.clone() },
        ) {
            log::warn!("[tacz] statue renderer refused: {e}");
        }
        let statue_block = r.block_key(props::BLOCK_STATUE);
        let statue_item = r.item_key(props::BLOCK_STATUE);
        r.block_part(statue_block, props::StatueBlock);
        r.item_part(statue_item, props::StatueBlock);
        r.item_part(
            statue_item,
            crate::client_render::props::PropIcon { sprite: "tacz:prop/statue_icon", size: 16.0 },
        );

        let pegboard_type = r
            .block_entity_type("tacz:gun_pegboard")
            .blocks(&["gun_pegboard", "glow_gun_pegboard"])
            .build();
        if let Err(e) = r.block_entity_part(
            &pegboard_type,
            crate::client_render::props::PegboardRender { runtime: self.runtime.clone() },
        ) {
            log::warn!("[tacz] pegboard renderer refused: {e}");
        }
        for (id, sprite) in [
            (props::BLOCK_GUN_PEGBOARD, "tacz:prop/gun_pegboard_icon"),
            (props::BLOCK_GLOW_GUN_PEGBOARD, "tacz:prop/glow_gun_pegboard_icon"),
        ] {
            let bkey = r.block_key(id);
            let ikey = r.item_key(id);
            r.block_part(bkey, props::PegboardBlock);
            r.item_part(
                ikey,
                crate::client_render::props::PropIcon { sprite, size: 32.0 },
            );
        }

        let case_type = r
            .block_entity_type("tacz:gun_display_case")
            .blocks(&["gun_display_case"])
            .build();
        if let Err(e) = r.block_entity_part(
            &case_type,
            crate::client_render::props::DisplayCaseRender { runtime: self.runtime.clone() },
        ) {
            log::warn!("[tacz] display case renderer refused: {e}");
        }
        let case_block = r.block_key(props::BLOCK_GUN_DISPLAY_CASE);
        let case_item = r.item_key(props::BLOCK_GUN_DISPLAY_CASE);
        r.block_part(case_block, props::DisplayCaseBlock);
        r.item_part(
            case_item,
            crate::client_render::props::PropIcon { sprite: "tacz:prop/gun_display_case_icon", size: 32.0 },
        );

        let minecart_item = r.item_key(props::ENTITY_TARGET_MINECART_ID);
        let _ = self.runtime.target_minecart_item_key.set(minecart_item);
        r.item_part(
            minecart_item,
            crate::client_render::props::PropIcon { sprite: "tacz:prop/target_minecart_icon", size: 16.0 },
        );
        let dyes: Vec<(ItemKey, u32)> = props::DYE_COLORS
            .iter()
            .map(|(id, rgb)| (r.item_key(id), *rgb))
            .collect();
        let _ = self.runtime.dye_keys.set(dyes);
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
            if let Ok(ident) = Identifier::parse(id) {
                event.pipelines.push(
                    RenderPipeline::new(ident.clone(), ident, blend, WorldDepth::Tested).optional(),
                );
            }
        }
    }

    fn client_setup(&self, host: &mut dyn ClientHost, _event: &mut ClientSetupEvent) {
        if let Ok(mut cr) = self.runtime.client_render.lock() {
            cr.resolve_render_pipelines(host);
        }
    }

    fn register_sprite_sources(
        &self,
        _cx: &RegistrationContext,
        event: &mut RegisterSpriteSourcesEvent<'_>,
    ) {
        event
            .sources
            .push(crate::client_render::slot_icon::SLOT_SPRITE_SOURCE_ID.to_owned());
        event
            .sources
            .push(crate::client_render::world_atlas::WORLD_SPRITE_SOURCE_ID.to_owned());
    }

    fn sprite_source(&self, cx: &RegistrationContext, event: &mut SpriteSourceEvent<'_>) {
        use crate::client_render::{slot_icon, world_atlas};
        let world = event.source == world_atlas::WORLD_SPRITE_SOURCE_ID;
        if !world && event.source != slot_icon::SLOT_SPRITE_SOURCE_ID {
            return;
        }
        let Ok(inst_dir) = cx.instance_dir() else {
            return;
        };
        let Some(path) = instance_dir_to_path(inst_dir) else {
            return;
        };
        crate::gunpack::installer::ensure_default_pack_if_missing(&path.join("tacz"));
        event.output.extend(if world {
            world_atlas::collect_world_outputs(&path)
        } else {
            slot_icon::collect_atlas_slot_outputs(&path)
        });
    }

    fn register_texture_atlases(
        &self,
        _cx: &RegistrationContext,
        event: &mut RegisterTextureAtlasesEvent<'_>,
    ) {
        for raw in [
            crate::client_render::slot_icon::UI_ATLAS_ID,
            crate::client_render::slot_icon::SLOT_ATLAS_ID,
            crate::client_render::world_atlas::WORLD_ATLAS_ID,
        ] {
            if let Ok(id) = Identifier::parse(raw) {
                event.atlases.push(TextureAtlasRegistration {
                    atlas: id.clone(),
                    definition: id,
                });
            }
        }
    }

    fn texture_atlas_stitched(
        &self,
        _host: &mut dyn ClientHost,
        event: &mut TextureAtlasStitchedEvent,
    ) {
        if event.atlas == TextureAtlas::Gui
            && let Ok(mut cr) = self.runtime.client_render.lock()
        {
            cr.invalidate_atlas_sprites();
        }
    }

    fn client_resources_reloaded(
        &self,
        host: &mut dyn ClientHost,
        _event: &mut ClientResourcesReloadedEvent,
    ) {
        if let Ok(mut cr) = self.runtime.client_render.lock() {
            cr.resolve_render_pipelines(host);
            cr.invalidate_atlas_sprites();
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
        let tacz_dir = host.instance_dir().join("tacz");
        self.runtime.maybe_reload_if_changed(&tacz_dir);
        let reload_gen = self
            .runtime
            .reload_generation
            .load(std::sync::atomic::Ordering::Relaxed);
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
        // Ensure atlas indices are warm; dynamic fallback runs only for sprites absent from the atlas.
        let added: Vec<ItemStack> = event.items[before..].to_vec();
        if let Ok(mut cr) = self.runtime.client_render.lock() {
            cr.sync_assets_with_reload(&tacz_dir, reload_gen);
            crate::client_render::slot_icon::ensure_atlas_sprites_indexed(host, &store, &mut cr);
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

    fn register_commands(&self, _host: &mut dyn ServerHost, event: &mut RegisterCommandsEvent<'_>) {
        net_handlers::register_commands(event);
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut RunModCommandEvent<'_>) -> Flow {
        net_handlers::handle_mod_command(&self.runtime, host, event)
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
        let store = self.runtime.store.load_full();
        let mut input = self.client_input.lock().ok()?;
        let prev_aim = input.is_aiming;
        let out = handle_client_click_input(
            host,
            event,
            self.gun_item_key.get().copied(),
            Some(&store),
            &mut input,
            self.payloads.get().map(|p| p.as_ref()),
        );
        // Only propagate actual aim transitions so clears from Refit/reload/switch are not
        // reverted on every click poll (P1-C1).
        if input.is_aiming != prev_aim
            && let Ok(mut cr) = self.runtime.client_render.lock()
        {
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
        self.on_client_tick_post(host);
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
        self.on_render_hand(host, event)
    }

    fn player_turn(&self, host: &dyn ClientHost, event: &mut PlayerTurnEvent) -> Flow {
        self.on_player_turn(host, event)
    }

    fn compute_fov(&self, host: &dyn ClientHost, event: &mut ComputeFovEvent) {
        self.on_compute_fov(host, event);
    }

    fn get_arm_pose(&self, host: &dyn ClientHost, event: &mut GetArmPoseEvent<'_>) -> Option<ArmPose> {
        self.on_get_arm_pose(host, event)
    }

    fn arm_pose_transform(&self, host: &dyn ClientHost, event: &mut ArmPoseTransformEvent<'_>) {
        self.on_arm_pose_transform(host, event);
    }

    fn render_player_post(&self, host: &dyn ClientHost, event: &mut RenderPlayerPostEvent<'_>) {
        self.on_render_player_post(host, event);
    }

    fn camera_pose(&self, host: &dyn ClientHost, event: &mut CameraPoseEvent<'_>) {
        self.on_camera_pose(host, event);
    }

    fn camera_roll(&self, host: &dyn ClientHost, event: &mut CameraRollEvent) {
        self.on_camera_roll(host, event);
    }

    fn render_level_stage(&self, host: &dyn ClientHost, event: &mut RenderLevelStageEvent<'_>) {
        self.on_render_level_stage(host, event);
    }

    fn gui_layer_pre(&self, host: &dyn ClientHost, event: &mut GuiLayerPreEvent<'_>) -> Flow {
        self.on_gui_layer_pre(host, event)
    }

    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        self.on_screen_render_post(host, event);
    }

    fn screen_mouse_button_pressed_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        self.on_screen_mouse_button_pressed_pre(host, event)
    }

    fn right_click_block(&self, host: HostSide<'_>, event: &mut RightClickBlockEvent<'_>) -> Flow {
        self.on_right_click_block(host, event)
    }

    fn screen_mouse_scrolled_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        self.on_screen_mouse_scrolled_pre(host, event)
    }

    fn gui_layer_draw(&self, host: &dyn ClientHost, event: &mut GuiLayerDrawEvent<'_>) {
        self.on_gui_layer_draw(host, event);
    }
}

fn instance_dir_to_path(dir: &InstanceDirectory) -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    if let InstanceDirectory::Windows(units) = dir {
        use std::os::windows::ffi::OsStringExt;
        return Some(std::path::PathBuf::from(std::ffi::OsString::from_wide(units)));
    }
    #[cfg(unix)]
    if let InstanceDirectory::Unix(bytes) = dir {
        use std::os::unix::ffi::OsStringExt;
        return Some(std::path::PathBuf::from(std::ffi::OsString::from_vec(bytes.clone())));
    }
    let _ = dir;
    None
}
