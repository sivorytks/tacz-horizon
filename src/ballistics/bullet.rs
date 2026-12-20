//! Kinetic projectile entity (`tacz:kinetic_bullet`): wire spawn payload (`<= 65_536` bytes),
//! spread rotation math, and server/client ballistic physics tick (drag, water, gravity, lifetime).

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::gunpack::ResourceId;
use crate::gunpack::gun_data::{BulletData, ExplosionData, ExtraDamageData, IgniteData};
use crate::registry::KINETIC_BULLET_PAYLOAD_VERSION;

/// Hard Horizon `GeneralEntityType` payload size limit in bytes (`mod_api::PAYLOAD_LIMIT`).
pub const KINETIC_BULLET_PAYLOAD_LIMIT: usize = 65_536;

/// Fixed forward Z component used when offsetting `(spread_x, spread_y, 8.0)` before rotation.

/// Fixed drag factor applied while a kinetic bullet travels through water.
pub const WATER_FRICTION: f64 = 0.4;

/// Gravity scale multiplier applied while a kinetic bullet travels through water.
pub const WATER_GRAVITY_FACTOR: f64 = 0.6;

/// Standard server tick rate (20 ticks/second) used to convert seconds and m/s into ticks.
pub const TICKS_PER_SECOND: f64 = 20.0;

/// Magic header `TCZB` identifying encoded [`KineticBulletPayload`] frames.
const PAYLOAD_MAGIC: [u8; 4] = *b"TCZB";

/// Errors returned while encoding or decoding [`KineticBulletPayload`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BulletPayloadError {
    /// Encoded payload exceeds [`KINETIC_BULLET_PAYLOAD_LIMIT`] (`65_536` bytes).
    PayloadTooLarge { size: usize, limit: usize },
    /// Identifier string exceeds `u16::MAX` UTF-8 bytes.
    StringTooLong { field: &'static str, len: usize },
    /// Payload header magic bytes did not match `TCZB`.
    InvalidMagic,
    /// Wire payload version is unsupported.
    UnsupportedVersion(u16),
    /// Buffer ended prematurely or contained invalid UTF-8.
    Malformed(&'static str),
}

impl fmt::Display for BulletPayloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PayloadTooLarge { size, limit } => {
                write!(f, "kinetic_bullet payload size {size} exceeds limit {limit}")
            }
            Self::StringTooLong { field, len } => {
                write!(f, "kinetic_bullet field '{field}' length {len} exceeds u16::MAX")
            }
            Self::InvalidMagic => f.write_str("invalid kinetic_bullet payload magic"),
            Self::UnsupportedVersion(ver) => {
                write!(f, "unsupported kinetic_bullet payload version {ver}")
            }
            Self::Malformed(msg) => write!(f, "malformed kinetic_bullet payload: {msg}"),
        }
    }
}

impl std::error::Error for BulletPayloadError {}

/// Spawn/sync payload for `tacz:kinetic_bullet` (`GeneralEntityType`), strictly bounded to `<= 65_536` bytes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KineticBulletPayload {
    pub version: u16,
    pub owner_id: Option<i64>,
    pub ammo_id: ResourceId,
    pub gun_id: ResourceId,
    pub gun_display_id: ResourceId,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub pitch_deg: f32,
    pub yaw_deg: f32,
    pub gravity: f32,
    pub friction: f32,
    pub pierce: u32,
    pub life_ticks: i32,
    pub is_tracer: bool,
    pub has_explosion: bool,
}

impl KineticBulletPayload {
    /// Encodes the payload into a compact little-endian binary buffer, guaranteeing `len <= 65_536`.
    pub fn encode(&self) -> Result<Vec<u8>, BulletPayloadError> {
        let ammo_str = self.ammo_id.to_string();
        let gun_str = self.gun_id.to_string();
        let display_str = self.gun_display_id.to_string();

        for (field, s) in [
            ("ammo_id", ammo_str.as_str()),
            ("gun_id", gun_str.as_str()),
            ("gun_display_id", display_str.as_str()),
        ] {
            if s.len() > u16::MAX as usize {
                return Err(BulletPayloadError::StringTooLong {
                    field,
                    len: s.len(),
                });
            }
        }

        let estimated = 96 + ammo_str.len() + gun_str.len() + display_str.len();
        if estimated > KINETIC_BULLET_PAYLOAD_LIMIT {
            return Err(BulletPayloadError::PayloadTooLarge {
                size: estimated,
                limit: KINETIC_BULLET_PAYLOAD_LIMIT,
            });
        }

        let mut buf = Vec::with_capacity(estimated);
        buf.extend_from_slice(&PAYLOAD_MAGIC);
        buf.extend_from_slice(&self.version.to_le_bytes());

        match self.owner_id {
            Some(id) => {
                buf.push(1);
                buf.extend_from_slice(&id.to_le_bytes());
            }
            None => {
                buf.push(0);
                buf.extend_from_slice(&0_i64.to_le_bytes());
            }
        }

        write_lp_str(&mut buf, &ammo_str);
        write_lp_str(&mut buf, &gun_str);
        write_lp_str(&mut buf, &display_str);

        for c in self.pos {
            buf.extend_from_slice(&c.to_le_bytes());
        }
        for c in self.vel {
            buf.extend_from_slice(&c.to_le_bytes());
        }

        buf.extend_from_slice(&self.pitch_deg.to_le_bytes());
        buf.extend_from_slice(&self.yaw_deg.to_le_bytes());
        buf.extend_from_slice(&self.gravity.to_le_bytes());
        buf.extend_from_slice(&self.friction.to_le_bytes());
        buf.extend_from_slice(&self.pierce.to_le_bytes());
        buf.extend_from_slice(&self.life_ticks.to_le_bytes());

        let flags = (u8::from(self.is_tracer)) | (u8::from(self.has_explosion) << 1);
        buf.push(flags);

        if buf.len() > KINETIC_BULLET_PAYLOAD_LIMIT {
            return Err(BulletPayloadError::PayloadTooLarge {
                size: buf.len(),
                limit: KINETIC_BULLET_PAYLOAD_LIMIT,
            });
        }

        Ok(buf)
    }

    /// Decodes a [`KineticBulletPayload`] from a wire buffer, rejecting buffers `> 65_536` bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, BulletPayloadError> {
        if bytes.len() > KINETIC_BULLET_PAYLOAD_LIMIT {
            return Err(BulletPayloadError::PayloadTooLarge {
                size: bytes.len(),
                limit: KINETIC_BULLET_PAYLOAD_LIMIT,
            });
        }
        let mut cursor = 0usize;
        let magic = read_exact::<4>(bytes, &mut cursor)?;
        if magic != PAYLOAD_MAGIC {
            return Err(BulletPayloadError::InvalidMagic);
        }

        let version = u16::from_le_bytes(read_exact::<2>(bytes, &mut cursor)?);
        if version != KINETIC_BULLET_PAYLOAD_VERSION {
            return Err(BulletPayloadError::UnsupportedVersion(version));
        }

        let has_owner = read_exact::<1>(bytes, &mut cursor)?[0];
        let raw_owner = i64::from_le_bytes(read_exact::<8>(bytes, &mut cursor)?);
        let owner_id = match has_owner {
            0 => None,
            1 => Some(raw_owner),
            _ => return Err(BulletPayloadError::Malformed("invalid owner_id presence tag")),
        };

        let ammo_id = read_resource_id(bytes, &mut cursor)?;
        let gun_id = read_resource_id(bytes, &mut cursor)?;
        let gun_display_id = read_resource_id(bytes, &mut cursor)?;

        let pos = [
            f64::from_le_bytes(read_exact::<8>(bytes, &mut cursor)?),
            f64::from_le_bytes(read_exact::<8>(bytes, &mut cursor)?),
            f64::from_le_bytes(read_exact::<8>(bytes, &mut cursor)?),
        ];
        let vel = [
            f64::from_le_bytes(read_exact::<8>(bytes, &mut cursor)?),
            f64::from_le_bytes(read_exact::<8>(bytes, &mut cursor)?),
            f64::from_le_bytes(read_exact::<8>(bytes, &mut cursor)?),
        ];

        let pitch_deg = f32::from_le_bytes(read_exact::<4>(bytes, &mut cursor)?);
        let yaw_deg = f32::from_le_bytes(read_exact::<4>(bytes, &mut cursor)?);
        let gravity = f32::from_le_bytes(read_exact::<4>(bytes, &mut cursor)?);
        let friction = f32::from_le_bytes(read_exact::<4>(bytes, &mut cursor)?);
        let pierce = u32::from_le_bytes(read_exact::<4>(bytes, &mut cursor)?);
        let life_ticks = i32::from_le_bytes(read_exact::<4>(bytes, &mut cursor)?);
        let flags = read_exact::<1>(bytes, &mut cursor)?[0];

        if cursor != bytes.len() {
            return Err(BulletPayloadError::Malformed("trailing bytes in payload"));
        }

        Ok(Self {
            version,
            owner_id,
            ammo_id,
            gun_id,
            gun_display_id,
            pos,
            vel,
            pitch_deg,
            yaw_deg,
            gravity,
            friction,
            pierce,
            life_ticks,
            is_tracer: (flags & 0b01) != 0,
            has_explosion: (flags & 0b10) != 0,
        })
    }
}

fn write_lp_str(buf: &mut Vec<u8>, s: &str) {
    let len = s.len() as u16;
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
}

fn read_exact<const N: usize>(bytes: &[u8], cursor: &mut usize) -> Result<[u8; N], BulletPayloadError> {
    let end = cursor
        .checked_add(N)
        .ok_or(BulletPayloadError::Malformed("cursor overflow"))?;
    if end > bytes.len() {
        return Err(BulletPayloadError::Malformed("unexpected EOF"));
    }
    let mut out = [0u8; N];
    out.copy_from_slice(&bytes[*cursor..end]);
    *cursor = end;
    Ok(out)
}

fn read_resource_id(bytes: &[u8], cursor: &mut usize) -> Result<ResourceId, BulletPayloadError> {
    let len = u16::from_le_bytes(read_exact::<2>(bytes, cursor)?) as usize;
    let end = cursor
        .checked_add(len)
        .ok_or(BulletPayloadError::Malformed("string length overflow"))?;
    if end > bytes.len() {
        return Err(BulletPayloadError::Malformed("string truncated"));
    }
    let raw = std::str::from_utf8(&bytes[*cursor..end])
        .map_err(|_| BulletPayloadError::Malformed("invalid UTF-8 in ResourceId"))?;
    *cursor = end;
    ResourceId::parse(raw).map_err(|_| BulletPayloadError::Malformed("invalid ResourceId syntax"))
}

/// Converts lifetime in seconds into ticks matching `EntityKineticBullet.java:196`:
/// `clamp((int)(life_s * 20.0), 1, i32::MAX)`.
#[inline]
pub fn life_seconds_to_ticks(life_s: f32) -> i32 {
    if !life_s.is_finite() || life_s <= 0.0 {
        return 1;
    }
    let scaled = (life_s as f64 * TICKS_PER_SECOND).trunc();
    scaled.clamp(1.0, i32::MAX as f64) as i32
}

/// Converts muzzle speed from meters/second (as stored in TaCZ `bullet.speed`) into blocks/tick.
#[inline]
pub fn speed_mps_to_blocks_per_tick(speed_mps: f32) -> f64 {
    if !speed_mps.is_finite() || speed_mps <= 0.0 {
        return 0.0;
    }
    (speed_mps as f64) / TICKS_PER_SECOND
}

/// Computes the initial spawn position of a bullet matching TaCZ `EntityKineticBullet`:
/// midpoint between `old_pos` and `pos` of the shooter, plus `eye_height` along `+Y`.
#[inline]
pub fn compute_initial_spawn_pos(old_pos: [f64; 3], pos: [f64; 3], eye_height: f64) -> [f64; 3] {
    [
        0.5 * (old_pos[0] + pos[0]),
        0.5 * (old_pos[1] + pos[1]) + eye_height,
        0.5 * (old_pos[2] + pos[2]),
    ]
}

/// Vanilla `Projectile.shootFromRotation` as used by TaCZ: the unit look vector plus a
/// per-axis triangular error, scaled by the speed, plus the shooter's own velocity.
pub fn compute_initial_velocity(
    pitch_deg: f32,
    yaw_deg: f32,
    error: [f64; 3],
    velocity_bpt: f64,
    shooter_vel: [f64; 3],
    shooter_on_ground: bool,
) -> [f64; 3] {
    let pitch = (pitch_deg as f64).to_radians();
    let yaw = (yaw_deg as f64).to_radians();
    let look = [-yaw.sin() * pitch.cos(), -pitch.sin(), yaw.cos() * pitch.cos()];
    let speed = velocity_bpt.max(0.0);
    let shooter_vy = if shooter_on_ground { 0.0 } else { shooter_vel[1] };

    [
        (look[0] + error[0]) * speed + shooter_vel[0],
        (look[1] + error[1]) * speed + shooter_vy,
        (look[2] + error[2]) * speed + shooter_vel[2],
    ]
}

/// Vanilla `Projectile.getMovementToShoot` error scale per inaccuracy unit.
pub const INACCURACY_SCALE: f64 = 0.0172275;

/// Fixed Z length used by `EntityKineticBullet.shoot` (`EntityKineticBullet.java:357`).
pub const TACZ_SPREAD_FORWARD_Z: f64 = 8.0;

/// Exact TaCZ `EntityKineticBullet.shoot` + `shootFromRotation` (`EntityKineticBullet.java:356-373`):
/// rotates `(spread_x, spread_y, 8.0)` by `rotateX(pitch)` then `rotateY(-yaw)`, normalizes,
/// scales by `velocity_bpt`, and adds shooter velocity (`y` ignored on ground).
pub fn compute_tacz_spread_velocity(
    pitch_deg: f32,
    yaw_deg: f32,
    spread_x: f64,
    spread_y: f64,
    velocity_bpt: f64,
    shooter_vel: [f64; 3],
    shooter_on_ground: bool,
) -> [f64; 3] {
    let p = (pitch_deg as f64) * 0.017_453_292_384_743_69;
    let y = -(yaw_deg as f64) * 0.017_453_292_384_743_69;
    let (sp, cp) = p.sin_cos();
    let (sy, cy) = y.sin_cos();

    // Rotate X by pitch: (x, y*cp - z*sp, y*sp + z*cp)
    let x1 = spread_x;
    let y1 = spread_y * cp - TACZ_SPREAD_FORWARD_Z * sp;
    let z1 = spread_y * sp + TACZ_SPREAD_FORWARD_Z * cp;
    // Rotate Y by -yaw: (x1*cy + z1*sy, y1, -x1*sy + z1*cy)
    let rx = x1 * cy + z1 * sy;
    let ry = y1;
    let rz = -x1 * sy + z1 * cy;
    let len = (rx * rx + ry * ry + rz * rz).sqrt().max(1e-12);
    let speed = velocity_bpt.max(0.0);
    let shooter_vy = if shooter_on_ground { 0.0 } else { shooter_vel[1] };

    [
        (rx / len) * speed + shooter_vel[0],
        (ry / len) * speed + shooter_vy,
        (rz / len) * speed + shooter_vel[2],
    ]
}

/// Derives entity `(pitch_deg, yaw_deg)` angles in Minecraft convention from a 3D velocity vector.
pub fn velocity_to_rotation_deg(vel: [f64; 3]) -> (f32, f32) {
    let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
    if horiz <= 1e-12 && vel[1].abs() <= 1e-12 {
        return (0.0, 0.0);
    }
    let yaw_rad = (-vel[0]).atan2(vel[2]);
    let pitch_rad = (-vel[1]).atan2(horiz);
    (pitch_rad.to_degrees() as f32, yaw_rad.to_degrees() as f32)
}

/// Result of advancing [`KineticBulletEntity`] by one physics tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BulletPhysicsStep {
    /// Bullet position at the start of the tick (raycast start).
    pub start_pos: [f64; 3],
    /// Unclipped bullet position at the end of the tick (`start_pos + prev_vel`).
    pub end_pos: [f64; 3],
    /// Updated velocity after drag and gravity for the subsequent tick.
    pub updated_vel: [f64; 3],
    /// `true` if `tick_count >= life_ticks - 1` (bullet must despawn after this tick).
    pub expired: bool,
    /// `true` if an explosive timed fuse (`explosion.delay`) reached detonation on this tick.
    pub fuse_detonated: bool,
}

/// Server-authoritative (and client-predicted) kinetic projectile state (`EntityKineticBullet`).
#[derive(Clone, Debug, PartialEq)]
pub struct KineticBulletEntity {
    pub bullet_id: u64,
    pub owner_id: Option<i64>,
    pub gun_id: ResourceId,
    pub gun_display_id: ResourceId,
    pub ammo_id: ResourceId,
    pub start_pos: [f64; 3],
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub pitch_deg: f32,
    pub yaw_deg: f32,
    pub gravity: f32,
    pub friction: f32,
    pub pierce: u32,
    pub base_damage: f32,
    pub bullet_count: u32,
    pub shot_damage_multiplier: f32,
    pub effective_range: Option<f32>,
    pub armor_ignore_override: Option<f32>,
    pub head_shot_multiplier_override: Option<f32>,
    pub extra_damage: Option<ExtraDamageData>,
    pub knockback: f32,
    pub ignite: IgniteData,
    pub ignite_entity_time: u32,
    pub explosion: Option<ExplosionData>,
    pub explosion_delay_ticks: Option<i32>,
    pub is_tracer: bool,
    pub life_ticks: i32,
    pub tick_count: i32,
}

impl KineticBulletEntity {
    /// Creates a new kinetic bullet initialized from [`BulletData`] and initial trajectory state.
    pub fn from_bullet_data(
        bullet_id: u64,
        owner_id: Option<i64>,
        gun_id: ResourceId,
        gun_display_id: ResourceId,
        ammo_id: ResourceId,
        spawn_pos: [f64; 3],
        initial_vel: [f64; 3],
        bullet_data: &BulletData,
        is_tracer: bool,
    ) -> Self {
        let (pitch_deg, yaw_deg) = velocity_to_rotation_deg(initial_vel);
        let explosion = bullet_data.explosion.filter(|e| e.explode);
        // `EntityKineticBullet.java:215-222`: negative delay = impact-only; delay >= 0 -> max((int)(delay*20), 1).
        let explosion_delay_ticks = explosion.map(|e| {
            let j = (e.delay * 20.0) as i32;
            if j < 0 {
                i32::MAX
            } else {
                j.max(1)
            }
        });

        Self {
            bullet_id,
            owner_id,
            gun_id,
            gun_display_id,
            ammo_id,
            start_pos: spawn_pos,
            pos: spawn_pos,
            vel: initial_vel,
            pitch_deg,
            yaw_deg,
            gravity: bullet_data.gravity.max(0.0),
            friction: bullet_data.friction.clamp(0.0, 1.0),
            pierce: bullet_data.pierce.max(1),
            base_damage: bullet_data.damage.max(0.0),
            bullet_count: bullet_data.bullet_amount.max(1),
            shot_damage_multiplier: 1.0,
            effective_range: None,
            armor_ignore_override: None,
            head_shot_multiplier_override: None,
            extra_damage: bullet_data.extra_damage.clone(),
            knockback: bullet_data.knockback.max(0.0),
            ignite: bullet_data.ignite.unwrap_or_default(),
            ignite_entity_time: bullet_data.ignite_entity_time,
            explosion,
            explosion_delay_ticks,
            is_tracer,
            life_ticks: life_seconds_to_ticks(bullet_data.life),
            tick_count: 0,
        }
    }

    /// Returns the `[start, end]` movement segment for the current tick prior to stepping physics.
    #[inline]
    pub fn current_segment(&self) -> ([f64; 3], [f64; 3]) {
        (
            self.pos,
            [
                self.pos[0] + self.vel[0],
                self.pos[1] + self.vel[1],
                self.pos[2] + self.vel[2],
            ],
        )
    }

    /// Snapshots the wire payload for spawning/updating `tacz:kinetic_bullet`.
    pub fn to_payload(&self) -> KineticBulletPayload {
        KineticBulletPayload {
            version: KINETIC_BULLET_PAYLOAD_VERSION,
            owner_id: self.owner_id,
            ammo_id: self.ammo_id.clone(),
            gun_id: self.gun_id.clone(),
            gun_display_id: self.gun_display_id.clone(),
            pos: self.pos,
            vel: self.vel,
            pitch_deg: self.pitch_deg,
            yaw_deg: self.yaw_deg,
            gravity: self.gravity,
            friction: self.friction,
            pierce: self.pierce,
            life_ticks: self.life_ticks,
            is_tracer: self.is_tracer,
            has_explosion: self.explosion.is_some_and(|e| e.explode),
        }
    }

    /// Executes one ballistic physics tick:
    ///
    /// 1. Evaluates lifetime expiration (`tick_count >= life_ticks - 1`) and timed explosion fuse.
    /// 2. Steps `next_pos = pos + vel`.
    /// 3. Applies medium drag (`friction = 0.4` in water) and gravity (`gravity *= 0.6` in water):
    ///    `vel *= (1.0 - friction)` then `vel.y -= gravity`.
    pub fn tick_physics(&mut self, in_water: bool) -> BulletPhysicsStep {
        let start_pos = self.pos;
        let end_pos = [
            self.pos[0] + self.vel[0],
            self.pos[1] + self.vel[1],
            self.pos[2] + self.vel[2],
        ];

        let expired = self.tick_count >= self.life_ticks - 1;
        let fuse_detonated = self
            .explosion_delay_ticks
            .is_some_and(|delay| self.tick_count >= delay);

        self.pos = end_pos;

        let eff_friction = if in_water {
            WATER_FRICTION
        } else {
            (self.friction as f64).clamp(0.0, 1.0)
        };
        let eff_gravity = if in_water {
            (self.gravity as f64) * WATER_GRAVITY_FACTOR
        } else {
            self.gravity as f64
        };

        let drag_scale = (1.0 - eff_friction).max(0.0);
        self.vel[0] *= drag_scale;
        self.vel[1] *= drag_scale;
        self.vel[2] *= drag_scale;
        self.vel[1] -= eff_gravity;

        let (pitch, yaw) = velocity_to_rotation_deg(self.vel);
        self.pitch_deg = pitch;
        self.yaw_deg = yaw;
        self.tick_count = self.tick_count.saturating_add(1);

        BulletPhysicsStep {
            start_pos,
            end_pos,
            updated_vel: self.vel,
            expired,
            fuse_detonated,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_bullet_data() -> BulletData {
        BulletData {
            life: 1.0,
            bullet_amount: 1,
            damage: 9.0,
            tracer_count_interval: 1,
            extra_damage: None,
            speed: 200.0,
            gravity: 0.05,
            knockback: 0.2,
            friction: 0.01,
            pierce: 2,
            ignite: None,
            ignite_entity_time: 2,
            explosion: None,
        }
    }

    #[test]
    fn payload_round_trip_and_strict_65536_limit() {
        let payload = KineticBulletPayload {
            version: KINETIC_BULLET_PAYLOAD_VERSION,
            owner_id: Some(42),
            ammo_id: ResourceId::new("tacz", "762x39").unwrap(),
            gun_id: ResourceId::new("tacz", "ak47").unwrap(),
            gun_display_id: ResourceId::new("tacz", "ak47_display").unwrap(),
            pos: [100.5, 65.62, -240.25],
            vel: [0.0, -0.05, 18.0],
            pitch_deg: 1.5,
            yaw_deg: -90.0,
            gravity: 0.0245,
            friction: 0.01,
            pierce: 2,
            life_ticks: 20,
            is_tracer: true,
            has_explosion: false,
        };

        let encoded = payload.encode().expect("payload should encode");
        assert!(
            encoded.len() <= KINETIC_BULLET_PAYLOAD_LIMIT,
            "encoded len {} exceeded 65_536",
            encoded.len()
        );
        assert!(encoded.len() < 256, "compact binary payload should stay small");

        let decoded = KineticBulletPayload::decode(&encoded).expect("payload should decode");
        assert_eq!(decoded, payload);

        // Oversized payload (> 65_536 bytes) must be rejected on both encode and decode.
        let huge_path = "a".repeat(25_000);
        let oversized = KineticBulletPayload {
            ammo_id: ResourceId::new("tacz", &huge_path).unwrap(),
            gun_id: ResourceId::new("tacz", &huge_path).unwrap(),
            gun_display_id: ResourceId::new("tacz", &huge_path).unwrap(),
            ..payload
        };
        assert!(matches!(
            oversized.encode(),
            Err(BulletPayloadError::PayloadTooLarge {
                limit: KINETIC_BULLET_PAYLOAD_LIMIT,
                ..
            })
        ));

        let raw_oversized = vec![0u8; KINETIC_BULLET_PAYLOAD_LIMIT + 1];
        assert!(matches!(
            KineticBulletPayload::decode(&raw_oversized),
            Err(BulletPayloadError::PayloadTooLarge {
                size: 65_537,
                limit: KINETIC_BULLET_PAYLOAD_LIMIT
            })
        ));
    }

    #[test]
    fn spawn_position_and_initial_velocity_with_spread_and_ground_clamp() {
        let pos = compute_initial_spawn_pos([10.0, 64.0, 20.0], [12.0, 64.0, 24.0], 1.62);
        assert!((pos[0] - 11.0).abs() < 1e-9);
        assert!((pos[1] - 65.62).abs() < 1e-9);
        assert!((pos[2] - 22.0).abs() < 1e-9);

        // Zero pitch, zero yaw (South +Z), zero spread, shooter on ground (shooter_vel.y ignored).
        let v_south = compute_initial_velocity(0.0, 0.0, [0.0; 3], 10.0, [0.5, -0.08, 0.0], true);
        assert!((v_south[0] - 0.5).abs() < 1e-9);
        assert!(v_south[1].abs() < 1e-9);
        assert!((v_south[2] - 10.0).abs() < 1e-9);

        // Airborne shooter preserves vertical velocity.
        let v_air = compute_initial_velocity(0.0, 0.0, [0.0; 3], 10.0, [0.0, 0.42, 0.0], false);
        assert!((v_air[1] - 0.42).abs() < 1e-9);

        // Yaw = +90 deg (West -X), Pitch = +90 deg (Down -Y).
        let v_west = compute_initial_velocity(0.0, 90.0, [0.0; 3], 10.0, [0.0; 3], true);
        assert!((v_west[0] - (-10.0)).abs() < 1e-9);
        assert!(v_west[2].abs() < 1e-9);

        let v_down = compute_initial_velocity(90.0, 0.0, [0.0; 3], 10.0, [0.0; 3], true);
        assert!((v_down[1] - (-10.0)).abs() < 1e-9);
        assert!(v_down[2].abs() < 1e-9);

        // Non-zero horizontal spread deflects the trajectory; like vanilla, the vector is not renormalised.
        let v_spread = compute_initial_velocity(0.0, 0.0, [0.1, -0.05, 0.0], 16.0, [0.0; 3], true);
        assert!(v_spread[0] > 0.0 && v_spread[1] < 0.0 && v_spread[2] > 0.0);

        // Exact TaCZ `EntityKineticBullet.shoot`: always normalized to `velocity_bpt` when stationary.
        let vt = compute_tacz_spread_velocity(0.0, 0.0, 0.5, -0.25, 16.0, [0.0; 3], true);
        let vt_len = (vt[0] * vt[0] + vt[1] * vt[1] + vt[2] * vt[2]).sqrt();
        assert!((vt_len - 16.0).abs() < 1e-9, "expected exact speed 16.0, got {vt_len}");
        assert!(vt[0] > 0.0 && vt[1] < 0.0 && vt[2] > 0.0);
    }

    #[test]
    fn ballistic_gravity_bullet_drop_water_drag_and_lifetime() {
        let mut data = sample_bullet_data();
        data.life = 0.15; // 3 ticks
        data.gravity = 0.1;
        data.friction = 0.02;

        let mut bullet = KineticBulletEntity::from_bullet_data(
            1,
            Some(7),
            ResourceId::new("tacz", "m24").unwrap(),
            ResourceId::new("tacz", "m24_display").unwrap(),
            ResourceId::new("tacz", "308").unwrap(),
            [0.0, 70.0, 0.0],
            [0.0, 0.0, 10.0],
            &data,
            false,
        );
        assert_eq!(bullet.life_ticks, 3);

        // Tick 0 (air): moves along initial horizontal velocity, then drops Y velocity by gravity.
        let s0 = bullet.tick_physics(false);
        assert!(!s0.expired);
        assert_eq!(s0.end_pos, [0.0, 70.0, 10.0]);
        assert!((bullet.vel[2] - 9.8).abs() < 1e-6);
        assert!((bullet.vel[1] - (-0.1)).abs() < 1e-6);

        // Tick 1 (air): bullet drops below y = 70.0 due to accumulated downward velocity!
        let s1 = bullet.tick_physics(false);
        assert!(!s1.expired);
        assert!((s1.end_pos[1] - 69.9).abs() < 1e-6);
        assert!((bullet.vel[1] - (-0.1 * 0.98 - 0.1)).abs() < 1e-6);

        // Tick 2 (water): friction overrides to 0.4 (0.6x retention), gravity scales by 0.6 (0.06),
        // and tick_count (2) >= life_ticks - 1 (2) triggers expiration!
        let vy_before_water = bullet.vel[1];
        let vz_before_water = bullet.vel[2];
        let s2 = bullet.tick_physics(true);
        assert!(s2.expired);
        assert!((bullet.vel[2] - vz_before_water * 0.6).abs() < 1e-6);
        assert!((bullet.vel[1] - (vy_before_water * 0.6 - 0.06)).abs() < 1e-6);
        assert!(bullet.pos[1] < 69.9, "bullet must continue falling under gravity");
    }
}
