//! Client-side input interception (`client_click_input`, `interaction_key_mapping_triggered`)
//! and TaCZ keybinding registration (`KeyMappingsRegistrar`).

use std::time::{SystemTime, UNIX_EPOCH};

/// TaCZ `SoundPlayManager.DRY_SOUND_TRACK`: the empty-gun click plays once per trigger press
/// and is re-armed when the attack key is released.
pub static DRY_FIRE_ARMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

use mod_api::{
    ClickInput, ClientClickInputEvent, ClientHost, Flow, Hand, InteractionKey,
    InteractionKeyMappingTriggeredEvent, ItemKey, KeyConflictContext, KeyRegistration, Registrar,
};

use crate::MOD_ID;
use crate::gun_fsm::item_state::GunItemState;
use crate::gunpack::gun_data::FireMode;
use crate::network::handlers::RegisteredPayloads;
use crate::network::packets::{
    ClientMessagePlayerAim, ClientMessagePlayerCrawl, ClientMessagePlayerFireSelect,
    ClientMessagePlayerMelee, ClientMessagePlayerShoot, ClientMessagePlayerZoom,
    ClientMessageReloadGun,
};

/// Category translation key shown under Options -> Controls.
pub const KEY_CATEGORY_TACZ: &str = "key.categories.tacz";

/// Local keybinding IDs owned by `tacz`.
pub const KEY_RELOAD: &str = "reload";
pub const KEY_FIRE_SELECT: &str = "fire_select";
pub const KEY_MELEE: &str = "melee";
pub const KEY_ZOOM: &str = "zoom";
pub const KEY_CRAWL: &str = "crawl";
pub const KEY_INSPECT: &str = "inspect";
pub const KEY_REFIT: &str = "refit";
pub const KEY_UNLOAD: &str = "unload";

/// Client-side input state for firearm click interception and C2S packet dispatch.
#[derive(Clone, Debug, Default)]
pub struct ClientGunInputState {
    pub base_timestamp_ms: i64,
    pub is_aiming: bool,
    pub is_crawling: bool,
    pub attack_up_streak: u32,
    pub attack_down: bool,
    pub charge_trigger_edge: bool,
    pub last_charge_fire_ms: i64,
    pub last_charge_gun: Option<crate::gunpack::ResourceId>,
    pub charge_state: crate::gun_fsm::shooter_state::ShooterState,
    pub last_auto_send_ms: i64,
    pub use_up_streak: u32,
    pub released_before_use: bool,
    /// Remaining client ticks before another crawl toggle is allowed (`P1-H2`: 10 ticks).
    pub crawl_cooldown_ticks: u32,
    /// Prevents `AUTO_RELOAD` from sending a reload packet every tick while empty (`P1-L2`).
    pub auto_reload_sent: bool,
}

/// Registers all TaCZ keybindings on `Options -> Controls`.
pub fn register_key_mappings(r: &mut dyn Registrar) {
    let bindings = [
        (KEY_RELOAD, "key.tacz.reload.desc", "key.keyboard.r"),
        (KEY_FIRE_SELECT, "key.tacz.fire_select.desc", "key.keyboard.g"),
        (KEY_MELEE, "key.tacz.melee.desc", "key.keyboard.v"),
        (KEY_ZOOM, "key.tacz.zoom.desc", "key.keyboard.x"),
        (KEY_CRAWL, "key.tacz.crawl.desc", "key.keyboard.c"),
        (KEY_INSPECT, "key.tacz.inspect.desc", "key.keyboard.h"),
        (KEY_REFIT, "key.tacz.refit.desc", "key.keyboard.z"),
        (KEY_UNLOAD, "key.tacz.unload.desc", "key.keyboard.j"),
    ];

    for (id, label, default_key) in bindings {
        r.register_key_mapping(
            KeyRegistration::new(id, default_key)
                .label(label)
                .category(KEY_CATEGORY_TACZ)
                .context(KeyConflictContext::InGame),
        );
    }
}

fn held_gun_stack(host: &dyn ClientHost, gun_item_key: Option<ItemKey>) -> Option<mod_api::ItemStack> {
    let gun_key = gun_item_key?;
    let player = host.local_player()?;
    let living = host.living(player.entity())?;
    living
        .hand_item(host, Hand::Main)
        .filter(|stack| stack.item() == gun_key)
}

/// Returns `true` when the local player is currently holding `tacz:modern_kinetic_gun` in main hand.
pub fn is_local_player_holding_gun(host: &dyn ClientHost, gun_item_key: Option<ItemKey>) -> bool {
    held_gun_stack(host, gun_item_key).is_some()
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Intercepts vanilla attack/use clicks when holding a firearm, suppressing vanilla
/// block digging / item use and dispatching C2S shoot & aim packets.
pub fn handle_client_click_input(
    host: &mut dyn ClientHost,
    event: &mut ClientClickInputEvent,
    gun_item_key: Option<ItemKey>,
    store: Option<&crate::gunpack::store::GunPackStore>,
    input_state: &mut ClientGunInputState,
    payloads: Option<&RegisteredPayloads>,
) -> Option<ClickInput> {
    let Some(stack) = held_gun_stack(host, gun_item_key) else {
        input_state.attack_up_streak = 0;
        input_state.attack_down = false;
        input_state.charge_trigger_edge = false;
        return None;
    };

    let item_state = GunItemState::read_from_stack(&stack);
    let is_auto = item_state
        .as_ref()
        .map(|s| s.fire_mode == FireMode::Auto)
        .unwrap_or(true);
    let has_charging = store
        .zip(item_state.as_ref())
        .and_then(|(st, it)| st.get_gun_data(&it.gun_id).map(|g| g.charging_for(it.fire_mode).is_some()))
        .unwrap_or(false);

    let vanilla = event.vanilla;
    let now = now_millis();
    // A held button reads "up" now and then, so only several "up" readings start a new press:
    // otherwise semi and burst guns would keep firing while it is held.
    let clicked_edge = vanilla.attack_clicks > 0
        || (vanilla.attack_down && input_state.attack_up_streak >= 4);
    let held_auto =
        is_auto && vanilla.attack_down && (now - input_state.last_auto_send_ms >= 25);
    let trigger_shoot = !has_charging && (clicked_edge || held_auto);
    input_state.attack_down = vanilla.attack_down;
    if has_charging && clicked_edge {
        input_state.charge_trigger_edge = true;
    }
    // The hook can be consulted more than once per tick, some of those calls with the use button
    // already consumed: release aim only after several consecutive "up" readings.
    if vanilla.use_down {
        input_state.use_up_streak = 0;
    } else {
        input_state.use_up_streak = input_state.use_up_streak.saturating_add(1);
    }
    let want_aim = if crate::config::HOLD_TO_AIM.get() {
        vanilla.use_down || (input_state.is_aiming && input_state.use_up_streak < 4)
    } else {
        // Toggle on a fresh press: released for a few readings before this one.
        let pressed = vanilla.use_down && input_state.released_before_use;
        input_state.is_aiming != pressed
    };
    if vanilla.use_down {
        input_state.released_before_use = false;
    } else if input_state.use_up_streak >= 4 {
        input_state.released_before_use = true;
    }

    if let Some(net) = payloads {
        if trigger_shoot {
            input_state.last_auto_send_ms = now;
            let client_ts = now.saturating_sub(input_state.base_timestamp_ms);
            let _ = net.c2s_shoot.send(
                host,
                &ClientMessagePlayerShoot {
                    timestamp: client_ts,
                    charge_progress: 0.0,
                },
            );
        }

        if want_aim != input_state.is_aiming {
            input_state.is_aiming = want_aim;
            let _ = net
                .c2s_aim
                .send(host, &ClientMessagePlayerAim { is_aim: want_aim });
        }
    } else {
        input_state.is_aiming = want_aim;
    }

    // Single "up" readings happen while the button is held (see `use_up_streak`).
    if vanilla.attack_down {
        input_state.attack_up_streak = 0;
    } else {
        input_state.attack_up_streak = input_state.attack_up_streak.saturating_add(1);
    }
    if input_state.attack_up_streak >= 4 {
        DRY_FIRE_ARMED.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    // Suppress vanilla attack/use clicks so the player does not punch blocks or swing arm.
    Some(ClickInput {
        attack_clicks: 0,
        use_clicks: 0,
        attack_down: false,
        use_down: false,
        ..vanilla
    })
}

/// Cancels vanilla attack/use interaction triggers and disables arm swing while holding a gun.
pub fn handle_interaction_key_mapping_triggered(
    host: &mut dyn ClientHost,
    event: &mut InteractionKeyMappingTriggeredEvent,
    gun_item_key: Option<ItemKey>,
) -> Flow {
    if !is_local_player_holding_gun(host, gun_item_key) {
        return Flow::Continue;
    }
    match event.key {
        InteractionKey::Attack | InteractionKey::Use => {
            event.swing_hand = false;
            Flow::Cancel
        }
        _ => Flow::Continue,
    }
}

/// Polls TaCZ custom keybindings during `client_tick_post` and sends corresponding C2S packets.
/// Returns `true` if `KEY_INSPECT` was pressed this tick.
pub fn poll_client_keybinds(
    host: &mut dyn ClientHost,
    gun_item_key: Option<ItemKey>,
    input_state: &mut ClientGunInputState,
    payloads: Option<&RegisteredPayloads>,
) -> bool {
    if !host.playing() {
        return false;
    }
    if !is_local_player_holding_gun(host, gun_item_key) {
        if input_state.is_crawling {
            input_state.is_crawling = false;
            if let Some(net) = payloads {
                let _ = net
                    .c2s_crawl
                    .send(host, &ClientMessagePlayerCrawl { is_crawl: false });
            }
        }
        return false;
    }
    let inspect_pressed = host.consume_click(MOD_ID, KEY_INSPECT);
    let Some(net) = payloads else {
        return inspect_pressed;
    };

    if host.consume_click(MOD_ID, KEY_RELOAD) {
        let client_ts = now_millis().saturating_sub(input_state.base_timestamp_ms);
        let _ = net
            .c2s_reload
            .send(host, &ClientMessageReloadGun { timestamp: client_ts });
    }
    if host.consume_click(MOD_ID, KEY_UNLOAD) {
        let _ = net.c2s_unload.send(host, &crate::network::packets::ClientMessageUnloadGun);
    }
    if host.consume_click(MOD_ID, KEY_FIRE_SELECT) {
        let _ = net
            .c2s_fire_select
            .send(host, &ClientMessagePlayerFireSelect);
    }
    if host.consume_click(MOD_ID, KEY_MELEE) {
        let _ = net.c2s_melee.send(host, &ClientMessagePlayerMelee);
    }
    if host.consume_click(MOD_ID, KEY_ZOOM) {
        let _ = net.c2s_zoom.send(host, &ClientMessagePlayerZoom);
    }
    if input_state.crawl_cooldown_ticks > 0 {
        input_state.crawl_cooldown_ticks -= 1;
    }
    if host.consume_click(MOD_ID, KEY_CRAWL) && input_state.crawl_cooldown_ticks == 0 {
        let player_ok = host.local_player().is_none_or(|p| {
            let e = p.entity();
            let alive = host.living(e).and_then(|l| l.health(host)).is_none_or(|hp| hp > 0.0);
            let spec = p.is_spectator(host).unwrap_or(false);
            let flying = p.abilities(host).is_some_and(|a| a.flying);
            let on_ground = !flying && e.on_ground(host).unwrap_or(true);
            alive && !spec && (input_state.is_crawling || on_ground)
        });
        if player_ok {
            input_state.is_crawling = !input_state.is_crawling;
            input_state.crawl_cooldown_ticks = 10;
            let _ = net.c2s_crawl.send(
                host,
                &ClientMessagePlayerCrawl {
                    is_crawl: input_state.is_crawling,
                },
            );
        }
    }
    inspect_pressed
}
