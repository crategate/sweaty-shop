//! Staff profiles. Data files, embedded as defaults, replaced per id by a file
//! in `~/.config/sweatshop/staff/`. Firing is a file that says so.
//!
//! No profile owns a model or an effort. The router picks per unit.
//! [shelf: sweaty-shop/decisions/sweaty-shop-design-principles]

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::config::Paths;

/// Everything a capability can hand a profile.
pub const CAPABILITIES: &[&str] = &["read", "write", "shell", "web", "search", "bookshelf", "jev", "workorder", "dispatch"];

macro_rules! defaults {
    ($($id:literal),* $(,)?) => { vec![ $(include_str!(concat!("../../../staff/", $id, ".toml"))),* ] };
}

pub struct Staff {
    profiles: Vec<Profile>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Profile {
    pub id: String,
    /// Everything but the id may be left out. A file that says `fired = true`
    /// needs nothing else.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub equity: String,
    #[serde(default)]
    pub tagline: String,
    #[serde(default)]
    pub covers: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub rules: Vec<String>,
    #[serde(default)]
    pub card: Card,
    #[serde(default)]
    pub style: Style,
    #[serde(default)]
    pub backstory: Layer,
    #[serde(default)]
    pub voice: Layer,
    /// Set in a user file to take this profile out of the Shop.
    #[serde(default)]
    pub fired: bool,
}

/// Always loaded.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Card {
    pub one_line: String,
    pub done_means: String,
}

/// Loads when the persona weight is above 0.0.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Style {
    #[serde(default)]
    pub strengths: Vec<String>,
    #[serde(default)]
    pub habits: Vec<String>,
}

/// Backstory loads above 0.5. Voice loads at 1.0.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Layer {
    #[serde(default)]
    pub text: String,
}

impl Staff {
    pub fn load(paths: &Paths) -> Result<Staff> {
        let mut profiles: Vec<Profile> = Vec::new();
        for src in defaults!("dot", "frankie", "grace", "iris", "jiwoo", "kim", "michael", "peter", "vex", "zelda") {
            let id: toml::Value = toml::from_str(src)?;
            let id = id["id"].as_str().context("a staff file has no id")?.to_string();
            let profile = match Self::user_file(paths, &id) {
                Some(text) => toml::from_str(&text).with_context(|| format!("staff/{id}.toml in the config dir"))?,
                None => toml::from_str(src).with_context(|| format!("staff/{id}.toml"))?,
            };
            profiles.push(profile);
        }
        // A profile the boss added that is not one of the ten.
        if let Ok(entries) = std::fs::read_dir(paths.config_dir.join("staff")) {
            for entry in entries.flatten() {
                let Ok(text) = std::fs::read_to_string(entry.path()) else { continue };
                let Ok(profile) = toml::from_str::<Profile>(&text) else { continue };
                if !profiles.iter().any(|p| p.id == profile.id) {
                    profiles.push(profile);
                }
            }
        }
        for profile in &profiles {
            if !profile.fired && (profile.name.is_empty() || profile.card.one_line.is_empty()) {
                anyhow::bail!("{} is not fired but has no name or no card", profile.id);
            }
            if let Some(bad) = profile.capabilities.iter().find(|c| !CAPABILITIES.contains(&c.as_str())) {
                anyhow::bail!("{} has a capability named {bad}, which does not exist", profile.id);
            }
        }
        Ok(Staff { profiles })
    }

    fn user_file(paths: &Paths, id: &str) -> Option<String> {
        std::fs::read_to_string(paths.config_dir.join("staff").join(format!("{id}.toml"))).ok()
    }

    /// A profile by id. None when fired or unknown.
    pub fn get(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == id && !p.fired)
    }

    pub fn all(&self) -> impl Iterator<Item = &Profile> {
        self.profiles.iter().filter(|p| !p.fired)
    }

    /// A nameless contractor. Fresh per unit, no persona, paid by the unit.
    pub fn contractor(number: u32) -> Profile {
        Profile {
            id: format!("c-{number:03}"),
            name: format!("C-{number:03}"),
            role: "contractor".into(),
            title: "Contractor".into(),
            equity: "None. Paid by the unit.".into(),
            tagline: "Does the unit. Passes the check. Stops.".into(),
            covers: vec![],
            capabilities: vec!["read".into(), "write".into(), "search".into(), "shell".into(), "bookshelf".into(), "web".into(), "jev".into()],
            rules: vec![
                "Do the unit. Nothing outside its file scope.".into(),
                "Done means the unit's check passed. Run it, never assume it.".into(),
                "Never change a test to make it pass.".into(),
                "A gate that asks and gets no answer is a stop. Report it and move on.".into(),
                "No commits unless the unit says so.".into(),
            ],
            card: Card {
                one_line: "Contractor. Does the unit, passes the check, stops.".into(),
                done_means: "The unit's check command exits 0.".into(),
            },
            style: Style::default(),
            backstory: Layer::default(),
            voice: Layer::default(),
            fired: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A config dir with nothing in it, so the boss's own files never color a test.
    fn clean_paths() -> Paths {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().to_path_buf(), ..Paths::detect() };
        std::mem::forget(dir);
        paths
    }

    fn staff() -> Staff {
        Staff::load(&clean_paths()).unwrap()
    }

    #[test]
    fn the_ten_parse_and_are_unique() {
        let staff = staff();
        let ids: Vec<&str> = staff.all().map(|p| p.id.as_str()).collect();
        assert_eq!(ids.len(), 10, "{ids:?}");
        assert_eq!(ids.iter().filter(|id| **id == "kim").count(), 1);
        for p in staff.all() {
            assert!(!p.card.one_line.is_empty() && !p.card.done_means.is_empty(), "{} has no card", p.id);
            assert!(!p.rules.is_empty(), "{} has no rules", p.id);
            assert!(!p.capabilities.is_empty(), "{} can do nothing", p.id);
            assert!(p.equity.contains('%'), "{} has no equity line", p.id);
        }
    }

    #[test]
    fn no_profile_owns_a_model_or_an_effort() {
        for src in defaults!("dot", "frankie", "grace", "iris", "jiwoo", "kim", "michael", "peter", "vex", "zelda") {
            let value: toml::Value = toml::from_str(src).unwrap();
            for key in ["model", "effort", "default_model", "default_effort"] {
                assert!(value.get(key).is_none(), "{} names {key}", value["id"]);
            }
            let text = src.to_lowercase();
            for model in ["glm-", "kimi-k", "qwen"] {
                assert!(!text.contains(model), "{} pins {}", value["id"], model);
            }
        }
    }

    #[test]
    fn a_contractor_is_nameless_and_can_work() {
        let c = Staff::contractor(7);
        assert_eq!(c.name, "C-007");
        assert!(c.style.strengths.is_empty() && c.backstory.text.is_empty() && c.voice.text.is_empty());
        assert!(c.capabilities.contains(&"shell".to_string()));
    }

    #[test]
    fn a_user_file_replaces_and_fires() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("staff")).unwrap();
        std::fs::write(dir.path().join("staff/kim.toml"), "id = \"kim\"\nfired = true\n").unwrap();
        std::fs::write(dir.path().join("staff/newbie.toml"), "id = \"newbie\"\nname = \"New\"\nrole = \"developer\"\ntitle = \"Dev\"\nequity = \"0.1%\"\ntagline = \"New\"\ncapabilities = [\"read\"]\n[card]\none_line = \"New here.\"\ndone_means = \"It passes.\"\n").unwrap();
        let paths = Paths { config_dir: dir.path().to_path_buf(), ..Paths::detect() };
        let staff = Staff::load(&paths).unwrap();
        assert!(staff.get("kim").is_none(), "a fired profile is gone");
        assert!(staff.get("newbie").is_some(), "a new profile joins");
        assert_eq!(staff.all().count(), 10);
    }
}
