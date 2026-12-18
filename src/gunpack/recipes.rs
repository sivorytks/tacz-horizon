//! Gun smith table recipes (`tacz:gun_smith_table_crafting`) and `RecipeFilter`
//! (`LiteralFilter` / `RegexFilter`).

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::{GunPackError, ResourceId};

fn default_one() -> u32 {
    1
}

/// Expected recipe type identifier for TaCZ gun smith table recipes.
pub const GUN_SMITH_TABLE_RECIPE_TYPE: &str = "tacz:gun_smith_table_crafting";

/// Single gun smith table recipe (`data/<ns>/recipe/**/*.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GunSmithTableRecipe {
    #[serde(rename = "type")]
    pub recipe_type: ResourceId,
    #[serde(default)]
    pub materials: Vec<GunSmithTableIngredient>,
    pub result: GunSmithTableResult,
}

/// Ingredient requirement in a gun smith table recipe.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GunSmithTableIngredient {
    pub item: IngredientSpec,
    #[serde(default = "default_one")]
    pub count: u32,
}

/// Item or tag matcher for a recipe ingredient.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IngredientSpec {
    Tag { tag: String },
    Item { item: String },
    Raw(serde_json::Value),
}

/// Output of a gun smith table recipe (`gun`, `ammo`, `attachment`, or `custom`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GunSmithTableResult {
    #[serde(rename = "type")]
    pub result_type: String,
    #[serde(default)]
    pub id: Option<ResourceId>,
    #[serde(default = "default_one")]
    pub count: u32,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub item: Option<serde_json::Value>,
    #[serde(default)]
    pub extra_tag: Option<serde_json::Value>,
}

/// Raw `recipe_filters/*.json` configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeFilter {
    #[serde(default)]
    pub whitelist: Vec<String>,
    #[serde(default)]
    pub blacklist: Vec<String>,
}

/// Single compiled rule in a `RecipeFilter`.
#[derive(Clone, Debug)]
pub enum FilterRule {
    Literal(String),
    Regex(Regex),
}

impl FilterRule {
    /// Compiles a rule string: entries starting with `^` are treated as `Regex`,
    /// all others as exact `Literal` matches (matching TaCZ `RecipeFilter`).
    pub fn parse(pattern: &str) -> Result<Self, GunPackError> {
        let trimmed = pattern.trim();
        if trimmed.starts_with('^') {
            let regex = Regex::new(trimmed)
                .map_err(|e| GunPackError::InvalidRegex(format!("'{trimmed}': {e}")))?;
            Ok(Self::Regex(regex))
        } else {
            Ok(Self::Literal(trimmed.to_owned()))
        }
    }

    /// Returns `true` if `candidate` matches this rule.
    pub fn matches(&self, candidate: &str) -> bool {
        match self {
            Self::Literal(lit) => lit == candidate,
            Self::Regex(re) => re.is_match(candidate),
        }
    }
}

/// Compiled `RecipeFilter` ready for fast recipe visibility checks.
#[derive(Clone, Debug, Default)]
pub struct CompiledRecipeFilter {
    whitelist: Vec<FilterRule>,
    blacklist: Vec<FilterRule>,
}

impl CompiledRecipeFilter {
    /// Compiles a raw [`RecipeFilter`] into literal and regex matchers.
    pub fn compile(filter: &RecipeFilter) -> Result<Self, GunPackError> {
        let mut whitelist = Vec::with_capacity(filter.whitelist.len());
        for entry in &filter.whitelist {
            whitelist.push(FilterRule::parse(entry)?);
        }
        let mut blacklist = Vec::with_capacity(filter.blacklist.len());
        for entry in &filter.blacklist {
            blacklist.push(FilterRule::parse(entry)?);
        }
        Ok(Self {
            whitelist,
            blacklist,
        })
    }

    /// Returns `true` if `recipe_id` passes the whitelist (or whitelist is empty)
    /// and is not excluded by the blacklist.
    pub fn is_allowed(&self, recipe_id: &ResourceId) -> bool {
        let id_str = recipe_id.to_string();
        let whitelisted =
            self.whitelist.is_empty() || self.whitelist.iter().any(|r| r.matches(&id_str));
        if !whitelisted {
            return false;
        }
        !self.blacklist.iter().any(|r| r.matches(&id_str))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gunpack::jsonc::from_jsonc_str;

    #[test]
    fn recipe_filter_handles_literal_and_regex_rules() {
        let raw = r#"
        {
            // Regex whitelist + literal blacklist
            "whitelist": ["^tacz:gun/.*$", "custom:special"],
            "blacklist": ["tacz:gun/test", "^tacz:gun/wip_.*$"]
        }
        "#;
        let filter: RecipeFilter = from_jsonc_str(raw).unwrap();
        let compiled = CompiledRecipeFilter::compile(&filter).unwrap();

        assert!(compiled.is_allowed(&ResourceId::parse("tacz:gun/ak47").unwrap()));
        assert!(compiled.is_allowed(&ResourceId::parse("custom:special").unwrap()));
        assert!(!compiled.is_allowed(&ResourceId::parse("tacz:gun/test").unwrap()));
        assert!(!compiled.is_allowed(&ResourceId::parse("tacz:gun/wip_laser").unwrap()));
        assert!(!compiled.is_allowed(&ResourceId::parse("other:gun/ak47").unwrap()));

        // Empty whitelist allows everything except blacklisted items.
        let open = CompiledRecipeFilter::compile(&RecipeFilter {
            whitelist: vec![],
            blacklist: vec!["tacz:test".into()],
        })
        .unwrap();
        assert!(open.is_allowed(&ResourceId::parse("tacz:ak47").unwrap()));
        assert!(!open.is_allowed(&ResourceId::parse("tacz:test").unwrap()));
    }

    #[test]
    fn deserializes_gun_and_ammo_recipes() {
        let gun_recipe_json = r#"
        {
            "materials": [
                { "item": { "tag": "c:ingots/iron" }, "count": 38 },
                { "item": { "item": "minecraft:iron_block" }, "count": 2 }
            ],
            "result": { "type": "gun", "id": "tacz:ak47" },
            "type": "tacz:gun_smith_table_crafting"
        }
        "#;
        let recipe: GunSmithTableRecipe = from_jsonc_str(gun_recipe_json).unwrap();
        assert_eq!(recipe.recipe_type.to_string(), GUN_SMITH_TABLE_RECIPE_TYPE);
        assert_eq!(recipe.materials.len(), 2);
        assert_eq!(recipe.result.result_type, "gun");
        assert_eq!(recipe.result.id.unwrap().to_string(), "tacz:ak47");
        assert_eq!(recipe.result.count, 1);
    }
}
