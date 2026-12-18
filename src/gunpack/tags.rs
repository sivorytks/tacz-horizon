//! Attachment compatibility tag matcher (`AllowAttachmentTagMatcher`) with cycle detection.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use super::{GunPackError, ResourceId, TACZ_NAMESPACE};

/// Stores `tacz_tags/attachments/*.json` lists and resolves recursive `#namespace:tag` references.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowAttachmentTagMatcher {
    tags: BTreeMap<ResourceId, Vec<String>>,
}

impl AllowAttachmentTagMatcher {
    /// Creates an empty tag matcher.
    pub fn new() -> Self {
        Self::default()
    }

    /// Merges entries into `tag_id` (matching TaCZ `scanDirectoryAll` layer merging).
    pub fn merge_tag(&mut self, tag_id: ResourceId, entries: Vec<String>) {
        self.tags.entry(tag_id).or_default().extend(entries);
    }

    /// Returns the raw tag map.
    pub fn tags(&self) -> &BTreeMap<ResourceId, Vec<String>> {
        &self.tags
    }

    /// Resolves all concrete attachment IDs referenced by `tag_id`, recursively expanding
    /// `#namespace:tag` entries and returning `Err(GunPackError::TagCycle)` on cycles.
    pub fn resolve_tag(&self, tag_id: &ResourceId) -> Result<BTreeSet<ResourceId>, GunPackError> {
        let mut visiting = HashSet::new();
        let mut resolved = BTreeSet::new();
        self.resolve_recursive(tag_id, &mut visiting, &mut resolved)?;
        Ok(resolved)
    }

    fn resolve_recursive(
        &self,
        tag_id: &ResourceId,
        visiting: &mut HashSet<ResourceId>,
        out: &mut BTreeSet<ResourceId>,
    ) -> Result<(), GunPackError> {
        if !visiting.insert(tag_id.clone()) {
            return Err(GunPackError::TagCycle(format!(
                "cyclic tag reference involving '#{tag_id}'"
            )));
        }

        if let Some(entries) = self.tags.get(tag_id) {
            for raw in entries {
                let entry = raw.trim();
                if entry.is_empty() {
                    continue;
                }
                if let Some(nested) = entry.strip_prefix('#') {
                    let nested_id = ResourceId::parse_with_default(nested, TACZ_NAMESPACE)?;
                    self.resolve_recursive(&nested_id, visiting, out)?;
                } else {
                    let att_id = ResourceId::parse_with_default(entry, TACZ_NAMESPACE)?;
                    out.insert(att_id);
                }
            }
        }

        visiting.remove(tag_id);
        Ok(())
    }

    /// Checks whether `attachment_id` is allowed on `gun_id` via
    /// `<gun_ns>:allow_attachments/<gun_path>`.
    ///
    /// Returns `false` if the tag is missing or contains an invalid/cyclic reference.
    pub fn check_attachment_allowed(
        &self,
        gun_id: &ResourceId,
        attachment_id: &ResourceId,
    ) -> bool {
        let Ok(allow_tag) = ResourceId::new(
            gun_id.namespace(),
            format!("allow_attachments/{}", gun_id.path()),
        ) else {
            return false;
        };
        let mut visited = HashSet::new();
        self.contains_safe(&allow_tag, attachment_id, &mut visited)
    }

    fn contains_safe(
        &self,
        tag_id: &ResourceId,
        target: &ResourceId,
        visited: &mut HashSet<ResourceId>,
    ) -> bool {
        if !visited.insert(tag_id.clone()) {
            return false;
        }
        let Some(entries) = self.tags.get(tag_id) else {
            return false;
        };
        for raw in entries {
            let entry = raw.trim();
            if let Some(nested) = entry.strip_prefix('#') {
                if let Ok(nested_id) = ResourceId::parse_with_default(nested, TACZ_NAMESPACE)
                    && self.contains_safe(&nested_id, target, visited)
                {
                    return true;
                }
            } else if let Ok(att_id) = ResourceId::parse_with_default(entry, TACZ_NAMESPACE)
                && &att_id == target
            {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_nested_tags_and_matches_gun_allow_list() {
        let mut matcher = AllowAttachmentTagMatcher::new();
        matcher.merge_tag(
            ResourceId::parse("tacz:scope_sight").unwrap(),
            vec!["tacz:sight_coyote".into(), "tacz:sight_deltapoint_rifle".into()],
        );
        matcher.merge_tag(
            ResourceId::parse("tacz:allow_attachments/ak47").unwrap(),
            vec!["#tacz:scope_sight".into(), "tacz:muzzle_brake_pioneer".into()],
        );

        let resolved = matcher
            .resolve_tag(&ResourceId::parse("tacz:allow_attachments/ak47").unwrap())
            .unwrap();
        assert_eq!(resolved.len(), 3);
        assert!(resolved.contains(&ResourceId::parse("tacz:sight_coyote").unwrap()));

        let ak47 = ResourceId::parse("tacz:ak47").unwrap();
        assert!(matcher.check_attachment_allowed(
            &ak47,
            &ResourceId::parse("tacz:sight_coyote").unwrap()
        ));
        assert!(matcher.check_attachment_allowed(
            &ak47,
            &ResourceId::parse("tacz:muzzle_brake_pioneer").unwrap()
        ));
        assert!(!matcher.check_attachment_allowed(
            &ak47,
            &ResourceId::parse("tacz:scope_standard_8x").unwrap()
        ));
    }

    #[test]
    fn detects_cycles_and_never_infinite_loops() {
        let mut matcher = AllowAttachmentTagMatcher::new();
        matcher.merge_tag(
            ResourceId::parse("tacz:tag_a").unwrap(),
            vec!["#tacz:tag_b".into()],
        );
        matcher.merge_tag(
            ResourceId::parse("tacz:tag_b").unwrap(),
            vec!["#tacz:tag_a".into()],
        );

        let err = matcher.resolve_tag(&ResourceId::parse("tacz:tag_a").unwrap());
        assert!(matches!(err, Err(GunPackError::TagCycle(_))));

        matcher.merge_tag(
            ResourceId::parse("tacz:allow_attachments/ak47").unwrap(),
            vec!["#tacz:tag_a".into()],
        );
        assert!(!matcher.check_attachment_allowed(
            &ResourceId::parse("tacz:ak47").unwrap(),
            &ResourceId::parse("tacz:sight_coyote").unwrap()
        ));
    }
}
