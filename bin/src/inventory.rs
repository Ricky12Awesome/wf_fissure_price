//! Read just the item stacks, equipment, foundry and UI theme from WFHelper's local
//! snapshot.
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use lib::theme::DefaultThemes;
use lib::wfinfo::{Item, RewardSet, SetPart};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Stack {
    item_type: String,
    item_count: usize,
}

#[derive(Deserialize)]
struct Gear {
    #[serde(rename = "ItemType")]
    item_type: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Snapshot {
    recipes: Vec<Stack>,
    misc_items: Vec<Stack>,
    #[serde(default)]
    pending_recipes: Vec<Gear>,
    suits: Option<Vec<Gear>>,
    long_guns: Option<Vec<Gear>>,
    pistols: Option<Vec<Gear>>,
    melee: Option<Vec<Gear>>,
    sentinels: Option<Vec<Gear>>,
    space_suits: Option<Vec<Gear>>,
    space_guns: Option<Vec<Gear>>,
    space_melee: Option<Vec<Gear>>,
    weapon_skins: Option<Vec<Gear>>,
    theme_style: Option<String>,
}

#[derive(Default)]
pub struct Inventory {
    /// The UI theme set in Warframe.
    pub theme: Option<DefaultThemes>,
    counts: HashMap<String, usize>,
    pending: HashSet<String>,
    sections: HashSet<&'static str>,
}

/// Lower bounds for stacks earned since WFHelper's last confirmed counts.
/// These are scoped to a mission and never persisted to the helper's files.
#[derive(Default)]
pub struct MissionInventory {
    minimum: HashMap<String, usize>,
}

pub struct Pickup {
    id: String,
    after: usize,
}

impl MissionInventory {
    pub fn load(&mut self) -> Option<Inventory> {
        let mut inventory = Inventory::load()?;
        self.reconcile(&mut inventory);
        Some(inventory)
    }

    fn reconcile(&mut self, inventory: &mut Inventory) {
        self.minimum.retain(|id, after| {
            let count = inventory.counts.entry(id.clone()).or_default();
            if *count >= *after {
                return false;
            }
            *count = *after;
            true
        });
    }

    pub fn record(&mut self, pickup: Pickup) {
        self.minimum.insert(pickup.id, pickup.after);
    }
}

#[derive(Debug, PartialEq)]
pub enum Status {
    Crafted,
    Foundry,
    Uncrafted,
}

impl Inventory {
    pub fn default_path() -> Option<PathBuf> {
        Some(dirs::config_dir()?.join("WFHelper/api-helper/inventory.json"))
    }

    pub fn load() -> Option<Self> {
        let data = fs::read(Self::default_path()?).ok()?;
        // A missing or partially written snapshot is unknown, never an empty inventory.
        Self::parse(&data).ok()
    }

    pub(crate) fn parse(data: &[u8]) -> serde_json::Result<Self> {
        let snapshot: Snapshot = serde_json::from_slice(data)?;
        let mut counts = HashMap::new();
        for row in snapshot.recipes.into_iter().chain(snapshot.misc_items) {
            *counts.entry(row.item_type).or_insert(0usize) += row.item_count;
        }
        let mut sections = HashSet::from(["MiscItems"]);
        for (section, gear) in [
            ("Suits", snapshot.suits),
            ("LongGuns", snapshot.long_guns),
            ("Pistols", snapshot.pistols),
            ("Melee", snapshot.melee),
            ("Sentinels", snapshot.sentinels),
            ("SpaceSuits", snapshot.space_suits),
            ("SpaceGuns", snapshot.space_guns),
            ("SpaceMelee", snapshot.space_melee),
            ("WeaponSkins", snapshot.weapon_skins),
        ] {
            if let Some(gear) = gear {
                sections.insert(section);
                for row in gear {
                    *counts.entry(row.item_type).or_default() += 1;
                }
            }
        }
        Ok(Self {
            theme: snapshot.theme_style.as_deref().and_then(theme),
            counts,
            sections,
            pending: snapshot
                .pending_recipes
                .into_iter()
                .map(|r| r.item_type)
                .collect(),
        })
    }

    /// Capture the baseline when the reward is offered, before any sync at selection.
    pub fn pickup(&self, item: &Item) -> Option<Pickup> {
        let part = item.set.as_ref()?.parts.iter().find(|p| item.is_part(p))?;
        Some(Pickup {
            id: part.item.clone()?,
            after: self.owned(part)?.checked_add(item.quantity)?,
        })
    }

    pub fn owned(&self, part: &SetPart) -> Option<usize> {
        Some(self.counts.get(part.item.as_ref()?).copied().unwrap_or(0))
    }

    pub fn built(&self, part: &SetPart) -> bool {
        part.built
            .as_ref()
            .is_some_and(|id| self.counts.get(id).is_some_and(|n| *n > 0))
    }

    pub fn completed(&self, set: &RewardSet) -> Option<usize> {
        if !self.sections.contains(set.section.as_deref()?) {
            return None;
        }
        Some(self.counts.get(set.product.as_ref()?).copied().unwrap_or(0))
    }

    pub fn status(&self, set: &RewardSet) -> Option<Status> {
        let completed = self.completed(set);
        if completed.is_some_and(|n| n > 0) {
            Some(Status::Crafted)
        } else if self.pending.contains(set.parts.first()?.item.as_ref()?) {
            Some(Status::Foundry)
        } else {
            completed.map(|_| Status::Uncrafted)
        }
    }
}

/// The UI theme set in Warframe, and when WFHelper saved this snapshot of it.
pub fn saved_theme(path: &Path) -> Option<(DefaultThemes, SystemTime)> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Snapshot {
        theme_style: String,
    }

    let mut file = File::open(path).ok()?;
    let saved = file.metadata().and_then(|file| file.modified()).ok()?;
    let mut data = Vec::new();
    file.read_to_end(&mut data).ok()?;
    let snapshot: Snapshot = serde_json::from_slice(&data).ok()?;
    Some((theme(&snapshot.theme_style)?, saved))
}

/// The theme with this internal name, such as
/// "/Lotus/Interface/Graphics/CustomUI/EquinoxStyle".
fn theme(style: &str) -> Option<DefaultThemes> {
    use DefaultThemes::*;

    Some(match style.rsplit('/').next()? {
        "BaruukStyle" => Baruuk,
        "ConqueraStyle" => Conquera,
        "ContrastStyle" => HighContrast,
        "CorpusStyle" => Corpus,
        "DeadlockStyle" => Deadlock,
        "EquinoxStyle" => Equinox,
        "FortunaStyle" => Fortuna,
        "GrineerStyle" => Grineer,
        "HelminthStyle" => Vitruvian,
        "LegacyStyle" => Legacy,
        "LotusStyle" => Lotus,
        "LunarNewYearStyle" => LunarRenewal,
        "NatahStyle" => DarkLotus,
        "NidusStyle" => Nidus,
        "OrokinStyle" => Orokin,
        "RetroStyle" => Pom2,
        "StalkerStyle" => Stalker,
        "TennoStyle" => Tenno,
        "ZephyrDeluxeStyle" => ZephyrHarrier,
        // Including DrippyStyle, whose colors aren't known.
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_theme_with_or_without_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inventory.json");
        assert_eq!(saved_theme(&path), None);
        let style = "/Lotus/Interface/Graphics/CustomUI/HelminthStyle";
        fs::write(&path, format!(r#"{{"Suits":[],"ThemeStyle":"{style}"}}"#)).unwrap();
        let (theme, saved) = saved_theme(&path).unwrap();
        assert_eq!(theme, DefaultThemes::Vitruvian);
        assert_eq!(saved, fs::metadata(&path).unwrap().modified().unwrap());

        for (style, theme) in [
            (
                r#","ThemeStyle":"/Lotus/CustomUI/NatahStyle""#,
                Some(DefaultThemes::DarkLotus),
            ),
            (r#","ThemeStyle":"/Lotus/CustomUI/DrippyStyle""#, None),
            ("", None),
        ] {
            let snapshot = format!(r#"{{"Recipes":[],"MiscItems":[]{style}}}"#);
            let inventory = Inventory::parse(snapshot.as_bytes()).unwrap();
            assert_eq!(inventory.theme, theme);
            fs::write(&path, snapshot).unwrap();
            assert_eq!(saved_theme(&path).map(|(theme, _)| theme), theme);
        }
    }

    #[test]
    fn every_theme_has_an_internal_name() {
        let names = [
            "Baruuk",
            "Conquera",
            "Contrast",
            "Corpus",
            "Deadlock",
            "Equinox",
            "Fortuna",
            "Grineer",
            "Helminth",
            "Legacy",
            "Lotus",
            "LunarNewYear",
            "Natah",
            "Nidus",
            "Orokin",
            "Retro",
            "Stalker",
            "Tenno",
            "ZephyrDeluxe",
        ];
        let themes: HashSet<_> = names
            .map(|name| theme(&format!("{name}Style")).unwrap())
            .into();
        assert_eq!(themes, HashSet::from(DefaultThemes::ALL));
    }

    #[test]
    fn repeated_picks_survive_partial_sync_then_release_the_stack() {
        let mut sets: HashMap<String, RewardSet> =
            serde_json::from_str(include_str!("../../assets/sets.json")).unwrap();
        let mut item = Item::new(
            "Hydroid Prime Chassis Blueprint".into(),
            None,
            None,
            false,
            None,
        );
        item.set = Some(sets.remove("Hydroid Prime").unwrap().into());
        let part = &item.set.as_ref().unwrap().parts[1];
        let id = part.item.clone().unwrap();
        let mut mission = MissionInventory::default();
        let snapshot = |count| {
            let mut inv = Inventory::default();
            inv.counts.insert(id.clone(), count);
            inv
        };
        let mut inv = snapshot(2);
        mission.record(inv.pickup(&item).unwrap());
        mission.reconcile(&mut inv);
        assert_eq!(inv.owned(part), Some(3));
        assert!(!inv.built(part));
        mission.record(inv.pickup(&item).unwrap());
        for (synced, expected) in [(2, 4), (3, 4), (4, 4), (1, 1)] {
            let mut next = snapshot(synced);
            mission.reconcile(&mut next);
            assert_eq!(next.owned(part), Some(expected));
        }
        assert!(mission.minimum.is_empty());
    }

    #[test]
    fn maps_blueprints_built_components_and_gear_independently() {
        let sets: HashMap<String, RewardSet> =
            serde_json::from_str(include_str!("../../assets/sets.json")).unwrap();
        let inventory = Inventory::parse(br#"{
            "Recipes": [
                {"ItemType":"/Lotus/Types/Recipes/WarframeRecipes/HydroidPrimeHelmetBlueprint","ItemCount":2},
                {"ItemType":"/Lotus/Types/Recipes/Components/FormaBlueprint","ItemCount":7}
            ],
            "MiscItems": [
                {"ItemType":"/Lotus/Types/Recipes/WarframeRecipes/HydroidPrimeChassisComponent","ItemCount":1},
                {"ItemType":"/Lotus/Types/Recipes/Weapons/WeaponParts/PrimePolearmBlade","ItemCount":1}
            ],
            "Suits":[{"ItemType":"/Lotus/Powersuits/Pacifist/BaruukPrime"}],
            "XPInfo":[{"ItemType":"/Lotus/Powersuits/Pirate/HydroidPrime"}],
            "PendingRecipes":[{"ItemType":"/Lotus/Types/Recipes/Weapons/RautaPrimeBlueprint"}],
            "Pistols":[{"ItemType":"/Lotus/Weapons/Tenno/Pistol/BroncoPrime"},
                       {"ItemType":"/Lotus/Weapons/Tenno/Pistol/BroncoPrime"}]
        }"#).unwrap();
        let hydroid = &sets["Hydroid Prime"];
        let chassis = &hydroid.parts[1];
        let neuro = &hydroid.parts[2];
        assert_eq!(inventory.owned(chassis), Some(0));
        assert!(inventory.built(chassis));
        assert_eq!(inventory.owned(neuro), Some(2));
        assert!(!inventory.built(neuro));
        assert_eq!(inventory.status(hydroid), Some(Status::Uncrafted));
        assert_eq!(
            inventory.status(&sets["Baruuk Prime"]),
            Some(Status::Crafted)
        );
        assert_eq!(
            inventory.status(&sets["Rauta Prime"]),
            Some(Status::Foundry)
        );
        assert_eq!(inventory.status(&sets["Braton Prime"]), None);
        let blades = &sets["Orthos Prime"].parts[1];
        assert_eq!((inventory.owned(blades), blades.required), (Some(1), 2));
        let sidearms = &sets["Akbronco Prime"].parts[2];
        assert_eq!((inventory.owned(sidearms), sidearms.required), (Some(2), 2));
        let forma = &sets["Forma"];
        assert_eq!(inventory.owned(&forma.parts[0]), Some(7));
        assert_eq!(inventory.status(forma), Some(Status::Uncrafted));
    }

    #[test]
    fn rejects_missing_or_incomplete_stacks() {
        for snapshot in [
            r#"{}"#,
            r#"{"MiscItems":[],"Recipes":[{}]}"#,
            r#"{"Recipes":["#,
        ] {
            assert!(Inventory::parse(snapshot.as_bytes()).is_err());
        }
    }
}
