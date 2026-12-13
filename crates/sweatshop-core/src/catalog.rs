//! `models.toml`. Providers, models, and how each subscription meters usage.
//! The credit math lives here and nowhere else. [shelf: harness/providers/zai-coding-plan]

use std::collections::HashMap;

use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, Duration, FixedOffset, Timelike, Utc};
use serde::Deserialize;

use crate::config::Paths;
use crate::event::{Charge, Usage};

pub const DEFAULT_MODELS: &str = include_str!("../../../config/models.toml");

#[derive(Clone, Debug, Deserialize)]
pub struct Catalog {
    pub providers: Vec<Provider>,
    pub models: Vec<Model>,
    pub effort_output_factor: HashMap<String, f64>,
}

/// How a provider is metered. Decides whether the budget counts credits or dollars.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Billing {
    /// A subscription with rolling credit windows.
    #[default]
    Credits,
    /// Pay as you go, priced per million tokens.
    Usd,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Provider {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub base_url: String,
    pub api_key_env: String,
    /// The plan name on a subscription. `none` on a money or free provider.
    #[serde(default = "default_plan")]
    pub plan: String,
    /// Rolling windows per plan. Empty on a money provider.
    #[serde(default)]
    pub quota: HashMap<String, Quota>,
    #[serde(default)]
    pub off_peak: Option<OffPeak>,
    #[serde(default)]
    pub billing: Billing,
    /// Where a money provider reports what is left to spend.
    #[serde(default)]
    pub balance_url: Option<String>,
    /// A JSON pointer into the balance reply.
    #[serde(default = "default_balance_pointer")]
    pub balance_pointer: String,
}

fn default_plan() -> String {
    "none".into()
}

fn default_balance_pointer() -> String {
    "/data/available_balance".into()
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct Quota {
    pub five_hour: f64,
    pub weekly: f64,
}

/// Off peak costs a fraction of the standard rate inside a weekly window.
#[derive(Clone, Debug, Deserialize)]
pub struct OffPeak {
    pub discount: f64,
    #[serde(default)]
    pub tz_offset_hours: i32,
    /// Weekdays, Monday is 1.
    #[serde(default)]
    pub days: Vec<u32>,
    #[serde(default)]
    pub start_hour: u32,
    #[serde(default)]
    pub end_hour: u32,
    /// Peak windows on the UTC clock, each `"HH-HH"`. Some vendors peak twice a
    /// day and say so in UTC. When this is set, the local window above is not read.
    #[serde(default)]
    pub peak_hours_utc: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Model {
    pub id: String,
    pub provider: String,
    pub context: u64,
    pub max_out: u64,
    pub efforts: Vec<String>,
    /// Quota weight per request on providers that meter by request.
    #[serde(default)]
    pub requests: f64,
    /// Credit multipliers per token class. Absent when the provider does not meter in credits.
    #[serde(default)]
    pub meters: Option<Meters>,
    /// USD per million tokens. Pay as you go providers only.
    #[serde(default)]
    pub prices: Option<Prices>,
    /// Extra settings merged into every request body for this model.
    #[serde(default)]
    pub extra_body: Option<toml::Value>,
    /// The vendor reads the reasoning of every earlier assistant turn, tools or
    /// not, and refuses the call without it.
    #[serde(default)]
    pub reasoning_every_turn: bool,
    /// How much more output this model writes for the same work. A thinking
    /// model reasons in output tokens.
    #[serde(default = "one")]
    pub output_factor: f64,
}

fn one() -> f64 {
    1.0
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct Meters {
    pub input: f64,
    pub cached: f64,
    pub output: f64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct Prices {
    pub input: f64,
    pub cached: f64,
    pub output: f64,
    /// What a first-time prompt pays to enter the cache. Charged on uncached input.
    #[serde(default)]
    pub cache_write: f64,
}

/// The effort a thread starts on when nobody has named one. "high" when the
/// model has it, otherwise the middle of its list. No profile owns this. It is
/// where a choice begins, and the boss or the router makes the choice.
pub fn starting_effort(efforts: &[String]) -> String {
    if efforts.iter().any(|e| e == "high") {
        return "high".into();
    }
    match efforts.len() {
        0 => String::new(),
        n => efforts[n / 2].clone(),
    }
}

impl Catalog {
    pub fn load(paths: &Paths) -> Result<Catalog> {
        Ok(crate::config::load_toml(DEFAULT_MODELS, &paths.config_dir.join("models.toml"))?)
    }

    pub fn model(&self, id: &str) -> Option<&Model> {
        self.models.iter().find(|m| m.id == id)
    }

    pub fn provider_of(&self, model: &Model) -> Option<&Provider> {
        self.providers.iter().find(|p| p.id == model.provider)
    }

    pub fn provider(&self, id: &str) -> Option<&Provider> {
        self.providers.iter().find(|p| p.id == id)
    }

    pub fn quota(&self, provider: &Provider) -> Option<Quota> {
        provider.quota.get(&provider.plan).copied()
    }

    /// The price multiplier right now. Half off outside the peak window.
    pub fn price_factor(&self, provider: &Provider, at: DateTime<Utc>) -> f64 {
        match &provider.off_peak {
            Some(rule) if !rule.is_peak(at) => rule.discount,
            _ => 1.0,
        }
    }

    /// Credits for a usage on a model at a time. None when the model has no
    /// credit meters or the discount would not apply.
    pub fn credits(&self, model_id: &str, usage: &Usage, at: DateTime<Utc>) -> Option<f64> {
        let model = self.model(model_id)?;
        let meters = model.meters?;
        let provider = self.provider_of(model)?;
        let raw = (usage.input as f64 * meters.input
            + usage.cached as f64 * meters.cached
            + usage.output as f64 * meters.output)
            / 10_000.0;
        Some(raw * self.price_factor(provider, at))
    }

    /// What a usage costs on a model at a time. Zero when the model is free.
    pub fn charge(&self, model_id: &str, usage: &Usage, at: DateTime<Utc>) -> Charge {
        let Some(model) = self.model(model_id) else {
            return Charge::default();
        };
        let factor = self.provider_of(model).map(|p| self.price_factor(p, at)).unwrap_or(1.0);
        if let Some(credits) = self.credits(model_id, usage, at) {
            return Charge::credits(credits);
        }
        if model.requests > 0.0 && self.provider_of(model).is_some_and(|p| p.billing == Billing::Credits) {
            return Charge::credits(model.requests);
        }
        let Some(prices) = model.prices else {
            return Charge::default();
        };
        // An uncached token is charged the input price, and the cache write on
        // top. That is the higher reading of the pricing page.
        let fresh = usage.input.saturating_sub(usage.cached) as f64;
        let usd = (fresh * (prices.input + prices.cache_write)
            + usage.cached as f64 * prices.cached
            + usage.output as f64 * prices.output)
            / 1_000_000.0;
        Charge { credits: 0.0, usd: usd * factor }
    }

    /// What is left to spend on a money provider. None when the provider has no
    /// balance endpoint.
    pub async fn balance(
        &self,
        http: &reqwest::Client,
        provider: &Provider,
        key: Option<&crate::secrets::Secret>,
    ) -> Result<Option<f64>> {
        let Some(url) = &provider.balance_url else {
            return Ok(None);
        };
        let mut req = http.get(url).timeout(std::time::Duration::from_secs(10));
        if let Some(key) = key {
            req = req.bearer_auth(key.expose());
        }
        let resp = req.send().await.context("reading the provider balance")?;
        let status = resp.status();
        let body: serde_json::Value = resp.json().await.context("the balance reply was not JSON")?;
        if !status.is_success() {
            anyhow::bail!("balance http {}", status.as_u16());
        }
        let mut cur = &body;
        for part in provider.balance_pointer.trim_start_matches('/').split('/') {
            cur = &cur[part];
        }
        // Some platforms write a balance as text.
        Ok(cur.as_f64().or_else(|| cur.as_str().and_then(|s| s.trim().parse().ok())))
    }

    /// Quota weight for one request on a model. 0 when the provider does not
    /// meter by request.
    pub fn request_weight(&self, model_id: &str) -> f64 {
        self.model(model_id).map(|m| m.requests).unwrap_or(0.0)
    }

    /// How much an effort setting scales the output estimate.
    pub fn effort_output_factor(&self, effort: &str) -> f64 {
        self.effort_output_factor.get(effort).copied().unwrap_or(1.0)
    }
}

impl OffPeak {
    /// True inside the peak window, when the standard price applies.
    pub fn is_peak(&self, at: DateTime<Utc>) -> bool {
        if !self.peak_hours_utc.is_empty() {
            return self.days.contains(&at.weekday().number_from_monday()) && self.peak_hours_utc.iter().any(|window| in_window(window, at.hour()));
        }
        let offset = FixedOffset::east_opt(self.tz_offset_hours * 3600).unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
        let local = at.with_timezone(&offset);
        let weekday = local.weekday().number_from_monday();
        let hour = local.hour();
        let start = self.start_hour;
        let end = self.end_hour;
        let in_hours = if start <= end { hour >= start && hour < end } else { hour >= start || hour < end };
        self.days.contains(&weekday) && in_hours
    }
}

/// Whether an hour falls in a `"HH-HH"` window. A window may cross midnight.
fn in_window(window: &str, hour: u32) -> bool {
    let Some((from, to)) = window.split_once('-') else { return false };
    let (Ok(from), Ok(to)) = (from.trim().parse::<u32>(), to.trim().parse::<u32>()) else { return false };
    if from <= to { hour >= from && hour < to } else { hour >= from || hour < to }
}

impl Provider {
    /// When the rolling 5-hour window frees up. It is a rolling window, so a
    /// credit spent at `t` stops counting five hours later.
    pub fn five_hour_reset(last_spend: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
        last_spend.map(|t| t + Duration::hours(5))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn catalog() -> Catalog {
        toml::from_str(DEFAULT_MODELS).unwrap()
    }

    #[test]
    fn worked_example_matches_the_docs() {
        let c = catalog();
        // 60 units of 25K input, 5K cached, 1.5K output on GLM-5.4
        let one = Usage { input: 25_000, cached: 5_000, output: 1_500, estimated: false };
        // peak in Singapore, so no discount
        let peak = Utc.with_ymd_and_hms(2026, 12, 15, 6, 0, 0).unwrap(); // 14:00 at UTC+8
        let credits = c.credits("glm-5.4", &one, peak).unwrap();
        assert!((credits - 14.45).abs() < 1e-6, "{credits}");
        assert!((credits * 60.0 - 867.0).abs() < 1e-3);
    }

    #[test]
    fn night_shift_is_half_price() {
        let c = catalog();
        let one = Usage { input: 25_000, cached: 5_000, output: 1_500, estimated: false };
        // 04:00 UTC on a Tuesday is 12:00 at UTC+8, off peak
        let off = Utc.with_ymd_and_hms(2026, 12, 15, 4, 0, 0).unwrap();
        let credits = c.credits("glm-5.4", &one, off).unwrap();
        assert!((credits - 14.45 * 0.5).abs() < 1e-6);
    }

    #[test]
    fn saturday_is_always_off_peak() {
        let c = catalog();
        let p = c.provider("zai").unwrap();
        // Saturday 14:00 at UTC+8
        let sat = Utc.with_ymd_and_hms(2026, 12, 12, 6, 0, 0).unwrap();
        assert_eq!(c.price_factor(p, sat), 0.5);
    }

    #[test]
    fn flash_costs_a_quarter_of_the_flagship_during_its_promo() {
        let c = catalog();
        let one = Usage { input: 10_000, cached: 0, output: 1_000, estimated: false };
        let t = Utc.with_ymd_and_hms(2026, 12, 15, 6, 0, 0).unwrap();
        let flagship = c.credits("glm-5.4", &one, t).unwrap();
        let flash = c.credits("glm-5.3-flash", &one, t).unwrap();
        assert!((flagship / flash - 4.0).abs() < 1e-6);
    }

    #[test]
    fn glm_53_costs_more_than_glm_54() {
        let c = catalog();
        let one = Usage { input: 10_000, cached: 0, output: 1_000, estimated: false };
        let t = Utc.with_ymd_and_hms(2026, 12, 15, 6, 0, 0).unwrap();
        let a = c.credits("glm-5.3", &one, t).unwrap();
        let b = c.credits("glm-5.4", &one, t).unwrap();
        assert!((a / b - 1.5).abs() < 1e-6);
    }

    #[test]
    fn kimi_is_priced_in_dollars() {
        let c = catalog();
        // 1M fresh input, 1M cached, 1M output on k3.1-pro. Input pays the write too.
        let one = Usage { input: 2_000_000, cached: 1_000_000, output: 1_000_000, estimated: false };
        let t = Utc.with_ymd_and_hms(2026, 12, 15, 6, 0, 0).unwrap();
        let charge = c.charge("kimi-k3.1-pro", &one, t);
        assert_eq!(charge.credits, 0.0);
        // 1M * (2 + 2) + 1M * 0.20 + 1M * 10
        assert!((charge.usd - 14.20).abs() < 1e-9, "{charge}");
        assert!(c.credits("kimi-k3.1-pro", &one, t).is_none(), "no credit meters on a money provider");
    }

    #[test]
    fn zai_is_priced_in_credits_and_local_is_free() {
        let c = catalog();
        let one = Usage { input: 10_000, cached: 0, output: 1_000, estimated: false };
        let t = Utc.with_ymd_and_hms(2026, 12, 15, 6, 0, 0).unwrap();
        let zai = c.charge("glm-5.4", &one, t);
        assert!(zai.usd == 0.0 && zai.credits > 0.0);
        assert!(c.charge("local-qwen35-4b", &one, t).is_zero());
        assert!(c.charge("no-such-model", &one, t).is_zero());
    }

    #[test]
    fn a_kimi_ping_costs_less_than_a_hundredth_of_a_dollar() {
        let c = catalog();
        // The shape of the ping that just ran, 215 input and 14 output, all fresh.
        let one = Usage { input: 215, cached: 0, output: 14, estimated: false };
        let t = Utc.with_ymd_and_hms(2026, 12, 15, 6, 0, 0).unwrap();
        let cost = c.charge("kimi-k3.1-pro", &one, t).usd;
        assert!(cost < 0.01, "{cost}");
    }

    #[test]
    fn a_mixed_sum_carries_both_units() {
        let total = Charge::credits(12.5) + Charge { credits: 0.0, usd: 0.42 } + Charge::default();
        assert_eq!(total, Charge { credits: 12.5, usd: 0.42 });
        assert_eq!(Charge { credits: 0.0, usd: 0.5 }.to_string(), "$0.5000");
        assert_eq!(Charge::credits(3.0).to_string(), "3.000 credits");
    }

    #[test]
    fn every_router_model_is_in_the_catalog() {
        let c = catalog();
        let router: toml::Value = toml::from_str(include_str!("../../../config/router.toml")).unwrap();
        let known: Vec<&str> = c.models.iter().map(|m| m.id.as_str()).collect();
        for m in router["models"].as_array().unwrap() {
            let id = m["id"].as_str().unwrap();
            assert!(known.contains(&id), "router.toml names {id}, which is not in models.toml");
        }
        for m in &c.models {
            assert!(c.provider_of(m).is_some(), "{} has no provider", m.id);
        }
    }

    #[test]
    fn a_kimi_model_pings_without_breaking_the_catalog() {
        // The platform key reached these models live on 2026-12-11.
        let c = catalog();
        let m = c.model("kimi-k3.1-pro").unwrap();
        assert_eq!(m.provider, "kimi");
        assert_eq!(m.context, 1_048_576);
        let p = c.provider("kimi").unwrap();
        assert_eq!(p.billing, Billing::Usd);
        assert_eq!(p.base_url, "https://api.moonshot.ai/v1");
        assert!(c.quota(p).is_none(), "a money provider has no rolling window");
    }

    #[test]
    fn kimi_code_moderato_uses_its_own_endpoint_and_request_meter() {
        let c = catalog();
        let m = c.model("k3.1-pro").unwrap();
        assert_eq!(m.provider, "kimi-code");
        assert_eq!(m.context, 262_144);
        assert_eq!(m.efforts, ["low", "high", "max"]);
        let p = c.provider("kimi-code").unwrap();
        assert_eq!(p.billing, Billing::Credits);
        assert_eq!(p.base_url, "https://api.kimi.ai/coding/v1");
        assert_eq!(p.api_key_env, "KIMI_CODE_API_KEY");
        assert_eq!(p.plan, "moderato");
        let usage = Usage { input: 0, cached: 0, output: 0, estimated: true };
        assert_eq!(c.charge("k3.1-pro", &usage, Utc::now()).credits, 1.0);
    }

    #[test]
    fn a_thread_starts_on_high_and_falls_back_to_the_middle() {
        let words = |list: &[&str]| list.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        assert_eq!(starting_effort(&words(&["low", "high", "max"])), "high");
        assert_eq!(starting_effort(&words(&["low", "max"])), "max", "the middle of two is the second");
        assert_eq!(starting_effort(&words(&["low", "mid", "high", "max"])), "high");
        assert_eq!(starting_effort(&words(&["a", "b", "c"])), "b");
        assert_eq!(starting_effort(&[]), "");
    }
}
