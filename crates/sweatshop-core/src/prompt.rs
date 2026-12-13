//! Prompt assembly. Stable content first so provider prefix caching can hit,
//! volatile content last. Every section is metered.
//! [shelf: kev/working-rules/token-efficient-agent-context] [shelf: skills/prompt-caching]

use crate::staff::Profile;

pub const HOUSE_RULES: &str = include_str!("../../../config/house-rules.md");

/// Tokens per section. Whole rules are dropped before any sentence is cut.
pub const MAX_RULES_TOKENS: usize = 200;
pub const MAX_STYLE_TOKENS: usize = 120;
pub const MAX_BACKSTORY_TOKENS: usize = 100;
pub const MAX_VOICE_TOKENS: usize = 40;
pub const MAX_INDEX_TOKENS: usize = 1_500;
pub const MAX_SHELF_PIECES: usize = 3;
pub const MAX_SHELF_TOKENS: usize = 1_200;

/// Rough tokens. Good enough to meter, never used for billing.
pub fn tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    pub name: &'static str,
    pub tokens: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Prompt {
    /// The system message. Stable across the run.
    pub system: String,
    /// The task, the project index, and bookshelf hits. The first user message.
    pub context: String,
    pub sections: Vec<Section>,
}

impl Prompt {
    pub fn total_tokens(&self) -> usize {
        self.sections.iter().map(|s| s.tokens).sum()
    }
}

fn clip_chars(text: &str, max_tokens: usize) -> String {
    text.chars().take(max_tokens * 4).collect()
}

fn clip_items(items: &[String], max_tokens: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    let mut taken = 0;
    for item in items {
        let cost = tokens(item) + 1;
        if used + cost > max_tokens {
            break;
        }
        out.push_str("- ");
        out.push_str(item);
        out.push('\n');
        used += cost;
        taken += 1;
    }
    if taken < items.len() {
        out.push_str(&format!("[{} more not loaded, over the cap]\n", items.len() - taken));
    }
    out
}

/// Assemble a prompt for a profile at a persona weight.
///
/// `task` is the unit card or the boss's message. `index` is the project's
/// `AGENTS.md` when it has one. `shelf` is matched bookshelf pieces, best first.
pub fn assemble(profile: &Profile, persona_weight: f64, task: &str, index: Option<&str>, shelf: &[(String, String)]) -> Prompt {
    let weight = persona_weight.clamp(0.0, 1.0);
    let mut sections: Vec<(&'static str, String)> = Vec::new();

    sections.push(("house rules", HOUSE_RULES.to_string()));
    sections.push((
        "role card",
        format!(
            "You are {}, {} at Sweaty Shop. {}\nDone means: {}",
            profile.name, profile.title, profile.card.one_line, profile.card.done_means
        ),
    ));
    sections.push(("role rules", format!("Rules:\n{}", clip_items(&profile.rules, MAX_RULES_TOKENS))));
    // The guide is read on demand, never loaded. One line says where it is.
    if !profile.guide.is_empty() {
        sections.push(("guide", format!("Your guide is on the bookshelf at {}. shelf_open it before work that is new to you.", profile.guide)));
    }

    // The weight says which character layers load. A contractor has none.
    if weight > 0.0 && (!profile.style.strengths.is_empty() || !profile.style.habits.is_empty()) {
        let mut style = format!(
            "Persona influence for this unit, {} of 10. Role rules always win over character.\n",
            (weight * 10.0).round() as u32
        );
        if !profile.style.strengths.is_empty() {
            style.push_str(&format!("Strengths: {}.\n", profile.style.strengths.join(", ")));
        }
        if !profile.style.habits.is_empty() {
            style.push_str(&format!("Habits: {}.\n", profile.style.habits.join(", ")));
        }
        sections.push(("persona style", clip_chars(&style, MAX_STYLE_TOKENS)));
    }
    if weight > 0.5 && !profile.backstory.text.is_empty() {
        sections.push(("backstory", clip_chars(&profile.backstory.text, MAX_BACKSTORY_TOKENS)));
    }
    if weight >= 1.0 && !profile.voice.text.is_empty() {
        sections.push(("voice", clip_chars(&profile.voice.text, MAX_VOICE_TOKENS)));
    }

    let mut system = String::new();
    let mut metered = Vec::new();
    for (name, body) in &sections {
        if !system.is_empty() {
            system.push_str("\n\n");
        }
        system.push_str(body);
        metered.push(Section { name, tokens: tokens(body) });
    }

    // Volatile. The task, then the project index, then only the matched pieces.
    let mut context = task.to_string();
    metered.push(Section { name: "task", tokens: tokens(task) });
    if let Some(index) = index {
        let index = clip_chars(index, MAX_INDEX_TOKENS);
        context.push_str(&format!("\n\n## Project index\n\n{index}"));
        metered.push(Section { name: "project index", tokens: tokens(&index) });
    }
    if !shelf.is_empty() {
        let mut used = 0;
        let mut taken = 0;
        context.push_str("\n\n## From the Bookshelf, may be stale\n");
        for (path, piece) in shelf.iter().take(MAX_SHELF_PIECES) {
            let cost = tokens(piece) + tokens(path) + 4;
            if taken > 0 && used + cost > MAX_SHELF_TOKENS {
                break;
            }
            context.push_str(&format!("\n### {path}\n{piece}\n"));
            used += cost;
            taken += 1;
        }
        metered.push(Section { name: "bookshelf", tokens: used });
    }

    Prompt { system, context, sections: metered }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn staff() -> crate::staff::Staff {
        crate::staff::tests::fixture()
    }

    #[test]
    fn a_zero_weight_loads_the_role_and_no_character() {
        let chuma = staff().get("chuma").unwrap().clone();
        let p = assemble(&chuma, 0.0, "Write a plan.", None, &[]);
        assert!(p.system.contains("You are Chuma, Shop Foreman"));
        assert!(p.system.contains(HOUSE_RULES.trim()));
        assert!(!p.system.contains("Swahili"), "backstory stays out at zero");
        assert!(!p.system.contains("Strengths"));
        assert!(p.system.contains("Your guide is on the bookshelf at staff/chuma"), "the guide is named, never loaded");
        let names: Vec<&str> = p.sections.iter().map(|s| s.name).collect();
        assert_eq!(names, ["house rules", "role card", "role rules", "guide", "task"]);
    }

    #[test]
    fn the_weight_decides_the_layers() {
        let chuma = staff().get("chuma").unwrap().clone();
        let mid = assemble(&chuma, 0.6, "t", None, &[]);
        assert!(mid.system.contains("Strengths") && mid.system.contains("Swahili"));
        assert!(!mid.system.contains("Short orders"), "voice needs the full weight");
        assert!(mid.system.contains("Persona influence for this unit, 6 of 10"));
        let full = assemble(&chuma, 1.0, "t", None, &[]);
        assert!(full.system.contains("Short orders"));
        assert!(full.system.contains("10 of 10"));
        assert!(assemble(&chuma, 3.0, "t", None, &[]).system.contains("10 of 10"), "the weight is clamped");
    }

    #[test]
    fn no_member_of_staff_loses_a_rule_to_the_cap() {
        // A rule dropped at the cap is a rule the boss never sees go missing.
        for profile in staff().all() {
            let rules = assemble(profile, 0.0, "t", None, &[]).sections.into_iter().find(|s| s.name == "role rules").unwrap();
            assert!(rules.tokens < MAX_RULES_TOKENS - 8, "{} sits too close to the rules cap at {} tokens", profile.id, rules.tokens);
        }
    }

    #[test]
    fn sections_are_metered_and_capped() {
        let mut profile = crate::staff::Staff::contractor(1);
        profile.rules = (1..=100).map(|i| format!("Rule number {i} is a long one, stated in full so the cap has something to cut.")).collect();
        let p = assemble(&profile, 0.0, "t", None, &[]);
        let rules = p.sections.iter().find(|s| s.name == "role rules").unwrap();
        assert!(rules.tokens <= MAX_RULES_TOKENS + 2, "{}", rules.tokens);
        assert!(p.system.contains("more not loaded"));
        assert!(p.total_tokens() >= rules.tokens);
    }

    #[test]
    fn bookshelf_hits_are_capped_in_count_and_tokens() {
        let profile = crate::staff::Staff::contractor(1);
        let shelf: Vec<(String, String)> = (1..=6).map(|i| (format!("harness/piece{i}.md"), "word ".repeat(900))).collect();
        let p = assemble(&profile, 0.0, "t", None, &shelf);
        assert_eq!(p.context.matches("### harness/").count(), 1, "a second long piece would run past the token cap");
        let hit = p.sections.iter().find(|s| s.name == "bookshelf").unwrap();
        assert!(hit.tokens <= MAX_SHELF_TOKENS);

        let small: Vec<(String, String)> = (1..=6).map(|i| (format!("harness/piece{i}.md"), "short".to_string())).collect();
        let p = assemble(&profile, 0.0, "t", None, &small);
        assert_eq!(p.context.matches("### harness/").count(), MAX_SHELF_PIECES, "small pieces stop at the count cap");
    }

    #[test]
    fn a_contractor_carries_no_persona_at_any_weight() {
        let profile = crate::staff::Staff::contractor(1);
        let p = assemble(&profile, 1.0, "t", None, &[]);
        assert!(!p.system.contains("Persona influence"), "a nameless contractor has no character to load");
        assert!(!p.sections.iter().any(|s| s.name == "guide"), "a contractor has no guide to name");
    }

    #[test]
    fn the_project_index_is_metered() {
        let profile = crate::staff::Staff::contractor(1);
        let p = assemble(&profile, 0.0, "t", Some(&"rule\n".repeat(5_000)), &[]);
        let index = p.sections.iter().find(|s| s.name == "project index").unwrap();
        assert!(index.tokens <= MAX_INDEX_TOKENS);
    }
}
