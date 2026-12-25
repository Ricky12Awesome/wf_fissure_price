#![allow(unused)]

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use palette::num::MinMax;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub type PriceItems = Vec<PriceItem>;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PriceItem {
    pub name: String,
    #[serde(deserialize_with = "serde_aux::prelude::deserialize_number_from_string")]
    pub custom_avg: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DucatItem {
    #[serde(default)]
    pub ducats: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum EquipmentType {
    Warframes,
    Primary,
    Secondary,
    Melee,
    Sentinels,
    Archwing,
    #[serde(rename = "Arch-Gun")]
    ArchGun,
    #[serde(rename = "Arch-Melee")]
    ArchMelee,
    Skins,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EquipmentItem {
    #[serde(rename = "type")]
    pub item_type: EquipmentType,
    pub vaulted: bool,
    pub parts: HashMap<String, DucatItem>,
}

#[derive(Copy, Clone, Debug, Serialize, Deserialize)]
pub enum Refinement {
    Intact,
    Exceptional,
    Flawless,
    Radiant,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Relic {
    pub vaulted: bool,
    pub rare1: Option<String>,
    pub uncommon1: Option<String>,
    pub uncommon2: Option<String>,
    pub common1: Option<String>,
    pub common2: Option<String>,
    pub common3: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Relics {
    #[serde(rename = "Lith")]
    pub lith: HashMap<String, Relic>,
    #[serde(rename = "Neo")]
    pub neo: HashMap<String, Relic>,
    #[serde(rename = "Meso")]
    pub meso: HashMap<String, Relic>,
    #[serde(rename = "Axi")]
    pub axi: HashMap<String, Relic>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FilteredItems {
    pub errors: Vec<String>,
    pub relics: Relics,
    pub eqmt: HashMap<String, EquipmentItem>,
    pub ignored_items: HashMap<String, DucatItem>,
}

impl Refinement {
    pub fn common_chance(&self) -> f32 {
        match self {
            Refinement::Intact => 0.2533,
            Refinement::Exceptional => 0.2333,
            Refinement::Flawless => 0.2,
            Refinement::Radiant => 0.1667,
        }
    }

    pub fn uncommon_chance(&self) -> f32 {
        match self {
            Refinement::Intact => 0.11,
            Refinement::Exceptional => 0.13,
            Refinement::Flawless => 0.17,
            Refinement::Radiant => 0.20,
        }
    }

    pub fn rare_chance(&self) -> f32 {
        match self {
            Refinement::Intact => 0.02,
            Refinement::Exceptional => 0.04,
            Refinement::Flawless => 0.06,
            Refinement::Radiant => 0.1,
        }
    }
}

pub fn load_from_str<T: DeserializeOwned>(json: &str) -> crate::Result<T> {
    serde_json::from_str::<T>(json).map_err(Into::into)
}

pub fn load_from_reader<T: DeserializeOwned>(json: impl Read) -> crate::Result<T> {
    serde_json::from_reader::<_, T>(json).map_err(Into::into)
}

#[derive(Debug, Deserialize)]
pub struct SetPart {
    pub name: String,
    /// WFHelper ItemType for the reward and, where applicable, its built result.
    pub item: Option<String>,
    pub built: Option<String>,
    pub required: usize,
}

#[derive(Debug, Deserialize)]
pub struct RewardSet {
    pub product: Option<String>,
    pub section: Option<String>,
    pub parts: Vec<SetPart>,
    #[serde(skip)]
    pub platinum: Option<f32>,
}

impl RewardSet {
    fn unmapped<'a>(names: impl Iterator<Item = &'a String>) -> Self {
        let mut parts: Vec<_> = names
            .map(|name| SetPart {
                name: name.clone(),
                item: None,
                built: None,
                required: 1,
            })
            .collect();
        parts.sort_by(|a, b| {
            b.name
                .ends_with(" Blueprint")
                .cmp(&a.name.ends_with(" Blueprint"))
                .then(a.name.cmp(&b.name))
        });
        Self {
            product: None,
            section: None,
            parts,
            platinum: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    tokens: Vec<String>,
    pub name: String,
    pub platinum: Option<f32>,
    pub ducats: Option<usize>,
    pub ignored: bool,
    pub vaulted: Option<bool>,
    pub set: Option<Arc<RewardSet>>,
    pub quantity: usize,
}

impl Item {
    pub fn new(
        name: String,
        platinum: Option<f32>,
        ducats: Option<usize>,
        ignored: bool,
        vaulted: impl Into<Option<bool>>,
    ) -> Self {
        Self {
            tokens: name.split_ascii_whitespace().map(str::to_owned).collect(),
            name,
            platinum,
            ducats,
            ignored,
            vaulted: vaulted.into(),
            set: None,
            quantity: 1,
        }
    }

    pub fn is_part(&self, part: &SetPart) -> bool {
        part_key(&self.name) == part_key(&part.name)
    }

    pub fn vaulted_label(&self) -> &'static str {
        match self.vaulted {
            Some(true) => "true",
            Some(false) => "false",
            None => "?",
        }
    }
}

// The equipment feed omits "Blueprint" on these components. Keep the
// blueprint for the whole item distinct from finished gear (e.g. Lex Prime).
fn has_blueprint_alias(name: &str) -> bool {
    matches!(
        name.split_ascii_whitespace().next_back(),
        Some("Chassis" | "Neuroptics" | "Systems" | "Harness" | "Wings")
    )
}

fn part_key(name: &str) -> &str {
    name.strip_suffix(" Blueprint")
        .filter(|base| has_blueprint_alias(base))
        .unwrap_or(name)
}

// Untradable rewards have no price listing, so only filtered_items names them.
const IGNORED_REWARDS: [&str; 5] = [
    "Forma Blueprint",
    "Ayatan Amber Star",
    "Exilus Weapon Adapter Blueprint",
    "Kuva",
    "Riven Sliver",
];

#[derive(Default, Debug, Clone)]
pub struct Items {
    items: Vec<Item>,
    min_len: usize,
    max_len: usize,
}

impl Items {
    pub fn new(price_items: PriceItems, filtered_items: FilteredItems) -> Self {
        Self::from_feeds(Some(price_items), Some(filtered_items))
    }

    /// Values from a missing feed stay unknown on the rewards the other one lists.
    pub fn from_feeds(prices: Option<PriceItems>, filtered: Option<FilteredItems>) -> Self {
        // WFInfo supplies live values and OCR candidates. The bundled recipes
        // only enrich known rewards, never add stale candidates to the OCR pool.
        let mut sets: HashMap<String, RewardSet> =
            serde_json::from_str(include_str!("../../assets/sets.json")).expect("valid recipes");
        let mut parts = HashMap::new();
        let (eqmt, ignored) = match filtered {
            Some(f) => (f.eqmt, f.ignored_items.into_keys().collect()),
            None => {
                // The exception: without the feed's part list, an unpriced part would
                // match a similar priced one (Galariak as Gara) and show its price.
                for part in sets.values().flat_map(|set| &set.parts) {
                    let item = Item::new(part.name.clone(), None, None, false, None);
                    parts.insert(part_key(&part.name).to_owned(), item);
                }
                (HashMap::new(), IGNORED_REWARDS.map(String::from).to_vec())
            }
        };
        for (family, equipment) in eqmt {
            sets.entry(family)
                .or_insert_with(|| RewardSet::unmapped(equipment.parts.keys()));
            for (name, part) in equipment.parts {
                let key = part_key(&name).to_owned();
                let item = Item::new(name, None, Some(part.ducats), false, equipment.vaulted);
                parts.insert(key, item);
            }
        }
        for name in ignored {
            let key = part_key(&name).to_owned();
            parts.insert(key, Item::new(name, None, None, true, false));
        }

        // Prices can include new Prime parts before filtered_items lists them.
        // Join by part, never by prefix or by the price of the complete set.
        let mut set_prices = HashMap::new();
        for price in prices.unwrap_or_default() {
            if let Some(family) = price.name.strip_suffix(" Set") {
                set_prices.insert(family.to_owned(), price.custom_avg);
                continue;
            }
            let name = price.name.replace("Reciever", "Receiver");
            let key = part_key(&name);
            if let Some(item) = parts.get_mut(key) {
                if !item.ignored {
                    item.platinum = Some(price.custom_avg);
                }
            } else if name.contains(" Prime ") {
                let key = key.to_owned();
                parts.insert(
                    key,
                    Item::new(name, Some(price.custom_avg), None, false, None),
                );
            }
        }

        // Keep new, price-only Prime releases grouped until recipe data catches up.
        for (family, price) in set_prices {
            let set = sets.entry(family.clone()).or_insert_with(|| {
                RewardSet::unmapped(parts.values().filter_map(|p| {
                    let (base, _) = p.name.split_once(" Prime ")?;
                    (family.strip_suffix(" Prime") == Some(base)).then_some(&p.name)
                }))
            });
            set.platinum = Some(price);
        }
        for set in sets.into_values() {
            let set = Arc::new(set);
            for member in &set.parts {
                if let Some(item) = parts.get_mut(part_key(&member.name))
                    && (item.set.is_none() || set.product.is_some())
                {
                    item.set = Some(set.clone());
                }
            }
        }
        let items: Vec<_> = parts.into_values().collect();
        let min_len = items.iter().map(|item| item.name.len()).min().unwrap_or(0);
        let max_len = items.iter().map(|item| item.name.len()).max().unwrap_or(0);

        Self {
            items,
            min_len,
            max_len,
        }
    }

    pub const fn min_len(&self) -> usize {
        self.min_len
    }

    pub const fn max_len(&self) -> usize {
        self.max_len
    }

    pub fn find_item(&self, item_name: &str) -> Option<Item> {
        if let Some(item) = self.match_item(item_name, false) {
            return Some(item);
        }
        // The artwork behind a name can read as a few characters in front of it. The
        // name itself must be exact then. A word or number could belong to an item that
        // is not known yet, or to a quantity.
        let mut text = item_name.trim();
        while let Some((noise, name)) = text.split_once(char::is_whitespace) {
            let word = noise.len() >= 3 && noise.chars().all(char::is_alphabetic);
            if word || noise.contains(|c: char| c.is_ascii_digit()) {
                break;
            }
            text = name.trim_start();
            if let Some(item) = self.match_item(text, true) {
                return Some(item);
            }
        }
        None
    }

    fn match_item(&self, item_name: &str, exact: bool) -> Option<Item> {
        fn strip_quantity_prefix(name: &str) -> (usize, &str) {
            let name = name.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
            let count_len = name.bytes().take_while(u8::is_ascii_digit).count();
            let (count, rest) = name.split_at(count_len);
            if !count.bytes().any(|digit| digit != b'0') {
                return (1, name);
            }
            let rest = rest.trim_start();
            match rest.chars().next() {
                Some(marker @ ('x' | 'X' | '×')) => (
                    count.parse().unwrap_or(1),
                    rest[marker.len_utf8()..].trim_start(),
                ),
                _ => (1, name),
            }
        }

        fn normalize(name: &str) -> String {
            name.chars()
                .filter(char::is_ascii_alphanumeric)
                .map(|character| character.to_ascii_lowercase())
                .collect()
        }

        let (quantity, item_name) = strip_quantity_prefix(item_name);
        let item_name = normalize(item_name);
        if item_name.is_empty() {
            return None;
        }

        let mut best_match = None;
        let mut best_score = usize::MAX;
        let mut ambiguous = false;

        for item in &self.items {
            let Some(first_token) = item.tokens.first() else {
                continue;
            };
            let prefix = normalize(first_token);
            let prefix_errors = prefix.len() / 3;
            let min_prefix = prefix.len() - prefix_errors;
            let max_prefix = (prefix.len() + prefix_errors).min(item_name.len());

            // Generic words such as "Prime Systems" cannot identify the item's family.
            if !(min_prefix..=max_prefix).any(|length| {
                levenshtein::levenshtein(&prefix, &item_name[..length]) <= prefix_errors
            }) {
                continue;
            }

            // Price-only names keep the "Blueprint" that the equipment feed omits.
            let base = part_key(&item.name);
            let mut display_names = vec![normalize(base)];
            if has_blueprint_alias(base) {
                display_names.push(format!("{}blueprint", display_names[0]));
            }

            let score = display_names
                .iter()
                // Dropped letters should not also shrink the OCR error budget.
                .filter_map(|name| {
                    let score = levenshtein::levenshtein(name, &item_name);
                    let budget = name.len().max(item_name.len()) / 5;
                    (score <= if exact { 0 } else { budget }).then_some(score)
                })
                .min();

            let Some(score) = score else {
                continue;
            };
            if score < best_score {
                best_match = Some(item);
                best_score = score;
                ambiguous = false;
            } else if score == best_score {
                ambiguous = true;
            }
        }

        if ambiguous {
            return None;
        }
        let mut item = best_match.cloned()?;
        item.quantity = quantity;
        Some(item)
    }
}

pub struct WfInfo {
    client: reqwest::Client,
}

impl WfInfo {
    pub fn new() -> crate::Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(5))
            .build()?;

        Ok(Self { client })
    }

    pub async fn fetch(&self) -> crate::Result<(PriceItems, FilteredItems)> {
        let prices = self.fetch_prices().await?;
        let filtered = self.fetch_filtered_items().await?;

        Ok((prices, filtered))
    }

    pub async fn fetch_prices(&self) -> crate::Result<PriceItems> {
        self.client
            .get("https://api.warframestat.us/wfinfo/prices")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
            .map_err(Into::into)
    }

    pub async fn fetch_filtered_items(&self) -> crate::Result<FilteredItems> {
        self.client
            .get("https://api.warframestat.us/wfinfo/filtered_items")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog(names: &[&str]) -> Items {
        Items {
            items: names
                .iter()
                .map(|name| Item::new((*name).to_owned(), None, None, false, false))
                .collect(),
            min_len: 0,
            max_len: 0,
        }
    }

    #[test]
    fn prices_can_lead_the_equipment_feed_without_supplying_vault_or_ducat_data() {
        let filtered = serde_json::from_value(serde_json::json!({
            "errors": [],
            "relics": {"Lith": {}, "Neo": {}, "Meso": {}, "Axi": {}},
            "eqmt": {},
            "ignored_items": {"Forma Blueprint": {}, "Sagek Prime Barrel": {}}
        }))
        .unwrap();
        let prices = [
            ("Rauta Prime Set", 106.0),
            ("Rauta Prime Stock", 21.8),
            ("Rauta Prime Receiver", 33.9),
            ("Vitrica Prime Blade", 11.0),
            ("Kullervo Prime Systems Blueprint", 19.0),
            ("Sagek Prime Barrel", 5.0),
            ("Gotva Prime", 10.0),
        ]
        .map(|(name, custom_avg)| PriceItem {
            name: name.into(),
            custom_avg,
        });
        let items = Items::new(prices.into(), filtered);
        for (text, price) in [
            ("Rauta Prime Stock", 21.8),
            ("Rauta Prime Receiver |", 33.9),
            ("Vitrica Prime Blade |", 11.0),
            ("Kullervo Prithe Systems Blueprint", 19.0),
        ] {
            let item = items.find_item(text).unwrap();
            assert_eq!(item.platinum, Some(price));
            assert_eq!(item.ducats, None);
            assert_eq!(item.vaulted, None);
            assert_eq!(item.vaulted_label(), "?");
        }
        let ignored = items.find_item("Sagek Prime Barrel").unwrap();
        assert!(ignored.ignored);
        assert_eq!(ignored.platinum, None);
        assert!(items.find_item("Rauta Prime Set").is_none());
        assert!(items.find_item("Gotva Prime").is_none());
    }

    #[test]
    fn prices_alone_identify_rewards_with_unknown_ducats_and_vault_status() {
        let prices = [
            ("Caliban Prime Set", 60.0),
            ("Caliban Prime Chassis Blueprint", 2.2),
            ("Kompressa Prime Reciever", 6.0),
            ("Lex Prime Blueprint", 4.0),
            ("Gara Prime Blueprint", 3.0),
            ("Future Prime Systems Blueprint", 5.0),
        ]
        .map(|(name, custom_avg)| PriceItem {
            name: name.into(),
            custom_avg,
        });
        let items = Items::from_feeds(Some(prices.into()), None);
        for (text, price) in [
            ("Caliban Prime Chassis Blueprint", 2.2),
            ("Caliban Prime Chassis", 2.2),
            ("Kompressa Prime Receiver", 6.0),
            ("Lex Prime Blueprint", 4.0),
            ("Future Prime Systems Blueprint", 5.0),
            ("Future Prime Systems", 5.0),
        ] {
            let item = items.find_item(text).unwrap();
            assert_eq!(item.platinum, Some(price), "{text}");
            assert_eq!((item.ducats, item.vaulted), (None, None), "{text}");
            assert!(!item.ignored, "{text}");
        }
        let set = items
            .find_item("Caliban Prime Chassis")
            .unwrap()
            .set
            .unwrap();
        assert_eq!(set.platinum, Some(60.0));
        // Known parts without a price stay unknown instead of matching Gara's.
        let unpriced = items.find_item("Galariak Prime Blueprint").unwrap();
        assert_eq!(unpriced.name, "Galariak Prime Blueprint");
        assert_eq!((unpriced.platinum, unpriced.ducats), (None, None));
        for name in IGNORED_REWARDS {
            let item = items.find_item(name).unwrap();
            assert!(item.ignored, "{name}");
            assert_eq!((item.platinum, item.ducats), (None, None), "{name}");
        }
        let forma = items.find_item("2 X Forma Blueprint").unwrap();
        assert_eq!(forma.quantity, 2);
        assert!(forma.set.is_some());
    }

    #[test]
    fn filtered_items_alone_identify_rewards_with_unknown_platinum() {
        let filtered = serde_json::from_value(serde_json::json!({
            "errors": [],
            "relics": {"Lith": {}, "Neo": {}, "Meso": {}, "Axi": {}},
            "eqmt": {"Hydroid Prime": {"type":"Warframes", "vaulted":true,
                "parts":{"Hydroid Prime Chassis":{"ducats":15}}}},
            "ignored_items": {"Forma Blueprint": {}}
        }))
        .unwrap();
        let items = Items::from_feeds(None, Some(filtered));
        let chassis = items.find_item("Hydroid Prime Chassis Blueprint").unwrap();
        assert_eq!(chassis.platinum, None);
        assert_eq!((chassis.ducats, chassis.vaulted), (Some(15), Some(true)));
        assert_eq!(chassis.set.unwrap().platinum, None);
        assert!(items.find_item("Forma Blueprint").unwrap().ignored);
        // The feed's own list decides what is ignored whenever it is available.
        assert!(items.find_item("Riven Sliver").is_none());
    }

    #[test]
    fn keeps_set_values_separate_from_parts_and_resolves_blueprint_aliases() {
        let filtered = serde_json::from_value(serde_json::json!({
            "errors": [],
            "relics": {"Lith": {}, "Neo": {}, "Meso": {}, "Axi": {}},
            "eqmt": {"Hydroid Prime": {"type":"Warframes", "vaulted":true,
                "parts":{"Hydroid Prime Chassis":{"ducats":15}}}},
            "ignored_items": {"Forma Blueprint": {}}
        }))
        .unwrap();
        let prices = [
            ("Hydroid Prime Set", 59.7),
            ("Hydroid Prime Chassis Blueprint", 7.8),
            ("Rauta Prime Set", 106.0),
            ("Rauta Prime Stock", 21.8),
            ("Future Prime Set", 85.0),
            ("Future Prime Blade", 5.0),
            ("Future Prime Handle", 7.0),
        ]
        .map(|(name, custom_avg)| PriceItem {
            name: name.into(),
            custom_avg,
        });
        let items = Items::new(prices.into(), filtered);
        let chassis = items.find_item("Hydroid Prime Chassis Blueprint").unwrap();
        assert_eq!(chassis.platinum, Some(7.8));
        let hydroid = chassis.set.as_ref().unwrap();
        assert_eq!(hydroid.platinum, Some(59.7));
        assert_eq!(hydroid.parts.len(), 4);
        assert!(chassis.is_part(&hydroid.parts[1]));
        assert!(items.find_item("Hydroid Prime Set").is_none());
        assert!(items.find_item("Hydroid Prime Systems").is_none());
        let rauta = items.find_item("Rauta Prime Stock").unwrap().set.unwrap();
        assert_eq!(rauta.platinum, Some(106.0));
        assert_eq!(rauta.parts.len(), 4);
        let future = items.find_item("Future Prime Blade").unwrap().set.unwrap();
        assert_eq!(future.platinum, Some(85.0));
        assert_eq!(future.parts.len(), 2);
        assert!(future.parts.iter().all(|p| p.item.is_none()));
        let forma = items.find_item("Forma Blueprint").unwrap().set.unwrap();
        assert_eq!(forma.platinum, None);
    }

    #[test]
    fn merges_equipment_and_price_aliases_without_duplicate_or_prefix_matches() {
        let filtered = serde_json::from_value(serde_json::json!({
            "errors": [],
            "relics": {"Lith": {}, "Neo": {}, "Meso": {}, "Axi": {}},
            "eqmt": {"Test": {"type": "Warframes", "vaulted": true, "parts": {
                "Caliban Prime Chassis": {"ducats": 15},
                "Kompressa Prime Receiver": {"ducats": 45},
                "Lex Prime": {},
                "Lex Prime Blueprint": {"ducats": 25}
            }}},
            "ignored_items": {}
        }))
        .unwrap();
        let prices = [
            ("Caliban Prime Chassis Blueprint", 2.2),
            ("Kompressa Prime Reciever", 6.0),
            ("Lex Prime Blueprint", 4.0),
        ]
        .map(|(name, custom_avg)| PriceItem {
            name: name.into(),
            custom_avg,
        });
        let items = Items::new(prices.into(), filtered);
        let chassis = items.find_item("Calibad P Chassis Blueprint").unwrap();
        assert_eq!(chassis.name, "Caliban Prime Chassis");
        assert_eq!(chassis.platinum, Some(2.2));
        assert_eq!(chassis.ducats, Some(15));
        assert_eq!(chassis.vaulted, Some(true));
        let receiver = items.find_item("Kompressa Prime Receiver").unwrap();
        assert_eq!(receiver.platinum, Some(6.0));
        assert_eq!(receiver.ducats, Some(45));
        assert_eq!(items.find_item("Lex Prime").unwrap().platinum, None);
        assert_eq!(
            items.find_item("Lex Prime Blueprint").unwrap().platinum,
            Some(4.0)
        );
    }

    #[test]
    fn matches_counted_forma_blueprint_quantities() {
        let items = catalog(&["Forma Blueprint"]);
        for name in [
            "2 X Forma Blueprint",
            "2X Forma Blueprint",
            "2×Forma Blueprint",
            " 12 x Forma Blueprint",
            "| 2 X Forma Blueprint",
            "' 2 XForma Blueprint |",
        ] {
            let item = items.find_item(name).unwrap();
            assert_eq!(item.name, "Forma Blueprint");
            assert_eq!(item.quantity, if name.contains("12") { 12 } else { 2 });
        }
    }

    #[test]
    fn matches_regular_names_and_rejects_invalid_quantity_prefixes() {
        let items = catalog(&["Forma Blueprint"]);
        assert!(items.find_item("Forma Blueprint").is_some());
        for name in [
            "0 X Forma Blueprint",
            "00×Forma Blueprint",
            "two X Forma Blueprint",
            "2 bananas Forma Blueprint",
            "2 x",
        ] {
            assert!(
                items.find_item(name).is_none(),
                "unexpected match for {name}"
            );
        }
    }

    #[test]
    fn exact_names_are_found_behind_misread_artwork() {
        let items = catalog(&[
            "Burston Prime Receiver",
            "Kestrel Prime Blade",
            "Forma Blueprint",
        ]);
        for (text, name, quantity) in [
            // Read from real reward screens.
            (
                "r&‘u\"l!?‘f Y| Burston Prime Receiver *",
                "Burston Prime Receiver",
                1,
            ),
            ("SR T Kestrel Prime Blade", "Kestrel Prime Blade", 1),
            ("SR T | 2 X Forma Blueprint", "Forma Blueprint", 2),
        ] {
            let item = items.find_item(text).expect(text);
            assert_eq!((item.name.as_str(), item.quantity), (name, quantity));
        }
        for text in [
            "Dual Kestrel Prime Blade",
            "SR Dual Kestrel Prime Blade",
            "SR T Kestrel Prime Blada",
            "SR T Prime Blade",
            "SR T",
        ] {
            assert!(items.find_item(text).is_none(), "{text}");
        }
    }

    #[test]
    fn counted_generic_prime_names_remain_ambiguous() {
        let items = catalog(&["A Prime Systems", "B Prime Systems"]);
        assert!(items.find_item("2 x Prime Systems").is_none());
        let items = catalog(&["Braton Prime Barrel", "Braton Prime Carrel"]);
        assert!(items.find_item("2 x Braton Prime Darrel").is_none());
    }

    #[test]
    fn loads_arch_melee_parts_with_prices() {
        let filtered = load_from_str::<FilteredItems>(
            r#"{
                "errors": [],
                "relics": {"Lith": {}, "Neo": {}, "Meso": {}, "Axi": {}},
                "eqmt": {
                    "Test Arch-Melee": {
                        "type": "Arch-Melee",
                        "vaulted": false,
                        "parts": {"Test Arch-Melee Blade": {"ducats": 45}}
                    }
                },
                "ignored_items": {}
            }"#,
        )
        .expect("Arch-Melee equipment should load from the filtered items response");
        let items = Items::new(
            vec![PriceItem {
                name: "Test Arch-Melee Blade".to_owned(),
                custom_avg: 10.0,
            }],
            filtered,
        );

        let part = items
            .find_item("Test Arch-Melee Blade")
            .expect("Arch-Melee parts should be available for lookup");
        assert_eq!(part.platinum, Some(10.0));
        assert_eq!(part.ducats, Some(45));
        assert_eq!(part.vaulted, Some(false));
        assert!(!part.ignored);
    }
}
