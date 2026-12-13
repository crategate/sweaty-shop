//! The router. A pure function. It picks the model and the effort for one unit
//! from the kind, the size, the priors, the results ledger, and what is left of
//! each provider's window. No profile owns a model.
//! [shelf: sweaty-shop/manual/router]

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::catalog::{Billing, Catalog};
use crate::config::load_toml;
use crate::event::{Charge, Usage};
use crate::workorder::Size;

pub const DEFAULT_ROUTER: &str = include_str!("../../../config/router.toml");

#[derive(Clone, Debug, Deserialize)]
pub struct Rules {
    /// The predicted pass for a model and kind with no prior and no history.
    pub default_pass: f64,
    /// Results before history outranks a prior.
    pub min_samples: usize,
    /// Take a pay as you go model whenever one clears the floor, before any
    /// subscription model. Off by default. Money is the last resort.
    #[serde(default)]
    pub money_first: bool,
    /// A provider past this share of a window is skipped.
    pub headroom: f64,
    #[serde(default)]
    pub kinds: HashMap<String, Kind>,
    #[serde(default)]
    pub sizes: HashMap<String, Tokens>,
    /// How an effort setting moves the predicted pass.
    #[serde(default)]
    pub effort_pass: HashMap<String, f64>,
    #[serde(default)]
    pub models: Vec<Prior>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Kind {
    /// The lowest predicted pass that may take the work.
    pub floor: f64,
    pub size: String,
    #[serde(default)]
    pub persona: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
}

/// A model's priors, from vendor docs. History outranks them.
#[derive(Clone, Debug, Deserialize)]
pub struct Prior {
    pub id: String,
    pub default_effort: String,
    #[serde(default)]
    pub pass: HashMap<String, f64>,
}

impl Rules {
    pub fn load(paths: &crate::config::Paths) -> anyhow::Result<Rules> {
        Ok(load_toml(DEFAULT_ROUTER, &paths.config_dir.join("router.toml"))?)
    }

    pub fn kind(&self, name: &str) -> Option<&Kind> {
        self.kinds.get(name)
    }

    /// The kinds the router knows.
    pub fn known(&self) -> Vec<String> {
        let mut known: Vec<String> = self.kinds.keys().cloned().collect();
        known.sort();
        known
    }

    pub fn prior(&self, model: &str) -> Option<&Prior> {
        self.models.iter().find(|p| p.id == model)
    }

    /// Tokens for a size class.
    pub fn tokens(&self, size: &str) -> Usage {
        let t = self.sizes.get(size).copied().unwrap_or(Tokens { input: 25_000, cached: 5_000, output: 1_500 });
        Usage { input: t.input, cached: t.cached, output: t.output, estimated: true }
    }
}

/// One finished unit. Ji-woo's report and the router both read these.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub ts: String,
    pub shift: String,
    pub unit: String,
    pub kind: String,
    pub model: String,
    pub effort: String,
    pub usage: Usage,
    pub charge: Charge,
    pub persona: f64,
    #[serde(default)]
    pub check_kind: String,
    #[serde(default = "first_attempt")]
    pub attempt: u32,
    /// The check passed on the first attempt.
    pub passed: bool,
}

fn first_attempt() -> u32 {
    1
}

/// Predicted pass for a model on a kind. None until the ledger has enough.
pub fn pass_rate(results: &[Outcome], model: &str, kind: &str, min_samples: usize) -> Option<f64> {
    let mine: Vec<&Outcome> = results.iter().filter(|r| r.model == model && r.kind == kind).collect();
    (mine.len() >= min_samples && !mine.is_empty()).then(|| mine.iter().map(|r| if r.passed { 1.0 } else { 0.0 }).sum::<f64>() / mine.len() as f64)
}

/// What a kind really costs in tokens. None until the ledger has enough.
pub fn average(results: &[Outcome], kind: &str, min_samples: usize) -> Option<Usage> {
    let mine: Vec<&Outcome> = results.iter().filter(|r| r.kind == kind).collect();
    (mine.len() >= min_samples && !mine.is_empty()).then(|| mine.iter().fold(Usage::default(), |sum, r| {
        Usage { input: sum.input + r.usage.input / mine.len() as u64, cached: sum.cached + r.usage.cached / mine.len() as u64, output: sum.output + r.usage.output / mine.len() as u64, estimated: true }
    }))
}

/// What the router needs to know about now.
pub struct Ask<'a> {
    pub kind: &'a str,
    pub size: Size,
    pub at: DateTime<Utc>,
    /// Credits and dollars each provider spent inside its rolling window.
    pub spent: &'a HashMap<String, Charge>,
    /// Providers that cannot take work right now. No key, no balance, or not running.
    pub blocked: &'a [String],
    /// A model the boss named. It wins whenever it can run.
    pub named: Option<&'a str>,
}

/// Why a pick needs a second look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Flag {
    /// Nothing cleared the floor. This is the best there was.
    UnderFloor,
    /// Subscription models were all out. This one spends real money.
    Money,
    /// Every provider is near its window or blocked.
    NoHeadroom,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    pub model: String,
    pub effort: String,
    /// The predicted pass for the model on the kind, after the effort.
    pub pass: f64,
    pub usage: Usage,
    pub charge: Charge,
    /// Why the pick needs a second look. Empty when it was plain.
    pub flags: Vec<Flag>,
}

/// Everything that could run the unit, with what it would cost.
struct Candidate {
    model: usize,
    effort: usize,
    provider: String,
    money: bool,
    pick: Pick,
}

/// Pick the model and the effort for one unit. None when the kind is unknown
/// or no model is configured.
pub fn route(rules: &Rules, catalog: &Catalog, results: &[Outcome], ask: &Ask) -> Option<Pick> {
    let kind = rules.kind(ask.kind)?;
    // What the kind really cost, once there is history. Until then the unit's size class.
    let size = match ask.size {
        Size::S => "S",
        Size::M => "M",
        Size::L => "L",
    };
    let tokens = average(results, ask.kind, rules.min_samples).unwrap_or_else(|| rules.tokens(size));
    let effort_of = |effort: &str| rules.effort_pass.get(effort).copied().unwrap_or(1.0);

    let mut all: Vec<Candidate> = Vec::new();
    for (model_at, model) in catalog.models.iter().enumerate() {
        let pass = pass_rate(results, &model.id, ask.kind, rules.min_samples)
            .or_else(|| rules.prior(&model.id).and_then(|p| p.pass.get(ask.kind).copied()))
            .unwrap_or(rules.default_pass);
        for (effort_at, effort) in model.efforts.iter().enumerate() {
            let factor = catalog.effort_output_factor(effort) * model.output_factor;
            // An effort and the model's own thinking scale the output. Effort scales the chance of passing.
            let usage = Usage { input: tokens.input, cached: tokens.cached.min(tokens.input), output: (tokens.output as f64 * factor) as u64, estimated: true };
            all.push(Candidate {
                model: model_at,
                effort: effort_at,
                provider: model.provider.clone(),
                money: catalog.provider_of(model).is_some_and(|p| p.billing == Billing::Usd),
                pick: Pick {
                    model: model.id.clone(),
                    effort: effort.clone(),
                    pass: (pass * effort_of(effort)).min(0.99),
                    usage,
                    charge: catalog.charge(&model.id, &usage, ask.at),
                    flags: Vec::new(),
                },
            });
        }
    }
    if all.is_empty() {
        return None;
    }
    let blocked = |c: &Candidate| ask.blocked.iter().any(|p| *p == c.provider);

    // The boss named a model. It wins while it can run.
    if let Some(named) = ask.named {
        let effort = rules.prior(named).map(|p| p.default_effort.clone()).unwrap_or_default();
        let found = all.iter().find(|c| c.pick.model == named && c.pick.effort == effort && !blocked(c)).or_else(|| all.iter().find(|c| c.pick.model == named && !blocked(c)));
        if let Some(found) = found {
            return Some(found.pick.clone());
        }
    }

    // The roomy ones are under the headroom share of both their windows.
    let roomy = |c: &Candidate| {
        catalog.provider_of(&catalog.models[c.model]).is_none_or(|provider| {
            catalog.quota(provider).is_none_or(|quota| {
                let spent = ask.spent.get(&provider.id).copied().unwrap_or_default();
                spent.credits < quota.five_hour * rules.headroom && spent.credits < quota.weekly * rules.headroom
            })
        })
    };
    let clears = |c: &Candidate| c.pick.pass >= kind.floor;
    let live: Vec<&Candidate> = all.iter().filter(|c| !blocked(c)).collect();

    // In order of preference. A provider with room, then one near its window,
    // then one that is blocked and flagged.
    let pools: [(Vec<&Candidate>, Vec<Flag>); 3] = [
        (live.iter().copied().filter(|c| roomy(c) && clears(c)).collect(), Vec::new()),
        (live.iter().copied().filter(|c| !roomy(c) && clears(c)).collect(), vec![Flag::NoHeadroom]),
        (all.iter().filter(|c| clears(c)).collect(), vec![Flag::NoHeadroom]),
    ];
    for (pool, flags) in pools {
        if let Some(pick) = cheapest(pool, flags, rules.money_first) {
            return Some(pick);
        }
    }

    // Nothing clears the floor anywhere. The highest predicted pass goes, and says so.
    let roomy_pool: Vec<&Candidate> = live.iter().copied().filter(|c| roomy(c)).collect();
    let (pool, tight) = if roomy_pool.is_empty() { (if live.is_empty() { all.iter().collect() } else { live }, true) } else { (roomy_pool, false) };
    let mut flags = vec![Flag::UnderFloor];
    if tight {
        flags.push(Flag::NoHeadroom);
    }
    best_pass(pool).map(|c| Pick { flags, ..c.pick.clone() })
}

/// Route one run with the windows as they stand now.
pub fn pick(shop: &crate::ctx::AppCtx, kind: &str, size: Size, blocked: &[String], named: Option<&str>) -> Option<Pick> {
    let at = Utc::now();
    let spent = shop.ledger.window(at - chrono::Duration::hours(5));
    route(&shop.router, &shop.catalog, &shop.results.all(), &Ask { kind, size, at, spent: &spent, blocked, named })
}

/// Providers that cannot take work right now. No key, nothing left to spend,
/// or a local server that is not up.
pub async fn blocked(shop: &crate::ctx::AppCtx) -> Vec<String> {
    let mut blocked = Vec::new();
    for provider in &shop.catalog.providers {
        let out = if !provider.api_key_env.is_empty() && shop.key_for(provider).is_none() {
            true
        } else if provider.balance_url.is_some() {
            match shop.catalog.balance(&shop.http, provider, shop.key_for(provider).as_ref()).await {
                Ok(Some(balance)) => balance <= 0.0,
                _ => false,
            }
        } else if let Some(addr) = local_addr(&provider.base_url) {
            !tokio::time::timeout(std::time::Duration::from_millis(600), tokio::net::TcpStream::connect(&addr)).await.is_ok_and(|opened| opened.is_ok())
        } else {
            false
        };
        if out {
            blocked.push(provider.id.clone());
        }
    }
    blocked
}

/// The host and port of a base URL on this machine. None for any other.
fn local_addr(base_url: &str) -> Option<(String, u16)> {
    let rest = base_url.trim_start_matches("http://").trim_start_matches("https://");
    let authority = rest.split('/').next()?.split('?').next()?;
    let (host, port) = authority.rsplit_once(':').map(|(h, p)| (h, p.parse().ok())).filter(|(_, p)| p.is_some()).unwrap_or((authority, if base_url.starts_with("https://") { Some(443) } else { Some(80) }));
    let host = host.trim_start_matches('[').trim_end_matches(']').to_string();
    (host == "127.0.0.1" || host == "localhost" || host == "::1").then_some((host, port?))
}

/// The lowest cost in a pool. Ties go to the lower effort, then the catalog's order.
fn cheapest(pool: Vec<&Candidate>, mut flags: Vec<Flag>, money_first: bool) -> Option<Pick> {
    // Subscription models come first. Money is picked only when it is all that
    // clears, or when the boss turned money first on. Either way it is flagged.
    let paid: Vec<&Candidate> = pool.iter().copied().filter(|c| !c.money).collect();
    let cash: Vec<&Candidate> = pool.iter().copied().filter(|c| c.money).collect();
    let free = |c: &Candidate| c.pick.charge.credits == 0.0 && c.pick.charge.usd == 0.0;
    // With money first on, a free model still comes before one that costs dollars.
    let chosen = if money_first && paid.iter().copied().any(free) {
        paid.into_iter().filter(|c| free(c)).collect::<Vec<_>>()
    } else if money_first && !cash.is_empty() {
        flags.push(Flag::Money);
        cash
    } else if paid.is_empty() {
        if pool.is_empty() {
            return None;
        }
        flags.push(Flag::Money);
        pool
    } else {
        paid
    };
    chosen.into_iter().min_by(|a, b| {
        let cost = |c: &Candidate| if c.money { c.pick.charge.usd } else { c.pick.charge.credits };
        cost(a).total_cmp(&cost(b)).then(a.effort.cmp(&b.effort)).then(a.model.cmp(&b.model))
    }).map(|c| Pick { flags, ..c.pick.clone() })
}

/// The highest predicted pass, whatever it costs. The lower effort wins a tie.
fn best_pass(pool: Vec<&Candidate>) -> Option<&Candidate> {
    pool.into_iter().max_by(|a, b| a.pick.pass.total_cmp(&b.pick.pass).then(b.effort.cmp(&a.effort)).then(a.model.cmp(&b.model)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Paths;

    fn rules() -> Rules {
        Rules::load(&Paths::detect()).unwrap()
    }

    fn catalog() -> Catalog {
        let mut catalog = Catalog::load(&Paths::detect()).unwrap();
        catalog.models.retain(|model| model.provider != "kimi-code");
        catalog
    }

    #[test]
    fn kimi_code_is_a_subscription_candidate_and_can_be_blocked() {
        let (rules, catalog) = (rules(), Catalog::load(&Paths::detect()).unwrap());
        let (spent, blocked) = (HashMap::new(), Vec::new());
        let pick = route(&rules, &catalog, &[], &ask("plan", Size::L, &spent, &blocked)).unwrap();
        assert_eq!((pick.model.as_str(), pick.effort.as_str()), ("k3.1-pro", "high"));
        assert_eq!(pick.charge, Charge::credits(1.0));
        assert!(!pick.flags.contains(&Flag::Money));
        let blocked = vec!["kimi-code".to_string()];
        let pick = route(&rules, &catalog, &[], &ask("plan", Size::L, &spent, &blocked)).unwrap();
        assert_eq!(pick.model, "glm-5.4");
    }

    fn ask<'a>(kind: &'a str, size: Size, spent: &'a HashMap<String, Charge>, blocked: &'a [String]) -> Ask<'a> {
        let at = Utc::now();
        Ask { kind, size, at, spent, blocked, named: None }
    }

    fn cost(pick: &Pick) -> f64 {
        pick.charge.credits
    }

    #[test]
    fn a_hard_kind_takes_the_flagship_at_high_and_a_small_one_takes_flash() {
        let (rules, catalog) = (rules(), catalog());
        let (spent, blocked) = (HashMap::new(), Vec::new());
        let plan = route(&rules, &catalog, &[], &ask("plan", Size::L, &spent, &blocked)).unwrap();
        assert_eq!((plan.model.as_str(), plan.effort.as_str()), ("glm-5.4", "high"), "{plan:?}");
        let small = route(&rules, &catalog, &[], &ask("code_small", Size::S, &spent, &blocked)).unwrap();
        assert_eq!((small.model.as_str(), small.effort.as_str()), ("glm-5.3-flash", "high"), "{small:?}");
        assert!(small.flags.is_empty(), "{small:?}");
        // Effort low does not clear the floor for a plan.
        assert!(plan.pass >= 0.90, "{plan:?}");
    }

    #[test]
    fn security_work_takes_the_best_published_numbers() {
        let (rules, catalog) = (rules(), catalog());
        let (spent, blocked) = (HashMap::new(), Vec::new());
        // The security floor is 0.95 and nothing reaches it. The best pass is taken and flagged.
        let pick = route(&rules, &catalog, &[], &ask("security", Size::L, &spent, &blocked)).unwrap();
        assert_eq!(pick.model, "glm-5.3", "its published security numbers are the best");
        assert_eq!(pick.effort, "max", "only max clears the 0.95 floor");
        assert!(pick.flags.is_empty(), "{pick:?}");

        // Raise the floor past everything and the best pass goes anyway, flagged.
        let mut strict = Rules::load(&Paths::detect()).unwrap();
        strict.kinds.get_mut("security").unwrap().floor = 0.99;
        let pick = route(&strict, &catalog, &[], &ask("security", Size::L, &spent, &blocked)).unwrap();
        assert_eq!(pick.flags, vec![Flag::UnderFloor]);
        assert_eq!(pick.model, "glm-5.3");
    }

    #[test]
    fn history_outranks_a_prior_once_there_is_enough() {
        let (rules, catalog) = (rules(), catalog());
        let (spent, blocked) = (HashMap::new(), Vec::new());
        // Flash failed plan eight times in a row.
        let results: Vec<Outcome> = (0..8)
            .map(|n| Outcome {
                ts: String::new(),
                shift: "s".into(),
                unit: format!("u{n}"),
                kind: "plan".into(),
                model: "glm-5.3-flash".into(),
                effort: "max".into(),
                usage: Usage::default(),
                charge: Charge::default(),
                persona: 0.0,
                check_kind: "command".into(),
                attempt: 1,
                passed: false,
            })
            .collect();
        assert_eq!(pass_rate(&results, "glm-5.3-flash", "plan", rules.min_samples), Some(0.0));
        let pick = route(&rules, &catalog, &results, &ask("plan", Size::L, &spent, &blocked)).unwrap();
        assert_eq!(pick.model, "glm-5.4");
        assert!(pick.flags.is_empty());
        // Seven results is not enough to outrank the prior.
        assert_eq!(pass_rate(&results[..7], "glm-5.3-flash", "plan", rules.min_samples), None);
    }

    #[test]
    fn money_is_last_and_a_spent_window_moves_the_work() {
        let (rules, catalog) = (rules(), catalog());
        let blocked = Vec::new();
        // The subscription is nearly out of its window. Pay as you go takes over and is flagged.
        let spent: HashMap<String, Charge> = [(("zai".to_string(), Charge::credits(11_500.0))), (("kimi".to_string(), Charge::default()))].into_iter().collect();
        let pick = route(&rules, &catalog, &[], &ask("plan", Size::L, &spent, &blocked)).unwrap();
        // The cheapest money model that clears the floor for a plan is DeepSeek's pro. Flash does not clear it.
        assert_eq!(pick.model, "deepseek-v4-pro", "{pick:?}");
        assert_eq!(pick.flags, vec![Flag::Money]);
        assert!(pick.charge.usd > 0.0 && pick.charge.credits == 0.0, "dollars and credits stay apart. {:?}", pick.charge);
        // A small kind on money takes Flash, at a fraction of the cents. The free local model does not clear extract.
        let small = route(&rules, &catalog, &[], &ask("extract", Size::S, &spent, &blocked)).unwrap();
        assert_eq!((small.model.as_str(), small.flags.clone()), ("deepseek-flash", vec![Flag::Money]), "{small:?}");
        // With every money provider blocked, the subscription near its window is used and flagged.
        let blocked = vec!["kimi".to_string(), "deepseek".to_string()];
        let pick = route(&rules, &catalog, &[], &ask("plan", Size::L, &spent, &blocked)).unwrap();
        assert_eq!(pick.model, "glm-5.4", "a local model below the floor never wins over a near window");
        assert_eq!(pick.flags, vec![Flag::NoHeadroom]);
        // Everything blocked still picks one, so the boss sees what it would be.
        let blocked = vec!["kimi".to_string(), "deepseek".to_string(), "zai".to_string(), "local".to_string()];
        let pick = route(&rules, &catalog, &[], &ask("plan", Size::L, &spent, &blocked)).unwrap();
        assert!(pick.flags.contains(&Flag::NoHeadroom), "{pick:?}");
    }

    #[test]
    fn money_first_is_a_lever_and_it_is_off_until_the_boss_pulls_it() {
        let (rules, catalog) = (rules(), catalog());
        let (spent, blocked) = (HashMap::new(), Vec::new());
        let first = ask("code_small", Size::S, &spent, &blocked);
        assert_eq!(route(&rules, &catalog, &[], &first).unwrap().model, "glm-5.3-flash", "subscriptions come first");
        let mut pulled = Rules::load(&Paths::detect()).unwrap();
        pulled.money_first = true;
        let pick = route(&pulled, &catalog, &[], &first).unwrap();
        assert_eq!((pick.model.as_str(), pick.flags.clone()), ("deepseek-flash", vec![Flag::Money]), "and it is still flagged. {pick:?}");
        // A free model still comes before one that costs dollars.
        let pick = route(&pulled, &catalog, &[], &ask("classify", Size::S, &spent, &blocked)).unwrap();
        assert_eq!((pick.model.as_str(), pick.charge.usd), ("local-qwen35-4b", 0.0));
    }

    #[test]
    fn a_free_local_model_takes_what_it_clears_and_only_that() {
        let (rules, catalog) = (rules(), catalog());
        let (spent, blocked) = (HashMap::new(), Vec::new());
        let pick = route(&rules, &catalog, &[], &ask("classify", Size::S, &spent, &blocked)).unwrap();
        assert_eq!(pick.model, "local-qwen35-4b", "free and above the floor");
        assert_eq!(cost(&pick), 0.0);
        let blocked = vec!["local".to_string()];
        let pick = route(&rules, &catalog, &[], &ask("classify", Size::S, &spent, &blocked)).unwrap();
        assert_ne!(pick.model, "local-qwen35-4b", "not running, so not in the way");
        // Extract is above the local prior and below the flash floor's low effort.
        let pick = route(&rules, &catalog, &[], &ask("extract", Size::S, &spent, &blocked)).unwrap();
        assert_eq!(pick.model, "glm-5.3-flash");
    }

    #[test]
    fn the_boss_names_a_model_and_it_wins() {
        let (rules, catalog) = (rules(), catalog());
        let (spent, blocked) = (HashMap::new(), Vec::new());
        let mut ask = ask("classify", Size::S, &spent, &blocked);
        ask.named = Some("kimi-k3.1-pro");
        let pick = route(&rules, &catalog, &[], &ask).unwrap();
        assert_eq!(pick.model, "kimi-k3.1-pro");
        assert!(pick.flags.is_empty(), "the boss asked for it");
        ask.kind = "nope";
        assert!(route(&rules, &catalog, &[], &ask).is_none());
    }

    #[test]
    fn the_estimates_match_what_the_live_runs_cost() {
        // Three live orders on 2026-12-12, a Saturday, at the off peak price. A
        // contractor on Flash spent 1.70 credits a unit, and a lead review on
        // GLM-5.4 spent 13.05 in six turns. The estimate is taken at the same price.
        // A Saturday, so the off peak price applies.
        let measured: DateTime<Utc> = "2026-12-12T18:00:00Z".parse().unwrap();
        let spent = HashMap::new();
        let line = |kind: &str, size: Size, named: Option<&str>| {
            route(&rules(), &catalog(), &[], &Ask { kind, size, at: measured, spent: &spent, blocked: &[], named }).unwrap().charge.credits
        };
        let flash = line("code_small", Size::S, None);
        assert!((flash - 1.70).abs() < 0.4, "a small unit on Flash. {flash}");
        // The review was measured on the flagship, before the gate moved to Flash.
        let review = line("review", Size::M, Some("glm-5.4"));
        assert!((review - 13.05).abs() < 3.0, "a lead review on GLM-5.4. {review}");
        let gate = line("review", Size::M, None);
        assert!(gate < review / 4.0, "and the gate on Flash is a quarter of that. {gate}");
        let flagship = line("test", Size::S, None);
        assert!(flagship > flash * 4.0, "the flagship thinks in output tokens, and the card says so. {flagship} against {flash}");
    }

    #[test]
    fn the_lead_gate_is_a_first_pass_review_and_flash_takes_it() {
        let spent = HashMap::new();
        let who = |kind: &str, size: Size| route(&rules(), &catalog(), &[], &ask(kind, size, &spent, &[])).unwrap().model;
        assert_eq!(who("review", Size::M), "glm-5.3-flash", "cheap, and a reopen sends the unit back");
        assert_eq!(who("verify", Size::M), "glm-5.4", "Peter reads a polished feature on the flagship");
        assert_eq!(who("security", Size::L), "glm-5.3", "Vex reads on the best published numbers");
    }

    #[test]
    fn the_worked_example_holds() {
        let catalog = catalog();
        let usage = Usage { input: 25_000, cached: 5_000, output: 1_500, estimated: true };
        // 25,000 input, 5,000 cached, 1,500 output on GLM-5.4 is 14.45 credits at
        // the standard price. Sixty units are 867.
        let one: f64 = catalog.charge("glm-5.4", &usage, standard_time()).credits;
        assert!((one - 14.45).abs() < 1e-9, "{one}");
        assert!((one * 60.0 - 867.0).abs() < 1e-6);
        let share: f64 = 867.0 / 12_000.0 * 100.0;
        assert!((share - 7.2).abs() < 0.1, "7.2 percent of a Pro window. {share}");
    }

    #[test]
    fn only_this_machine_counts_as_local() {
        assert_eq!(local_addr("http://127.0.0.1:8080/v1"), Some(("127.0.0.1".into(), 8080)));
        assert_eq!(local_addr("http://localhost:11434"), Some(("localhost".into(), 11434)));
        assert_eq!(local_addr("http://[::1]:8080/v1"), Some(("::1".into(), 8080)));
        assert_eq!(local_addr("https://api.z.ai/api/coding/paas/v4"), None);
        assert_eq!(local_addr("https://example.com"), None, "a name that is not this machine is not local");
    }

    fn standard_time() -> DateTime<Utc> {
        // Monday 16:00 at UTC+8 is inside the peak, so the standard price applies.
        "2026-12-14T08:00:00Z".parse().unwrap()
    }
}
