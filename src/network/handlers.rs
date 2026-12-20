//! Payload handler registration on `r.payload_handlers().registrar("1")`.

use std::sync::Arc;

use mod_api::{
    ClientHost, IPayloadContext, PayloadDirection, PayloadId, PlayerRef, Registrar, ServerHost,
    ToClient, ToServer,
};

use super::packets::*;
use super::sync_packets::*;

/// Protocol version namespace passed to `r.payload_handlers().registrar(...)`.
pub const NETWORK_PROTOCOL_VERSION: &str = "1";

/// Typed send handles returned when TaCZ registers its network protocol in `Hooks::register`.
pub struct RegisteredPayloads {
    // C2S handles
    pub c2s_shoot: ToServer<ClientMessagePlayerShoot>,
    pub c2s_reload: ToServer<ClientMessageReloadGun>,
    pub c2s_cancel_reload: ToServer<ClientMessageCancelReload>,
    pub c2s_aim: ToServer<ClientMessagePlayerAim>,
    pub c2s_bolt: ToServer<ClientMessagePlayerBolt>,
    pub c2s_draw: ToServer<ClientMessagePlayerDraw>,
    pub c2s_fire_select: ToServer<ClientMessagePlayerFireSelect>,
    pub c2s_melee: ToServer<ClientMessagePlayerMelee>,
    pub c2s_zoom: ToServer<ClientMessagePlayerZoom>,
    pub c2s_crawl: ToServer<ClientMessagePlayerCrawl>,
    pub c2s_unload: ToServer<ClientMessageUnloadGun>,
    pub c2s_refit_gun: ToServer<ClientMessageRefitGun>,
    pub c2s_unload_attachment: ToServer<ClientMessageUnloadAttachment>,
    pub c2s_install_virtual_attachment: ToServer<ClientMessageInstallVirtualAttachment>,
    pub c2s_set_attachment_variant: ToServer<ClientMessageSetAttachmentVariant>,
    pub c2s_set_slot_adapter: ToServer<ClientMessageSetSlotAdapter>,
    pub c2s_laser_color: ToServer<ClientMessageLaserColor>,
    pub c2s_craft: ToServer<ClientMessageCraft>,
    pub c2s_storage: ToServer<ClientMessageStorage>,

    // S2C handles
    pub s2c_gun_fire: ToClient<ServerMessageGunFire>,
    pub s2c_gun_shoot: ToClient<ServerMessageGunShoot>,
    pub s2c_gun_fire_post: ToClient<ServerMessageGunFirePost>,
    pub s2c_gun_reload: ToClient<ServerMessageGunReload>,
    pub s2c_gun_finish_reload: ToClient<ServerMessageGunFinishReload>,
    pub s2c_gun_draw: ToClient<ServerMessageGunDraw>,
    pub s2c_gun_bolt: ToClient<ServerMessageGunBolt>,
    pub s2c_gun_fire_select: ToClient<ServerMessageGunFireSelect>,
    pub s2c_gun_melee: ToClient<ServerMessageGunMelee>,
    pub s2c_gun_hurt: ToClient<ServerMessageGunHurt>,
    pub s2c_gun_kill: ToClient<ServerMessageGunKill>,
    pub s2c_bullet_hit_block: ToClient<ServerMessageBulletHitBlock>,
    pub s2c_sound: ToClient<ServerMessageSound>,
    pub s2c_refresh_refit_screen: ToClient<ServerMessageRefreshRefitScreen>,
    pub s2c_craft: ToClient<ServerMessageCraft>,
    pub s2c_gunpack_sync_part: ToClient<GunPackSyncPart>,
    pub s2c_ammo_storage_contents: ToClient<ServerMessageAmmoStorageContents>,
    pub s2c_gun_unload: ToClient<ServerMessageGunUnload>,
    pub s2c_level_up: ToClient<ServerMessageLevelUp>,
    pub s2c_swap_item: ToClient<ServerMessageSwapItem>,
    pub s2c_update_entity_data: ToClient<ServerMessageUpdateEntityData>,

    // Bidirectional handles
    pub bidi_sync_base_timestamp: (ToServer<SyncBaseTimestamp>, ToClient<SyncBaseTimestamp>),
}

/// Server/client runtime hooks invoked when TaCZ network payloads arrive.
pub trait NetworkPacketDispatcher: Send + Sync + 'static {
    fn on_c2s_shoot(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        msg: ClientMessagePlayerShoot,
    );
    fn on_c2s_reload(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        msg: ClientMessageReloadGun,
    );
    fn on_c2s_cancel_reload(&self, host: &mut dyn ServerHost, player: PlayerRef);
    fn on_c2s_aim(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        msg: ClientMessagePlayerAim,
    );
    fn on_c2s_bolt(&self, host: &mut dyn ServerHost, player: PlayerRef);
    fn on_c2s_draw(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        msg: ClientMessagePlayerDraw,
    );
    fn on_c2s_fire_select(&self, host: &mut dyn ServerHost, player: PlayerRef);
    fn on_c2s_melee(&self, host: &mut dyn ServerHost, player: PlayerRef);
    fn on_c2s_zoom(&self, _host: &mut dyn ServerHost, _player: PlayerRef) {}
    fn on_c2s_crawl(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        msg: ClientMessagePlayerCrawl,
    );
    fn on_c2s_refit(&self, _host: &mut dyn ServerHost, _player: PlayerRef, _msg: ClientMessageRefitGun) {}
    fn on_c2s_remove_attachment(&self, _host: &mut dyn ServerHost, _player: PlayerRef, _msg: ClientMessageUnloadAttachment) {}
    fn on_c2s_install_virtual(&self, _host: &mut dyn ServerHost, _player: PlayerRef, _msg: ClientMessageInstallVirtualAttachment) {}
    fn on_c2s_set_attachment_variant(&self, _host: &mut dyn ServerHost, _player: PlayerRef, _msg: ClientMessageSetAttachmentVariant) {}
    fn on_c2s_set_slot_adapter(&self, _host: &mut dyn ServerHost, _player: PlayerRef, _msg: ClientMessageSetSlotAdapter) {}
    fn on_c2s_laser_color(&self, _host: &mut dyn ServerHost, _player: PlayerRef, _msg: ClientMessageLaserColor) {}
    fn on_c2s_craft(&self, _host: &mut dyn ServerHost, _player: PlayerRef, _msg: ClientMessageCraft) {}
    fn on_c2s_storage(&self, _host: &mut dyn ServerHost, _player: PlayerRef, _msg: ClientMessageStorage) {}
    fn on_c2s_unload(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        msg: ClientMessageUnloadGun,
    );
    fn on_server_sync_base_timestamp(&self, host: &mut dyn ServerHost, player: PlayerRef);
    fn on_client_sync_base_timestamp(&self, host: &mut dyn ClientHost);

    // S2C client callbacks (default no-op for headless/server-only dispatchers)
    fn on_s2c_gun_fire(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunFire) {}
    fn on_s2c_gun_shoot(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunShoot) {}
    fn on_s2c_gun_fire_post(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunFirePost) {}
    fn on_s2c_gun_reload(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunReload) {}
    fn on_s2c_gun_finish_reload(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunFinishReload) {}
    fn on_s2c_gun_draw(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunDraw) {}
    fn on_s2c_gun_bolt(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunBolt) {}
    fn on_s2c_gun_fire_select(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunFireSelect) {}
    fn on_s2c_gun_melee(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunMelee) {}
    fn on_s2c_gun_hurt(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunHurt) {}
    fn on_s2c_gun_kill(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunKill) {}
    fn on_s2c_bullet_hit_block(&self, _host: &mut dyn ClientHost, _msg: ServerMessageBulletHitBlock) {}
    fn on_s2c_sound(&self, _host: &mut dyn ClientHost, _msg: ServerMessageSound) {}
    fn on_s2c_ammo_storage_contents(&self, _host: &mut dyn ClientHost, _msg: ServerMessageAmmoStorageContents) {}
    fn on_s2c_gun_unload(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunUnload) {}
    fn on_s2c_level_up(&self, _host: &mut dyn ClientHost, _msg: ServerMessageLevelUp) {}
    fn on_s2c_swap_item(&self, _host: &mut dyn ClientHost, _msg: ServerMessageSwapItem) {}
    fn on_s2c_update_entity_data(&self, _host: &mut dyn ClientHost, _msg: ServerMessageUpdateEntityData) {}
}

fn noop_handler<T>(_packet: T, _ctx: &mut dyn IPayloadContext) -> Result<(), String> {
    Ok(())
}

/// Registers all TaCZ C2S, S2C, and bidirectional typed payload channels on protocol `"1"` with no-op handlers.
pub fn register_payloads(r: &mut dyn Registrar) -> RegisteredPayloads {
    register_payloads_with_dispatcher(r, None)
}

/// Registers all TaCZ typed payload channels wired to an optional live [`NetworkPacketDispatcher`].
pub fn register_payloads_with_dispatcher(
    r: &mut dyn Registrar,
    dispatcher: Option<Arc<dyn NetworkPacketDispatcher>>,
) -> RegisteredPayloads {
    let mut handlers = r.payload_handlers();
    let mut reg = handlers.registrar(NETWORK_PROTOCOL_VERSION);

    let d_shoot = dispatcher.clone();
    let c2s_shoot = reg.play_to_server_typed(
        PayloadId(ID_C2S_SHOOT.into()),
        move |pkt: ClientMessagePlayerShoot, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_shoot
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_shoot(host, player, pkt);
            }
            Ok(())
        },
    );

    let d_reload = dispatcher.clone();
    let c2s_reload = reg.play_to_server_typed(
        PayloadId(ID_C2S_RELOAD.into()),
        move |pkt: ClientMessageReloadGun, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_reload
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_reload(host, player, pkt);
            }
            Ok(())
        },
    );

    let d_cancel_reload = dispatcher.clone();
    let c2s_cancel_reload = reg.play_to_server_typed(
        PayloadId(ID_C2S_CANCEL_RELOAD.into()),
        move |_pkt: ClientMessageCancelReload, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_cancel_reload
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_cancel_reload(host, player);
            }
            Ok(())
        },
    );

    let d_aim = dispatcher.clone();
    let c2s_aim = reg.play_to_server_typed(
        PayloadId(ID_C2S_AIM.into()),
        move |pkt: ClientMessagePlayerAim, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_aim
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_aim(host, player, pkt);
            }
            Ok(())
        },
    );

    let d_bolt = dispatcher.clone();
    let c2s_bolt = reg.play_to_server_typed(
        PayloadId(ID_C2S_BOLT.into()),
        move |_pkt: ClientMessagePlayerBolt, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_bolt
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_bolt(host, player);
            }
            Ok(())
        },
    );

    let d_draw = dispatcher.clone();
    let c2s_draw = reg.play_to_server_typed(
        PayloadId(ID_C2S_DRAW.into()),
        move |pkt: ClientMessagePlayerDraw, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_draw
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_draw(host, player, pkt);
            }
            Ok(())
        },
    );

    let d_fire_select = dispatcher.clone();
    let c2s_fire_select = reg.play_to_server_typed(
        PayloadId(ID_C2S_FIRE_SELECT.into()),
        move |_pkt: ClientMessagePlayerFireSelect, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_fire_select
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_fire_select(host, player);
            }
            Ok(())
        },
    );

    let d_melee = dispatcher.clone();
    let c2s_melee = reg.play_to_server_typed(
        PayloadId(ID_C2S_MELEE.into()),
        move |_pkt: ClientMessagePlayerMelee, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_melee
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_melee(host, player);
            }
            Ok(())
        },
    );

    let d_zoom = dispatcher.clone();
    let c2s_zoom = reg.play_to_server_typed(
        PayloadId(ID_C2S_ZOOM.into()),
        move |_pkt: ClientMessagePlayerZoom, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_zoom
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_zoom(host, player);
            }
            Ok(())
        },
    );

    let d_crawl = dispatcher.clone();
    let c2s_crawl = reg.play_to_server_typed(
        PayloadId(ID_C2S_CRAWL.into()),
        move |pkt: ClientMessagePlayerCrawl, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_crawl
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_crawl(host, player, pkt);
            }
            Ok(())
        },
    );

    let d_unload = dispatcher.clone();
    let c2s_unload = reg.play_to_server_typed(
        PayloadId(ID_C2S_UNLOAD.into()),
        move |pkt: ClientMessageUnloadGun, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_unload
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_unload(host, player, pkt);
            }
            Ok(())
        },
    );
    let d = dispatcher.clone();
    let c2s_refit_gun = reg.play_to_server_typed(
        PayloadId(ID_C2S_REFIT_GUN.into()),
        move |pkt: ClientMessageRefitGun, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_refit(host, player, pkt);
            }
            Ok(())
        },
    );
    let d = dispatcher.clone();
    let c2s_unload_attachment = reg.play_to_server_typed(
        PayloadId(ID_C2S_UNLOAD_ATTACHMENT.into()),
        move |pkt: ClientMessageUnloadAttachment, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_remove_attachment(host, player, pkt);
            }
            Ok(())
        },
    );
    let d = dispatcher.clone();
    let c2s_install_virtual_attachment = reg.play_to_server_typed(
        PayloadId(ID_C2S_INSTALL_VIRTUAL_ATTACHMENT.into()),
        move |pkt: ClientMessageInstallVirtualAttachment, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_install_virtual(host, player, pkt);
            }
            Ok(())
        },
    );
    let d = dispatcher.clone();
    let c2s_set_attachment_variant = reg.play_to_server_typed(
        PayloadId(ID_C2S_SET_ATTACHMENT_VARIANT.into()),
        move |pkt: ClientMessageSetAttachmentVariant, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_set_attachment_variant(host, player, pkt);
            }
            Ok(())
        },
    );
    let d = dispatcher.clone();
    let c2s_set_slot_adapter = reg.play_to_server_typed(
        PayloadId(ID_C2S_SET_SLOT_ADAPTER.into()),
        move |pkt: ClientMessageSetSlotAdapter, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_set_slot_adapter(host, player, pkt);
            }
            Ok(())
        },
    );
    let d = dispatcher.clone();
    let c2s_laser_color = reg.play_to_server_typed(
        PayloadId(ID_C2S_LASER_COLOR.into()),
        move |pkt: ClientMessageLaserColor, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_laser_color(host, player, pkt);
            }
            Ok(())
        },
    );
    let d = dispatcher.clone();
    let c2s_craft = reg.play_to_server_typed(
        PayloadId(ID_C2S_CRAFT.into()),
        move |pkt: ClientMessageCraft, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_craft(host, player, pkt);
            }
            Ok(())
        },
    );

    let d = dispatcher.clone();
    let c2s_storage = reg.play_to_server_typed(
        PayloadId(ID_C2S_STORAGE.into()),
        move |pkt: ClientMessageStorage, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_c2s_storage(host, player, pkt);
            }
            Ok(())
        },
    );

    let d_s2c_fire = dispatcher.clone();
    let s2c_gun_fire = reg.play_to_client_typed(
        PayloadId(ID_S2C_GUN_FIRE.into()),
        move |pkt: ServerMessageGunFire, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_fire
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_gun_fire(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_reload = dispatcher.clone();
    let s2c_gun_reload = reg.play_to_client_typed(
        PayloadId(ID_S2C_GUN_RELOAD.into()),
        move |pkt: ServerMessageGunReload, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_reload
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_gun_reload(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_draw = dispatcher.clone();
    let s2c_gun_draw = reg.play_to_client_typed(
        PayloadId(ID_S2C_GUN_DRAW.into()),
        move |pkt: ServerMessageGunDraw, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_draw
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_gun_draw(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_bolt = dispatcher.clone();
    let s2c_gun_bolt = reg.play_to_client_typed(
        PayloadId(ID_S2C_GUN_BOLT.into()),
        move |pkt: ServerMessageGunBolt, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_bolt
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_gun_bolt(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_fire_select = dispatcher.clone();
    let s2c_gun_fire_select = reg.play_to_client_typed(
        PayloadId(ID_S2C_GUN_FIRE_SELECT.into()),
        move |pkt: ServerMessageGunFireSelect, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_fire_select
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_gun_fire_select(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_melee = dispatcher.clone();
    let s2c_gun_melee = reg.play_to_client_typed(
        PayloadId(ID_S2C_GUN_MELEE.into()),
        move |pkt: ServerMessageGunMelee, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_melee
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_gun_melee(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_hurt = dispatcher.clone();
    let s2c_gun_hurt = reg.play_to_client_typed(
        PayloadId(ID_S2C_GUN_HURT.into()),
        move |pkt: ServerMessageGunHurt, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_hurt
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_gun_hurt(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_kill = dispatcher.clone();
    let s2c_gun_kill = reg.play_to_client_typed(
        PayloadId(ID_S2C_GUN_KILL.into()),
        move |pkt: ServerMessageGunKill, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_kill
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_gun_kill(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_hit_block = dispatcher.clone();
    let s2c_bullet_hit_block = reg.play_to_client_typed(
        PayloadId(ID_S2C_BULLET_HIT_BLOCK.into()),
        move |pkt: ServerMessageBulletHitBlock, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_hit_block
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_bullet_hit_block(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_sound = dispatcher.clone();
    let s2c_sound = reg.play_to_client_typed(
        PayloadId(ID_S2C_SOUND.into()),
        move |pkt: ServerMessageSound, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_sound
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_sound(host, pkt);
            }
            Ok(())
        },
    );
    let s2c_refresh_refit_screen = reg.play_to_client_typed(
        PayloadId(ID_S2C_REFRESH_REFIT_SCREEN.into()),
        noop_handler::<ServerMessageRefreshRefitScreen>,
    );
    let s2c_craft = reg.play_to_client_typed(
        PayloadId(ID_S2C_CRAFT.into()),
        noop_handler::<ServerMessageCraft>,
    );
    let s2c_gunpack_sync_part = reg.play_to_client_typed(
        PayloadId(ID_S2C_GUNPACK_SYNC_PART.into()),
        noop_handler::<GunPackSyncPart>,
    );
    let d_s2c_storage = dispatcher.clone();
    let s2c_ammo_storage_contents = reg.play_to_client_typed(
        PayloadId(ID_S2C_AMMO_STORAGE_CONTENTS.into()),
        move |pkt: ServerMessageAmmoStorageContents, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_storage
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_ammo_storage_contents(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_unload = dispatcher.clone();
    let s2c_gun_unload = reg.play_to_client_typed(
        PayloadId(ID_S2C_GUN_UNLOAD.into()),
        move |pkt: ServerMessageGunUnload, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_unload
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_gun_unload(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_level_up = dispatcher.clone();
    let s2c_level_up = reg.play_to_client_typed(
        PayloadId(ID_S2C_LEVEL_UP.into()),
        move |pkt: ServerMessageLevelUp, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_level_up
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_level_up(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_swap_item = dispatcher.clone();
    let s2c_swap_item = reg.play_to_client_typed(
        PayloadId(ID_S2C_SWAP_ITEM.into()),
        move |pkt: ServerMessageSwapItem, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_swap_item
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_swap_item(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_entity_data = dispatcher.clone();
    let s2c_update_entity_data = reg.play_to_client_typed(
        PayloadId(ID_S2C_UPDATE_ENTITY_DATA.into()),
        move |pkt: ServerMessageUpdateEntityData, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_entity_data
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_update_entity_data(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_gun_shoot = dispatcher.clone();
    let s2c_gun_shoot = reg.play_to_client_typed(
        PayloadId(ID_S2C_GUN_SHOOT.into()),
        move |pkt: ServerMessageGunShoot, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_gun_shoot
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_gun_shoot(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_fire_post = dispatcher.clone();
    let s2c_gun_fire_post = reg.play_to_client_typed(
        PayloadId(ID_S2C_GUN_FIRE_POST.into()),
        move |pkt: ServerMessageGunFirePost, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_fire_post
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_gun_fire_post(host, pkt);
            }
            Ok(())
        },
    );
    let d_s2c_finish_reload = dispatcher.clone();
    let s2c_gun_finish_reload = reg.play_to_client_typed(
        PayloadId(ID_S2C_GUN_FINISH_RELOAD.into()),
        move |pkt: ServerMessageGunFinishReload, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_s2c_finish_reload
                && let Ok(host) = ctx.client_host()
            {
                d.on_s2c_gun_finish_reload(host, pkt);
            }
            Ok(())
        },
    );

    let d_bidi_srv = dispatcher.clone();
    let d_bidi_cli = dispatcher;
    let bidi_sync_base_timestamp = reg.play_bidirectional_typed(
        PayloadId(ID_BIDI_SYNC_BASE_TIMESTAMP.into()),
        move |_pkt: SyncBaseTimestamp, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_bidi_srv
                && ctx.flow() == PayloadDirection::ToServer
                && let Ok(player) = ctx.player()
                && let Ok(host) = ctx.server_host()
            {
                d.on_server_sync_base_timestamp(host, player);
            }
            Ok(())
        },
        move |_pkt: SyncBaseTimestamp, ctx: &mut dyn IPayloadContext| {
            if let Some(d) = &d_bidi_cli
                && ctx.flow() == PayloadDirection::ToClient
                && let Ok(host) = ctx.client_host()
            {
                d.on_client_sync_base_timestamp(host);
            }
            Ok(())
        },
    );

    RegisteredPayloads {
        c2s_shoot,
        c2s_reload,
        c2s_cancel_reload,
        c2s_aim,
        c2s_bolt,
        c2s_draw,
        c2s_fire_select,
        c2s_melee,
        c2s_zoom,
        c2s_crawl,
        c2s_unload,
        c2s_refit_gun,
        c2s_unload_attachment,
        c2s_install_virtual_attachment,
        c2s_set_attachment_variant,
        c2s_set_slot_adapter,
        c2s_laser_color,
        c2s_craft,
        c2s_storage,
        s2c_gun_fire,
        s2c_gun_shoot,
        s2c_gun_fire_post,
        s2c_gun_reload,
        s2c_gun_finish_reload,
        s2c_gun_draw,
        s2c_gun_bolt,
        s2c_gun_fire_select,
        s2c_gun_melee,
        s2c_gun_hurt,
        s2c_gun_kill,
        s2c_bullet_hit_block,
        s2c_sound,
        s2c_refresh_refit_screen,
        s2c_craft,
        s2c_gunpack_sync_part,
        s2c_ammo_storage_contents,
        s2c_gun_unload,
        s2c_level_up,
        s2c_swap_item,
        s2c_update_entity_data,
        bidi_sync_base_timestamp,
    }
}
