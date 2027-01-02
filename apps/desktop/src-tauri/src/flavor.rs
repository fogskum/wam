use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GameFlavor {
    Retail,
    ClassicEra,
    ClassicProgression,
    ClassicTbc,
    ClassicWrath,
    ClassicCataclysm,
    ClassicMists,
    Forever,
    Ptr,
    Beta,
}

impl GameFlavor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Retail => "retail",
            Self::ClassicEra => "classic-era",
            Self::ClassicProgression => "classic-progression",
            Self::ClassicTbc => "classic-tbc",
            Self::ClassicWrath => "classic-wrath",
            Self::ClassicCataclysm => "classic-cataclysm",
            Self::ClassicMists => "classic-mists",
            Self::Forever => "forever",
            Self::Ptr => "ptr",
            Self::Beta => "beta",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Retail, Self::ClassicEra, Self::ClassicProgression, Self::ClassicTbc, Self::ClassicWrath, Self::ClassicCataclysm, Self::ClassicMists, Self::Forever, Self::Ptr, Self::Beta]
            .into_iter().find(|flavor| flavor.as_str() == value)
    }

    pub fn detect(path: &Path) -> Self {
        for component in path.components().rev() {
            match component.as_os_str().to_string_lossy().to_ascii_lowercase().as_str() {
                "_retail_" => return Self::Retail,
                "_classic_era_" => return Self::ClassicEra,
                "_classic_" => return Self::ClassicProgression,
                "_classic_tbc_" => return Self::ClassicTbc,
                "_classic_wrath_" => return Self::ClassicWrath,
                "_classic_cata_" => return Self::ClassicCataclysm,
                "_classic_mists_" => return Self::ClassicMists,
                "_forever_" | "_camelot_" => return Self::Forever,
                "_ptr_" | "_xptr_" | "_classic_ptr_" | "_classic_era_ptr_" => return Self::Ptr,
                "_beta_" | "_classic_beta_" => return Self::Beta,
                _ => {}
            }
        }
        Self::Retail
    }
}

fn numeric_flavor(major: u32, minor: u32) -> Option<GameFlavor> {
    match (major, minor) {
        (1, 60..) => Some(GameFlavor::Forever),
        (1, _) => Some(GameFlavor::ClassicEra),
        (2, _) => Some(GameFlavor::ClassicTbc),
        (3, _) => Some(GameFlavor::ClassicWrath),
        (4, _) => Some(GameFlavor::ClassicCataclysm),
        (5, _) => Some(GameFlavor::ClassicMists),
        (10.., _) => Some(GameFlavor::Retail),
        _ => None,
    }
}

const PROGRESSION: [GameFlavor; 5] = [
    GameFlavor::ClassicProgression, GameFlavor::ClassicTbc, GameFlavor::ClassicWrath,
    GameFlavor::ClassicCataclysm, GameFlavor::ClassicMists,
];

fn include_progression(mut flavors: BTreeSet<GameFlavor>) -> Vec<GameFlavor> {
    if PROGRESSION[1..].iter().any(|flavor| flavors.contains(flavor)) {
        flavors.insert(GameFlavor::ClassicProgression);
    }
    flavors.into_iter().collect()
}

// Release and asset labels use common WoW packaging flavor names.
pub fn named_flavors(label: &str) -> Vec<GameFlavor> {
    use GameFlavor::*;
    let lower = label.to_ascii_lowercase();
    let words: Vec<_> = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let has = |names: &[&str]| names.iter().any(|name| words.contains(name));
    let mut flavors = BTreeSet::new();
    if has(&["ptr"]) { flavors.insert(Ptr); }
    if has(&["beta"]) { flavors.insert(Beta); }
    if has(&["retail", "standard", "mainline"]) { flavors.insert(Retail); }
    if has(&["forever", "camelot", "mainline"]) { flavors.insert(Forever); }
    let era = has(&["vanilla", "era", "hardcore", "sod"]);
    if era { flavors.insert(ClassicEra); }
    if has(&["tbc", "bcc", "crusade"]) { flavors.insert(ClassicTbc); }
    if has(&["wrath", "wotlk"]) { flavors.insert(ClassicWrath); }
    if has(&["cata", "cataclysm"]) { flavors.insert(ClassicCataclysm); }
    if has(&["mists", "mop"]) { flavors.insert(ClassicMists); }
    let specific_progression = PROGRESSION[1..].iter().any(|flavor| flavors.contains(flavor));
    if has(&["progression", "anniversary"]) && !specific_progression {
        flavors.extend(PROGRESSION);
    }
    if has(&["classic"]) && !era && !specific_progression && !has(&["progression", "anniversary"]) {
        flavors.insert(ClassicEra);
        flavors.extend(PROGRESSION);
    }
    include_progression(flavors)
}

pub fn reported_flavors(versions: &[String]) -> Vec<GameFlavor> {
    let numeric: BTreeSet<_> = versions.iter().filter_map(|version| {
        let (major, rest) = version.trim().split_once('.')?;
        let minor = rest.split('.').next()?;
        numeric_flavor(major.parse().ok()?, minor.parse().ok()?)
    }).collect();
    let named: BTreeSet<_> = versions.iter().flat_map(|version| named_flavors(version)).collect();
    if named.contains(&GameFlavor::Ptr) || named.contains(&GameFlavor::Beta) {
        return named.into_iter().collect();
    }
    if numeric.is_empty() { named.into_iter().collect() } else { include_progression(numeric) }
}

pub fn interface_flavors(interface: &str) -> Vec<GameFlavor> {
    include_progression(interface.split(',').filter_map(|value| {
        let number: u32 = value.trim().parse().ok()?;
        numeric_flavor(number / 10000, number / 100 % 100)
    }).collect())
}

pub fn modules_for_flavor(
    modules: &[crate::domain::TocModule],
    flavor: GameFlavor,
) -> Vec<&crate::domain::TocModule> {
    // Test clients may use the live client's TOC before new interface values are published.
    if matches!(flavor, GameFlavor::Ptr | GameFlavor::Beta) {
        return modules.iter().collect();
    }
    let mut matching = Vec::new();
    let mut unknown = Vec::new();
    for module in modules {
        let interface = module.interface_name.as_deref().map(interface_flavors).unwrap_or_default();
        let name = module.relative_path.to_ascii_lowercase();
        let stem = name.strip_suffix(".toc").unwrap_or(&name);
        let suffix = stem.rsplit_once('_').map(|(_, suffix)| suffix).unwrap_or_default();
        let named = named_flavors(suffix);
        let flavors = if interface.is_empty() { named } else { interface };
        if flavors.contains(&flavor) {
            matching.push(module);
        } else if flavors.is_empty() {
            unknown.push(module);
        }
    }
    if matching.is_empty() { unknown } else { matching }
}

// Empty metadata leaves compatibility unknown. Explicit exclusions are never selected.
pub fn permits(flavors: &[GameFlavor], target: GameFlavor) -> bool {
    flavors.is_empty() || flavors.contains(&target)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_classic_expansions_and_multiple_interfaces() {
        assert_eq!(GameFlavor::detect(Path::new("/wow/_classic_era_/Interface/AddOns")), GameFlavor::ClassicEra);
        let flavors = reported_flavors(&["Classic".into(), "5.5.4".into()]);
        assert!(flavors.contains(&GameFlavor::ClassicMists));
        assert!(!flavors.contains(&GameFlavor::ClassicEra));
        assert!(!flavors.contains(&GameFlavor::ClassicTbc));
        assert_eq!(interface_flavors("120107, 11509, 16001"), vec![GameFlavor::Retail, GameFlavor::ClassicEra, GameFlavor::Forever]);
        assert!(named_flavors("Example-Classic.zip").contains(&GameFlavor::ClassicTbc));
        assert!(named_flavors("Example-mists.zip").contains(&GameFlavor::ClassicMists));
        assert!(!named_flavors("Example-mists.zip").contains(&GameFlavor::ClassicTbc));
    }
}
