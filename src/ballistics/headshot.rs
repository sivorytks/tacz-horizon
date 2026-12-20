//! Entity headshot detection: custom per-entity [`HeadShotAabbRegistry`] overrides and
//! default `(eye_height - 0.25) < local_y < (eye_height + 0.25)` threshold matching TaCZ.

use std::collections::HashMap;
use std::fmt;

use crate::ballistics::hitbox_helper::Aabb;

/// Half-height window around `eye_height` used when no custom `HeadShotAABB` is registered.
pub const DEFAULT_HEADSHOT_EYE_MARGIN: f64 = 0.25;

/// Error returned when parsing a TaCZ `HeadShotAABB` rule string (`"<ns:id> [x1, y1, z1, x2, y2, z2]"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadShotRuleParseError(pub String);

impl fmt::Display for HeadShotRuleParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid HeadShotAABB config rule: {}", self.0)
    }
}

impl std::error::Error for HeadShotRuleParseError {}

/// Registry of custom entity-local headshot bounding boxes (`hit_pos - entity_pos`).
#[derive(Clone, Debug, Default)]
pub struct HeadShotAabbRegistry {
    boxes: HashMap<String, Aabb>,
}

impl HeadShotAabbRegistry {
    /// Creates an empty [`HeadShotAabbRegistry`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a custom local-space [`Aabb`] (relative to entity feet position) for `entity_type`.
    pub fn register(&mut self, entity_type: impl Into<String>, local_aabb: Aabb) {
        self.boxes.insert(entity_type.into(), local_aabb);
    }

    /// Parses and registers a TaCZ `HeadShotAABB` rule of the form:
    /// `"minecraft:iron_golem [-0.25, 2.2, -0.25, 0.25, 2.9, 0.25]"`.
    pub fn parse_and_register(&mut self, rule: &str) -> Result<(), HeadShotRuleParseError> {
        let trimmed = rule.trim();
        let open_bracket = trimmed
            .find('[')
            .ok_or_else(|| HeadShotRuleParseError("missing '['".to_owned()))?;
        let close_bracket = trimmed
            .rfind(']')
            .ok_or_else(|| HeadShotRuleParseError("missing ']'".to_owned()))?;
        if close_bracket <= open_bracket {
            return Err(HeadShotRuleParseError("malformed bracket range".to_owned()));
        }

        let entity_type = trimmed[..open_bracket].trim();
        if entity_type.is_empty() || !entity_type.contains(':') {
            return Err(HeadShotRuleParseError(
                "expected namespaced entity id before '['".to_owned(),
            ));
        }

        let coords_str = trimmed[open_bracket + 1..close_bracket]
            .trim()
            .trim_end_matches(',');
        let mut coords = [0.0_f64; 6];
        let parts: Vec<&str> = coords_str.split(',').collect();
        if parts.len() != 6 {
            return Err(HeadShotRuleParseError(format!(
                "expected 6 coordinates, got {}",
                parts.len()
            )));
        }
        for (i, part) in parts.iter().enumerate() {
            let val: f64 = part
                .trim()
                .parse()
                .map_err(|_| HeadShotRuleParseError(format!("invalid float '{}'", part.trim())))?;
            if !val.is_finite() {
                return Err(HeadShotRuleParseError("non-finite coordinate".to_owned()));
            }
            coords[i] = val;
        }

        self.register(
            entity_type.to_owned(),
            Aabb::new([coords[0], coords[1], coords[2]], [coords[3], coords[4], coords[5]]),
        );
        Ok(())
    }

    /// Looks up a registered custom local-space [`Aabb`] for `entity_type`.
    #[inline]
    pub fn get(&self, entity_type: &str) -> Option<Aabb> {
        self.boxes.get(entity_type).copied()
    }

    /// Number of custom headshot entries currently registered.
    #[inline]
    pub fn len(&self) -> usize {
        self.boxes.len()
    }

    /// Returns `true` if no custom headshot entries are registered.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.boxes.is_empty()
    }
}

/// Evaluates whether an entity impact at `hit_pos` qualifies as a headshot:
///
/// 1. Computes `local = hit_pos - entity_pos`.
/// 2. If `entity_type` has a custom entry in `registry`, checks `custom_aabb.contains(local)`.
/// 3. Otherwise falls back to TaCZ's default eye-height band:
///    `(eye_height - 0.25) < local.y < (eye_height + 0.25)`.
pub fn is_headshot(
    entity_type: Option<&str>,
    entity_pos: [f64; 3],
    eye_height: Option<f64>,
    hit_pos: [f64; 3],
    registry: &HeadShotAabbRegistry,
) -> bool {
    let local = [
        hit_pos[0] - entity_pos[0],
        hit_pos[1] - entity_pos[1],
        hit_pos[2] - entity_pos[2],
    ];

    if let Some(custom_box) = entity_type.and_then(|id| registry.get(id)) {
        return custom_box.contains(local);
    }

    let Some(eh) = eye_height.filter(|eh| eh.is_finite() && *eh > 0.0) else {
        return false;
    };

    (eh - DEFAULT_HEADSHOT_EYE_MARGIN) < local[1] && local[1] < (eh + DEFAULT_HEADSHOT_EYE_MARGIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_eye_height_band_detects_headshot_strictly_within_quarter_block() {
        let reg = HeadShotAabbRegistry::new();
        let feet = [10.0, 64.0, -5.0];
        let eye_h = Some(1.62);

        // Direct eye level (local_y = 1.62) -> headshot.
        assert!(is_headshot(
            Some("minecraft:player"),
            feet,
            eye_h,
            [10.1, 65.62, -5.0],
            &reg
        ));
        // Chin / forehead inside (1.37, 1.87) -> headshot.
        assert!(is_headshot(
            Some("minecraft:zombie"),
            feet,
            eye_h,
            [10.0, 65.40, -5.0],
            &reg
        ));
        assert!(is_headshot(
            Some("minecraft:zombie"),
            feet,
            eye_h,
            [10.0, 65.86, -5.0],
            &reg
        ));

        // Outside the +-0.25 eye-height band (below chin 1.36, above crown 1.88, torso 1.00)
        // and exact dyadic boundary (eye_h = 1.625 +- 0.25) -> NOT headshot.
        assert!(!is_headshot(
            Some("minecraft:zombie"),
            feet,
            eye_h,
            [10.0, 65.36, -5.0],
            &reg
        ));
        assert!(!is_headshot(
            Some("minecraft:zombie"),
            feet,
            eye_h,
            [10.0, 65.88, -5.0],
            &reg
        ));
        assert!(!is_headshot(
            Some("minecraft:zombie"),
            feet,
            Some(1.625),
            [10.0, 64.0 + 1.375, -5.0],
            &reg
        ));
        assert!(!is_headshot(
            Some("minecraft:zombie"),
            feet,
            Some(1.625),
            [10.0, 64.0 + 1.875, -5.0],
            &reg
        ));
        assert!(!is_headshot(
            Some("minecraft:zombie"),
            feet,
            eye_h,
            [10.0, 65.00, -5.0],
            &reg
        ));
    }

    #[test]
    fn custom_headshot_aabb_overrides_default_eye_height() {
        let mut reg = HeadShotAabbRegistry::new();
        reg.parse_and_register("minecraft:iron_golem [-0.25, 2.2, -0.25, 0.25, 2.9, 0.25]")
            .expect("rule should parse");

        let feet = [0.0, 70.0, 0.0];
        // Inside custom box -> headshot even if eye_height is different.
        assert!(is_headshot(
            Some("minecraft:iron_golem"),
            feet,
            Some(1.62),
            [0.1, 72.5, -0.1],
            &reg
        ));

        // At 1.62 above feet (default eye_height), outside custom box -> NOT headshot!
        assert!(!is_headshot(
            Some("minecraft:iron_golem"),
            feet,
            Some(1.62),
            [0.0, 71.62, 0.0],
            &reg
        ));

        // Optional trailing comma allowed by `HeadShotAABBConfigRead.java:15`.
        reg.parse_and_register("minecraft:zombie [-0.4, 1.4, -0.4, 0.4, 1.9, 0.4,]")
            .expect("trailing comma rule should parse");
        assert!(is_headshot(
            Some("minecraft:zombie"),
            [0.0, 64.0, 0.0],
            Some(1.74),
            [0.0, 65.5, 0.0],
            &reg
        ));
    }
}
