//! Versioned public API list-price estimates. Provider-reported costs always win.
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Copy)]
struct Rate {
    model: &'static str,
    input: f64,
    cached: Option<f64>,
    output: f64,
    fast: Option<f64>,
    long: bool,
    writes: bool,
}

// Snapshot checked 2027-01-02 against OpenAI's API pricing page. Until an
// earlier snapshot is added these rates are also the best available estimate
// for earlier records; they are not a claim about historical prices.
const SNAPSHOTS: &[(&str, &[Rate])] = &[(
    "2027-01-02",
    &[
        rate("gpt-6.3-astra", 8., Some(0.4), 40., Some(2.), true, true),
        rate("gpt-6.2-astra", 8., Some(0.4), 40., Some(2.), true, true),
        rate("gpt-6.2-sol", 2., Some(0.1), 10., Some(2.), true, true),
        rate("gpt-6.1-terra", 1., Some(0.05), 5., Some(2.), true, true),
        rate("gpt-6-luna", 0.1, Some(0.01), 0.5, Some(2.), true, true),
        rate("gpt-6-astra", 10., Some(1.), 50., Some(2.), true, true),
        rate("gpt-6.1-sol", 2., Some(0.1), 10., Some(2.), true, true),
        rate("gpt-6-sol", 2., Some(0.2), 10., Some(2.), true, true),
        rate("gpt-5.6-sol", 5., Some(0.5), 30., Some(2.), true, true),
        rate("gpt-5.6-terra", 2., Some(0.2), 12., Some(2.), true, true),
        rate("gpt-5.6-luna", 0.2, Some(0.02), 1.2, Some(2.), true, true),
        rate("gpt-5.5", 5., Some(0.5), 30., Some(2.5), true, false),
        rate("gpt-5.5-pro", 30., None, 180., None, true, false),
        rate("gpt-5.4", 2.5, Some(0.25), 15., Some(2.), true, false),
        rate("gpt-5.4-pro", 30., None, 180., None, true, false),
        rate(
            "gpt-5.4-mini",
            0.75,
            Some(0.075),
            4.5,
            Some(2.),
            false,
            false,
        ),
        rate("gpt-5.4-nano", 0.2, Some(0.02), 1.25, None, false, false),
        rate("gpt-5.2", 1.75, Some(0.175), 14., Some(2.), false, false),
        rate("gpt-5.2-pro", 21., None, 168., None, false, false),
        rate("gpt-5.1", 1.25, Some(0.125), 10., Some(2.), false, false),
        rate(
            "gpt-5.3-codex",
            1.75,
            Some(0.175),
            14.,
            Some(2.),
            false,
            false,
        ),
        rate("gpt-4.1", 2., Some(0.5), 8., Some(1.75), false, false),
        rate(
            "gpt-4.1-mini",
            0.4,
            Some(0.1),
            1.6,
            Some(1.75),
            false,
            false,
        ),
        rate("gpt-4o", 2.5, Some(1.25), 10., Some(1.7), false, false),
        rate(
            "gpt-4o-mini",
            0.15,
            Some(0.075),
            0.6,
            Some(5. / 3.),
            false,
            false,
        ),
    ],
)];

const fn rate(
    model: &'static str,
    input: f64,
    cached: Option<f64>,
    output: f64,
    fast: Option<f64>,
    long: bool,
    writes: bool,
) -> Rate {
    Rate {
        model,
        input,
        cached,
        output,
        fast,
        long,
        writes,
    }
}

fn json(s: Option<&str>) -> Value {
    s.and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null)
}

fn response_tier(body: &str) -> Option<String> {
    let tier = |v: &Value| {
        v.get("service_tier")
            .or_else(|| v.pointer("/response/service_tier"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        return tier(&value);
    }
    body.lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .filter_map(|v| tier(&v))
        .last()
}

/// Capture pricing metadata even when request/response bodies are not stored.
pub fn attach_tiers(usage: &mut Option<Value>, request: &str, response: &str) {
    let request_tier = json(Some(request))
        .get("service_tier")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let response_tier = response_tier(response);
    if let Some(Value::Object(fields)) = usage {
        if let Some(tier) = request_tier {
            fields.insert("_trace_request_service_tier".into(), tier.into());
        }
        if let Some(tier) = response_tier {
            fields.insert("_trace_response_service_tier".into(), tier.into());
        }
    }
}

/// Estimate an unreported cost. Missing or invalid pricing data returns None.
pub fn estimate(
    provider: &str,
    model: &str,
    timestamp: &str,
    input: Option<i64>,
    output: Option<i64>,
    usage: Option<&str>,
    request: Option<&str>,
    response: Option<&str>,
    overrides: &HashMap<String, (f64, f64)>,
    bundled: &HashMap<String, (f64, f64)>,
) -> Option<f64> {
    let (input, output) = (input?, output?);
    if input < 0 || output < 0 {
        return None;
    }
    let usage = json(usage);
    let request = json(request);
    let suffix_fast = model.ends_with("-fast");
    let base = model.strip_suffix("-fast").unwrap_or(model);
    let tier = usage
        .get("_trace_response_service_tier")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| response.and_then(response_tier))
        .or_else(|| {
            usage
                .get("_trace_request_service_tier")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or_else(|| {
            request
                .get("service_tier")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    let fast = match tier.as_deref() {
        Some("fast" | "priority") => true,
        Some("default" | "standard") => false,
        Some("auto") | None => suffix_fast,
        _ => return None,
    };
    let snapshot = SNAPSHOTS
        .iter()
        .rev()
        .find(|(date, _)| timestamp.get(..10).is_some_and(|t| t >= *date))
        .unwrap_or(&SNAPSHOTS[0]);
    let known = snapshot.1.iter().find(|r| r.model == base);
    // Do not apply direct OpenAI list pricing to other intermediaries or models.
    if provider == "openai" || provider == "codex-proxy" {
        if let Some(r) = known {
            let mut r = *r;
            if let Some(&(input_price, output_price)) =
                overrides.get(model).or_else(|| overrides.get(base))
            {
                r.cached = r.cached.map(|cached| cached / r.input * input_price);
                r.input = input_price;
                r.output = output_price;
            }
            let multiplier = if fast { r.fast? } else { 1. };
            let long = r.long && input > 272_000;
            if long && fast && matches!(base, "gpt-5.4" | "gpt-5.5") {
                return None;
            }
            let details = usage
                .get("input_tokens_details")
                .or_else(|| usage.get("prompt_tokens_details"));
            let cached = details
                .and_then(|d| d.get("cached_tokens"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let writes = details
                .and_then(|d| d.get("cache_write_tokens"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let write_details = details.and_then(|d| d.get("cache_write_tokens_details"));
            let w30 = write_details
                .and_then(|d| d.get("ttl_30m_tokens"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let w12 = write_details
                .and_then(|d| d.get("ttl_12h_tokens"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            if cached < 0
                || writes < 0
                || w30 < 0
                || w12 < 0
                || cached + writes > input
                || writes != w30 + w12
                || (writes > 0 && !r.writes)
            {
                return None;
            }
            let cached_rate = if cached > 0 { r.cached? } else { 0. };
            let im = if long { 2. } else { 1. };
            let om = if long { 1.5 } else { 1. };
            return Some(
                multiplier
                    * (im
                        * ((input - cached - writes) as f64 * r.input
                            + cached as f64 * cached_rate
                            + w30 as f64 * r.input * 1.25
                            + w12 as f64 * r.input * 2.5)
                        + om * output as f64 * r.output)
                    / 1_000_000.,
            );
        }
        if suffix_fast || fast {
            return None;
        }
    }
    // Preserve existing configured/bundled estimates for non-OpenAI models.
    let (i, o) = overrides
        .get(model)
        .or_else(|| bundled.get(model))
        .copied()?;
    Some((input as f64 * i + output as f64 * o) / 1_000_000.)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calc(
        model: &str,
        input: i64,
        output: i64,
        usage: &str,
        request: Option<&str>,
        response: Option<&str>,
    ) -> Option<f64> {
        estimate(
            "codex-proxy",
            model,
            "2027-01-02T12:00:00Z",
            Some(input),
            Some(output),
            Some(usage),
            request,
            response,
            &HashMap::new(),
            &HashMap::new(),
        )
    }

    #[test]
    fn fast_suffix_and_cached_usage() {
        let cost = calc(
            "gpt-6.1-terra-fast",
            55289,
            298,
            r#"{"prompt_tokens_details":{"cached_tokens":54319}}"#,
            None,
            None,
        )
        .unwrap();
        assert!((cost - 0.0103519).abs() < 1e-9);
    }

    #[test]
    fn threshold_and_write_rates() {
        let u = r#"{"input_tokens_details":{"cached_tokens":1000,"cache_write_tokens":3000,"cache_write_tokens_details":{"ttl_30m_tokens":1000,"ttl_12h_tokens":2000}}}"#;
        let short = calc("gpt-6.2-sol", 272000, 1000, u, None, None).unwrap();
        let long = calc("gpt-6.2-sol", 272001, 1000, u, None, None).unwrap();
        assert!((short - 0.5586).abs() < 1e-9);
        assert!((long - 1.112204).abs() < 1e-9);
    }

    #[test]
    fn response_tier_overrides_request_and_suffix() {
        let a = calc(
            "gpt-6.1-terra-fast",
            1_000_000,
            0,
            "{}",
            Some(r#"{"service_tier":"priority"}"#),
            Some(r#"{"service_tier":"default"}"#),
        )
        .unwrap();
        assert_eq!(a, 2.0); // standard long-context input
        let b = calc(
            "gpt-6.1-terra",
            1000,
            0,
            "{}",
            Some(r#"{"service_tier":"priority"}"#),
            None,
        )
        .unwrap();
        assert_eq!(b, 0.002);
    }

    #[test]
    fn tiers_survive_omitted_bodies() {
        let mut usage = Some(serde_json::json!({"input_tokens": 1000}));
        attach_tiers(
            &mut usage,
            r#"{"service_tier":"priority"}"#,
            "data: {\"response\":{\"service_tier\":\"default\"}}\n\n",
        );
        let s = usage.unwrap().to_string();
        assert_eq!(
            calc("gpt-6.1-terra-fast", 1000, 0, &s, None, None),
            Some(0.001)
        );
    }

    #[test]
    fn incomplete_write_breakdown_and_unsupported_tier_are_not_priced() {
        assert_eq!(
            calc(
                "gpt-6.1-terra",
                1000,
                0,
                r#"{"input_tokens_details":{"cache_write_tokens":10}}"#,
                None,
                None
            ),
            None
        );
        assert_eq!(
            calc(
                "gpt-6.1-terra",
                1000,
                0,
                "{}",
                Some(r#"{"service_tier":"ultrafast"}"#),
                None
            ),
            None
        );
    }
}
