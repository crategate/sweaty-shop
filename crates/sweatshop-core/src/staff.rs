//! Optional named staff, loaded from roster books on the bookshelf.
//!
//! The Shop compiles in no roster. A missing book or an empty book list means
//! contractors only. Profile ids are data; special execution roles are named by
//! `foreman`, `qa`, and `security` in profile files.
//! [shelf: sweaty-shop/manual/staff-and-routing]

use std::path::{Component, Path};

use anyhow::{Context, Result};
use serde::Deserialize;

pub const CAPABILITIES: &[&str] = &["read", "write", "shell", "web", "search", "bookshelf", "jev", "workorder", "dispatch"];

#[derive(Clone, Debug, Default)]
pub struct Staff {
    profiles: Vec<Profile>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Profile {
    pub id: String,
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
    pub guide: String,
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
    #[serde(default)]
    pub fired: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Card {
    pub one_line: String,
    pub done_means: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Style {
    #[serde(default)]
    pub strengths: Vec<String>,
    #[serde(default)]
    pub habits: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Layer {
    #[serde(default)]
    pub text: String,
}

fn relative(value: &str) -> bool {
    !value.is_empty()
        && Path::new(value).components().all(|part| matches!(part, Component::Normal(_)))
}

impl Staff {
    pub fn load(shelf: &Path, books: &[String]) -> Result<Staff> {
        let mut profiles = Vec::new();
        for book in books {
            if !relative(book) {
                anyhow::bail!("staff book {book:?} must be a relative bookshelf path");
            }
            let root = shelf.join(book);
            if !root.exists() {
                continue;
            }
            let mut entries = std::fs::read_dir(&root)
                .with_context(|| format!("reading staff book {}", root.display()))?
                .collect::<std::io::Result<Vec<_>>>()?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                let path = entry.path().join("profile.toml");
                if !path.is_file() {
                    continue;
                }
                let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
                let profile: Profile = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
                if profiles.iter().any(|known: &Profile| known.id == profile.id) {
                    anyhow::bail!("duplicate staff id {:?} in {}", profile.id, path.display());
                }
                profiles.push(profile);
            }
        }
        let staff = Staff { profiles };
        staff.validate(shelf)?;
        Ok(staff)
    }

    fn validate(&self, shelf: &Path) -> Result<()> {
        for profile in &self.profiles {
            if profile.id.is_empty() || !relative(&profile.id) {
                anyhow::bail!("staff id {:?} is not one safe path segment", profile.id);
            }
            if !profile.fired && (profile.name.is_empty() || profile.card.one_line.is_empty()) {
                anyhow::bail!("{} is not fired but has no name or no card", profile.id);
            }
            if let Some(bad) = profile.capabilities.iter().find(|cap| !CAPABILITIES.contains(&cap.as_str())) {
                anyhow::bail!("{} has a capability named {bad}, which does not exist", profile.id);
            }
            if !profile.guide.is_empty() {
                if !relative(&profile.guide) {
                    anyhow::bail!("{} names guide {:?} outside the bookshelf", profile.id, profile.guide);
                }
                let map = shelf.join(&profile.guide).join("README.md");
                if !map.is_file() {
                    anyhow::bail!("{} names a guide with no map at {}", profile.id, map.display());
                }
            }
        }
        for role in ["foreman", "qa", "security"] {
            let count = self.all().filter(|profile| profile.role == role).count();
            if count > 1 {
                anyhow::bail!("{count} active staff profiles have special role {role}; expected at most one");
            }
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|profile| profile.id == id && !profile.fired)
    }

    pub fn role(&self, role: &str) -> Option<&Profile> {
        self.profiles.iter().find(|profile| profile.role == role && !profile.fired)
    }

    pub fn foreman(&self) -> Option<&Profile> {
        self.role("foreman")
    }

    pub fn all(&self) -> impl Iterator<Item = &Profile> {
        self.profiles.iter().filter(|profile| !profile.fired)
    }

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
            guide: String::new(),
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
pub(crate) mod tests {
    use super::*;

    pub(crate) fn profile(id: &str, role: &str) -> String {
        format!(
            "id = {id:?}\nname = {:?}\nrole = {role:?}\ntitle = {:?}\ncapabilities = [\"read\", \"jev\"]\nrules = [\"Do the unit.\"]\n[card]\none_line = \"Test profile.\"\ndone_means = \"Its check passes.\"\n",
            id.to_uppercase(),
            role
        )
    }

    pub(crate) fn fixture() -> Staff {
        let profiles = [("chuma", "foreman"), ("grace", "developer"), ("peter", "qa"), ("vex", "security")]
            .into_iter()
            .map(|(id, role)| {
                let mut parsed: Profile = toml::from_str(&profile(id, role)).unwrap();
                parsed.name = id[0..1].to_uppercase() + &id[1..];
                parsed.title = match role {
                    "foreman" => "Shop Foreman",
                    "developer" => "Developer",
                    "qa" => "QA Lead",
                    _ => "Security Lead",
                }
                .into();
                parsed.guide = format!("staff/{id}");
                parsed.style.strengths = vec!["Careful work".into()];
                parsed.backstory.text = "Swahili test backstory".into();
                parsed.voice.text = "Short orders".into();
                parsed
            })
            .collect();
        Staff { profiles }
    }

    pub(crate) fn roster() -> (tempfile::TempDir, Staff) {
        let dir = tempfile::tempdir().unwrap();
        for (id, role) in [("planner", "foreman"), ("lead", "developer"), ("quality", "qa"), ("guard", "security")] {
            let folder = dir.path().join("test-staff").join(id);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("profile.toml"), profile(id, role)).unwrap();
        }
        let staff = Staff::load(dir.path(), &["test-staff".into()]).unwrap();
        (dir, staff)
    }

    #[test]
    fn an_empty_or_missing_roster_means_contractors_only() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Staff::load(dir.path(), &[]).unwrap().all().count(), 0);
        assert_eq!(Staff::load(dir.path(), &["absent".into()]).unwrap().all().count(), 0);
        let contractor = Staff::contractor(7);
        assert_eq!(contractor.name, "C-007");
        assert!(contractor.capabilities.contains(&"shell".to_string()));
    }

    #[test]
    fn roles_and_guides_come_from_bookshelf_data() {
        let (dir, mut staff) = roster();
        assert_eq!(staff.foreman().unwrap().id, "planner");
        assert_eq!(staff.role("qa").unwrap().id, "quality");
        assert_eq!(staff.role("security").unwrap().id, "guard");
        assert_eq!(staff.all().count(), 4);

        let guide = dir.path().join("staff/planner");
        std::fs::create_dir_all(&guide).unwrap();
        std::fs::write(guide.join("README.md"), "# Planner\n").unwrap();
        let path = dir.path().join("test-staff/planner/profile.toml");
        let text = std::fs::read_to_string(&path).unwrap().replace("role = \"foreman\"", "role = \"foreman\"\nguide = \"staff/planner\"");
        std::fs::write(path, text).unwrap();
        staff = Staff::load(dir.path(), &["test-staff".into()]).unwrap();
        assert_eq!(staff.foreman().unwrap().guide, "staff/planner");
    }

    #[test]
    fn malformed_duplicate_and_ambiguous_rosters_are_named() {
        let (dir, _) = roster();
        let other = dir.path().join("other/lead");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("profile.toml"), profile("lead", "developer")).unwrap();
        let error = Staff::load(dir.path(), &["test-staff".into(), "other".into()]).unwrap_err().to_string();
        assert!(error.contains("duplicate staff id"), "{error}");

        let error = Staff::load(dir.path(), &["../outside".into()]).unwrap_err().to_string();
        assert!(error.contains("relative bookshelf path"), "{error}");

        let path = dir.path().join("test-staff/lead/profile.toml");
        std::fs::write(&path, profile("second", "foreman")).unwrap();
        let error = Staff::load(dir.path(), &["test-staff".into()]).unwrap_err().to_string();
        assert!(error.contains("special role foreman"), "{error}");
        std::fs::write(&path, "not toml").unwrap();
        assert!(Staff::load(dir.path(), &["test-staff".into()]).is_err());
    }
}
