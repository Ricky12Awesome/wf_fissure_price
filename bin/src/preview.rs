//! Reward cards with made-up rewards, to show how settings look without the game.
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use ab_glyph::FontArc;
use image::RgbaImage;
use lib::theme::Theme;
use lib::wfinfo::{Item, RewardSet};

use crate::hud;
use crate::inventory::Inventory;

struct Sample {
    rewards: Vec<Option<Item>>,
    inventory: Inventory,
}

static SAMPLE: LazyLock<Sample> = LazyLock::new(|| {
    let mut sets: HashMap<String, RewardSet> =
        serde_json::from_str(include_str!("../../assets/sets.json")).expect("valid recipes");
    let mut reward = |family: &str, mut item: Item, platinum| {
        let mut set = sets.remove(family).expect("known set");
        set.platinum = platinum;
        item.set = Some(Arc::new(set));
        Some(item)
    };
    let part = |name: &str, platinum, ducats, vaulted| {
        Item::new(name.into(), Some(platinum), Some(ducats), false, vaulted)
    };
    // Between them, these show every color and state that a card can have.
    let rewards = vec![
        reward(
            "Braton Prime",
            part("Braton Prime Barrel", 6.0, 15, false),
            Some(28.0),
        ),
        reward(
            "Saryn Prime",
            part("Saryn Prime Neuroptics Blueprint", 42.0, 100, true),
            Some(115.0),
        ),
        reward(
            "Forma",
            Item::new("Forma Blueprint".into(), None, None, true, false),
            None,
        ),
        reward(
            "Orthos Prime",
            part("Orthos Prime Blade", 9.0, 45, true),
            Some(31.0),
        ),
    ];
    let inventory = Inventory::parse(
        br#"{
            "Recipes": [
                {"ItemType": "/Lotus/Types/Recipes/WarframeRecipes/SarynPrimeBlueprint", "ItemCount": 1},
                {"ItemType": "/Lotus/Types/Recipes/WarframeRecipes/SarynPrimeSystemsBlueprint", "ItemCount": 2},
                {"ItemType": "/Lotus/Types/Recipes/Components/FormaBlueprint", "ItemCount": 7},
                {"ItemType": "/Lotus/Types/Recipes/Weapons/PolearmPrimeBlueprint", "ItemCount": 1}
            ],
            "MiscItems": [
                {"ItemType": "/Lotus/Types/Recipes/WarframeRecipes/SarynPrimeChassisComponent", "ItemCount": 1},
                {"ItemType": "/Lotus/Types/Recipes/Weapons/WeaponParts/PrimePolearmBlade", "ItemCount": 1},
                {"ItemType": "/Lotus/Types/Recipes/Weapons/WeaponParts/BratonPrimeStock", "ItemCount": 3},
                {"ItemType": "/Lotus/Types/Items/MiscItems/Forma", "ItemCount": 2}
            ],
            "Suits": [],
            "Melee": [],
            "LongGuns": [{"ItemType": "/Lotus/Weapons/Tenno/Rifle/BratonPrime"}]
        }"#,
    )
    .expect("valid inventory");
    Sample { rewards, inventory }
});

/// The number of cards that [`cards`] draws, as for a full squad.
pub const CARDS: usize = 4;

/// Drawn by the same code as in the game. `limits` is the size of the screen.
pub fn cards(
    theme: &Theme,
    font: &FontArc,
    scale: f32,
    limits: (u32, u32),
) -> anyhow::Result<RgbaImage> {
    let Sample { rewards, inventory } = &*SAMPLE;
    hud::render_with_inventory(rewards, theme, font, scale, limits, Some(inventory))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_know_their_parts() {
        assert_eq!(SAMPLE.rewards.len(), CARDS);
        for item in SAMPLE.rewards.iter().flatten() {
            let set = item.set.as_ref().unwrap();
            let part = set.parts.iter().find(|part| item.is_part(part));
            let part = part.unwrap_or_else(|| panic!("{} has no part", item.name));
            assert!(SAMPLE.inventory.owned(part).is_some());
            assert!(SAMPLE.inventory.status(set).is_some(), "{}", item.name);
        }
    }
}
