//! Core gameplay C2S, S2C, and bidirectional network packets using `#[derive(PayloadCodec)]`.

use mod_api::PayloadCodec;

// --- Payload IDs ---

pub const ID_C2S_SHOOT: &str = "tacz:c2s_shoot";
pub const ID_C2S_RELOAD: &str = "tacz:c2s_reload";
pub const ID_C2S_CANCEL_RELOAD: &str = "tacz:c2s_cancel_reload";
pub const ID_C2S_AIM: &str = "tacz:c2s_aim";
pub const ID_C2S_BOLT: &str = "tacz:c2s_bolt";
pub const ID_C2S_DRAW: &str = "tacz:c2s_draw";
pub const ID_C2S_FIRE_SELECT: &str = "tacz:c2s_fire_select";
pub const ID_C2S_MELEE: &str = "tacz:c2s_melee";
pub const ID_C2S_ZOOM: &str = "tacz:c2s_zoom";
pub const ID_C2S_CRAWL: &str = "tacz:c2s_crawl";
pub const ID_C2S_UNLOAD: &str = "tacz:c2s_unload";

pub const ID_S2C_GUN_FIRE: &str = "tacz:s2c_gun_fire";
pub const ID_S2C_GUN_SHOOT: &str = "tacz:s2c_gun_shoot";
pub const ID_S2C_GUN_FIRE_POST: &str = "tacz:s2c_gun_fire_post";
pub const ID_S2C_GUN_RELOAD: &str = "tacz:s2c_gun_reload";
pub const ID_S2C_GUN_FINISH_RELOAD: &str = "tacz:s2c_gun_finish_reload";
pub const ID_S2C_GUN_DRAW: &str = "tacz:s2c_gun_draw";
pub const ID_S2C_GUN_BOLT: &str = "tacz:s2c_gun_bolt";
pub const ID_S2C_GUN_FIRE_SELECT: &str = "tacz:s2c_gun_fire_select";
pub const ID_S2C_GUN_MELEE: &str = "tacz:s2c_gun_melee";
pub const ID_S2C_GUN_HURT: &str = "tacz:s2c_gun_hurt";
pub const ID_S2C_GUN_KILL: &str = "tacz:s2c_gun_kill";
pub const ID_S2C_BULLET_HIT_BLOCK: &str = "tacz:s2c_bullet_hit_block";
pub const ID_S2C_SOUND: &str = "tacz:s2c_sound";

pub const ID_BIDI_SYNC_BASE_TIMESTAMP: &str = "tacz:sync_base_timestamp";

// --- C2S Shooter Action Packets ---

#[derive(Clone, Debug, PartialEq, PayloadCodec)]
pub struct ClientMessagePlayerShoot {
    pub timestamp: i64,
    pub charge_progress: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessageReloadGun {
    pub timestamp: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessageCancelReload;

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessagePlayerAim {
    pub is_aim: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessagePlayerBolt;

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessagePlayerDraw {
    pub slot: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessagePlayerFireSelect;

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessagePlayerMelee;

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessagePlayerZoom;

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessagePlayerCrawl {
    pub is_crawl: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ClientMessageUnloadGun;

// --- S2C Gun Events, Hits, and Audio Packets ---

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageGunFire {
    pub shooter_id: i32,
    pub gun_id: String,
    pub display_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageGunShoot {
    pub shooter_id: i32,
    pub gun_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageGunFirePost {
    pub shooter_id: i32,
    pub gun_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageGunFinishReload {
    pub shooter_id: i32,
    pub gun_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageGunReload {
    pub shooter_id: i32,
    pub gun_id: String,
    pub is_empty: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageGunDraw {
    pub shooter_id: i32,
    pub gun_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageGunBolt {
    pub shooter_id: i32,
    pub gun_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageGunFireSelect {
    pub shooter_id: i32,
    pub fire_mode: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageGunMelee {
    pub shooter_id: i32,
}

#[derive(Clone, Debug, PartialEq, PayloadCodec)]
pub struct ServerMessageGunHurt {
    pub bullet_id: i32,
    pub entity_id: i32,
    pub attacker_id: i32,
    pub gun_id: String,
    pub amount: f32,
    pub is_headshot: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct ServerMessageGunKill {
    pub bullet_id: i32,
    pub entity_id: i32,
    pub attacker_id: i32,
    pub gun_id: String,
    pub is_headshot: bool,
}

#[derive(Clone, Debug, PartialEq, PayloadCodec)]
pub struct ServerMessageBulletHitBlock {
    pub hit_x: f64,
    pub hit_y: f64,
    pub hit_z: f64,
    pub block_x: i32,
    pub block_y: i32,
    pub block_z: i32,
    pub direction: u8,
    pub ammo_id: String,
}

#[derive(Clone, Debug, PartialEq, PayloadCodec)]
pub struct ServerMessageSound {
    pub entity_id: i32,
    pub gun_id: String,
    pub sound_name: String,
    pub volume: f32,
    pub pitch: f32,
    pub distance: i32,
}

// --- Bidirectional Time Synchronization ---

#[derive(Clone, Debug, PartialEq, Eq, PayloadCodec)]
pub struct SyncBaseTimestamp {
    pub timestamp_ms: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::{decode_payload, encode_payload};

    fn assert_roundtrip<T: mod_api::PayloadCodec + PartialEq + std::fmt::Debug>(pkt: T) {
        let bytes = encode_payload(&pkt, 4096).expect("encode_payload failed");
        let decoded: T = decode_payload(&bytes).expect("decode_payload failed");
        assert_eq!(decoded, pkt);
    }

    #[test]
    fn roundtrip_core_c2s_s2c_and_bidi_packets() {
        assert_roundtrip(ClientMessagePlayerShoot {
            timestamp: 123_456,
            charge_progress: 0.75,
        });
        assert_roundtrip(ClientMessageReloadGun { timestamp: 987_654 });
        assert_roundtrip(ClientMessageCancelReload);
        assert_roundtrip(ClientMessagePlayerAim { is_aim: true });
        assert_roundtrip(ClientMessagePlayerBolt);
        assert_roundtrip(ClientMessagePlayerDraw { slot: 3 });
        assert_roundtrip(ClientMessagePlayerFireSelect);
        assert_roundtrip(ClientMessagePlayerMelee);
        assert_roundtrip(ClientMessagePlayerZoom);
        assert_roundtrip(ClientMessagePlayerCrawl { is_crawl: true });
        assert_roundtrip(ClientMessageUnloadGun);

        assert_roundtrip(ServerMessageGunFire {
            shooter_id: 42,
            gun_id: "tacz:ak47".into(),
            display_id: "tacz:ak47_display".into(),
        });
        assert_roundtrip(ServerMessageGunShoot {
            shooter_id: 42,
            gun_id: "tacz:ak47".into(),
        });
        assert_roundtrip(ServerMessageGunFirePost {
            shooter_id: 42,
            gun_id: "tacz:ak47".into(),
        });
        assert_roundtrip(ServerMessageGunFinishReload {
            shooter_id: 42,
            gun_id: "tacz:ak47".into(),
        });
        assert_roundtrip(ServerMessageGunReload {
            shooter_id: 42,
            gun_id: "tacz:ak47".into(),
            is_empty: true,
        });
        assert_roundtrip(ServerMessageGunHurt {
            bullet_id: 100,
            entity_id: 7,
            attacker_id: 42,
            gun_id: "tacz:ak47".into(),
            amount: 19.0,
            is_headshot: true,
        });
        assert_roundtrip(ServerMessageGunKill {
            bullet_id: 100,
            entity_id: 7,
            attacker_id: 42,
            gun_id: "tacz:ak47".into(),
            is_headshot: true,
        });
        assert_roundtrip(ServerMessageBulletHitBlock {
            hit_x: 10.5,
            hit_y: 64.25,
            hit_z: -3.75,
            block_x: 10,
            block_y: 64,
            block_z: -4,
            direction: 1,
            ammo_id: "tacz:762x39".into(),
        });
        assert_roundtrip(ServerMessageSound {
            entity_id: 42,
            gun_id: "tacz:ak47".into(),
            sound_name: "shoot".into(),
            volume: 0.8,
            pitch: 1.0,
            distance: 64,
        });
        assert_roundtrip(SyncBaseTimestamp {
            timestamp_ms: 1_700_000_000_000,
        });
    }
}
