//! Recipe and inline effect parsing.
//!
//! Effects are always deserialized through `vpaint_core::EffectSpec`'s own
//! serde representation (`snake_case`; unit variants are JSON strings, struct
//! variants are `{"name": {fields}}`). There is deliberately no effect switch
//! here: the only effect knowledge lives in `vpaint-core`.

use serde::Deserialize;
use serde_json::Value;
use vpaint_core::EffectSpec;

use crate::HeadlessError;
use crate::ai::{AiStep, parse_ai_step};

/// The only recipe schema version understood by this build.
pub const RECIPE_VERSION: u32 = 1;

/// One step in a headless chain: either a classical `EffectSpec` or an AI
/// sidecar step (`{"ai": {...}}`).
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum ChainStep {
    Classical(EffectSpec),
    Ai(AiStep),
}

impl ChainStep {
    pub fn as_classical(&self) -> Option<&EffectSpec> {
        match self {
            Self::Classical(spec) => Some(spec),
            Self::Ai(_) => None,
        }
    }

    pub fn as_ai(&self) -> Option<&AiStep> {
        match self {
            Self::Ai(step) => Some(step),
            Self::Classical(_) => None,
        }
    }
}

/// A recipe file: `{"version": 1, "effects": [ ... ]}`.
/// Also accepts optional Workchain metadata (`id`, `name`, `description`) so
/// saved Workchain JSON files work interchangeably with `--recipe`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct RecipeFile {
    version: u32,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    effects: Vec<Value>,
}

/// Parses a recipe document into an ordered effect chain.
pub fn parse_recipe(text: &str) -> Result<Vec<ChainStep>, HeadlessError> {
    let value: Value = serde_json::from_str(text)
        .map_err(|error| HeadlessError::Recipe(format!("malformed JSON: {error}")))?;
    // Check the version before the strict schema so a future recipe reports
    // "unsupported version" instead of an unrelated unknown-field error.
    let Some(object) = value.as_object() else {
        return Err(HeadlessError::Recipe(
            "the recipe must be a JSON object {\"version\": 1, \"effects\": [...]}".to_owned(),
        ));
    };
    match object.get("version") {
        None => {
            return Err(HeadlessError::Recipe(
                "missing field `version` (expected 1)".to_owned(),
            ));
        }
        Some(Value::Number(number)) if number.as_u64() == Some(u64::from(RECIPE_VERSION)) => {}
        Some(other) => {
            return Err(HeadlessError::Recipe(format!(
                "unsupported recipe version {other} (this vpaint understands version {RECIPE_VERSION})"
            )));
        }
    }
    let recipe: RecipeFile = serde_json::from_value(value)
        .map_err(|error| HeadlessError::Recipe(format!("invalid recipe: {error}")))?;
    debug_assert_eq!(recipe.version, RECIPE_VERSION);
    if recipe.effects.is_empty() {
        return Err(HeadlessError::Recipe(
            "`effects` must contain at least one effect".to_owned(),
        ));
    }
    recipe
        .effects
        .into_iter()
        .enumerate()
        .map(|(index, value)| parse_step_value(index, value))
        .collect()
}

/// Parses the `--effect` values (each one JSON-encoded `EffectSpec` or `{"ai": ...}`).
pub fn parse_inline_effects(values: &[String]) -> Result<Vec<ChainStep>, HeadlessError> {
    values
        .iter()
        .enumerate()
        .map(|(index, text)| {
            let value: Value = serde_json::from_str(text).map_err(|error| {
                let hint = if !text.is_empty()
                    && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    format!(
                        " (unit effects are JSON strings, so quote them for the shell: \
                         --effect '\"{text}\"')"
                    )
                } else {
                    String::new()
                };
                HeadlessError::InvalidEffect {
                    index,
                    message: format!("`{text}` is not valid JSON: {error}{hint}"),
                }
            })?;
            parse_step_value(index, value)
        })
        .collect()
}

/// Deserializes one chain step: tries the `{"ai": {...}}` wrapper first, then
/// falls back to `EffectSpec` serde (rejecting unknown parameter keys).
pub fn parse_step_value(index: usize, value: Value) -> Result<ChainStep, HeadlessError> {
    if let Value::Object(map) = &value
        && map.contains_key("ai")
    {
        return parse_ai_step(index, value).map(ChainStep::Ai);
    }
    let spec: EffectSpec =
        serde_json::from_value(value.clone()).map_err(|error| HeadlessError::InvalidEffect {
            index,
            message: format!("{value} is not a valid effect: {error}"),
        })?;
    // Generic unknown-key check: serialize the parsed spec back and compare
    // the parameter keys. No per-effect knowledge is involved.
    if let (Value::Object(given), Ok(Value::Object(canonical))) =
        (&value, serde_json::to_value(spec))
    {
        for (name, params) in given {
            if let (Value::Object(given_params), Some(Value::Object(known))) =
                (params, canonical.get(name))
                && let Some(unknown) = given_params.keys().find(|key| !known.contains_key(*key))
            {
                let mut expected: Vec<&str> = known.keys().map(String::as_str).collect();
                expected.sort_unstable();
                return Err(HeadlessError::InvalidEffect {
                    index,
                    message: format!(
                        "unknown parameter `{unknown}` for effect `{name}` \
                         (expected: {})",
                        expected.join(", ")
                    ),
                });
            }
        }
    }
    Ok(ChainStep::Classical(spec))
}

/// The serde name of an effect (`"invert"`, `"gaussian_blur"`, ...), taken
/// from `EffectSpec`'s own serialization.
pub fn effect_name(spec: &EffectSpec) -> String {
    match serde_json::to_value(spec) {
        Ok(Value::String(name)) => name,
        Ok(Value::Object(map)) => map
            .keys()
            .next()
            .cloned()
            .unwrap_or_else(|| spec.label().to_owned()),
        _ => spec.label().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe_error(text: &str) -> String {
        match parse_recipe(text) {
            Err(HeadlessError::Recipe(message)) => message,
            other => panic!("expected recipe error for {text}, got {other:?}"),
        }
    }

    fn effect_error(text: &str) -> (usize, String) {
        match parse_recipe(text) {
            Err(HeadlessError::InvalidEffect { index, message }) => (index, message),
            other => panic!("expected effect error for {text}, got {other:?}"),
        }
    }

    #[test]
    fn parses_the_documented_example_in_order() {
        let chain = parse_recipe(
            r#"{
                "version": 1,
                "effects": [
                    "invert",
                    {"gaussian_blur": {"radius": 2.0}},
                    {"brightness_contrast": {"brightness": 0.05, "contrast": 0.1}}
                ]
            }"#,
        )
        .unwrap();
        assert_eq!(
            chain,
            vec![
                ChainStep::Classical(EffectSpec::Invert),
                ChainStep::Classical(EffectSpec::GaussianBlur { radius: 2.0 }),
                ChainStep::Classical(EffectSpec::BrightnessContrast {
                    brightness: 0.05,
                    contrast: 0.1
                }),
            ]
        );
    }

    #[test]
    fn every_effect_spec_round_trips_through_the_recipe_parser() {
        // The recipe format is exactly EffectSpec serde: whatever the core
        // serializes must be accepted back unchanged.
        let effects: Vec<Value> = EffectSpec::ALL
            .iter()
            .map(|spec| serde_json::to_value(spec).unwrap())
            .collect();
        let text = serde_json::json!({"version": 1, "effects": effects}).to_string();
        let chain = parse_recipe(&text).unwrap();
        assert_eq!(chain.len(), EffectSpec::ALL.len());
        for (parsed, original) in chain.iter().zip(EffectSpec::ALL.iter()) {
            let parsed = parsed.as_classical().expect("classical effect");
            assert_eq!(
                serde_json::to_value(parsed).unwrap(),
                serde_json::to_value(original).unwrap()
            );
        }
    }

    #[test]
    fn rejects_bad_versions_and_schema() {
        assert!(recipe_error(r#"{"version": 2, "effects": ["invert"]}"#).contains("version 2"));
        assert!(recipe_error(r#"{"version": "1", "effects": ["invert"]}"#).contains("version"));
        assert!(recipe_error(r#"{"effects": ["invert"]}"#).contains("missing field `version`"));
        assert!(recipe_error(r#"{"version": 1}"#).contains("effects"));
        assert!(
            recipe_error(r#"{"version": 1, "effects": ["invert"], "extra": true}"#)
                .contains("unknown field")
        );
        assert!(recipe_error(r#"{"version": 1, "effects": []}"#).contains("at least one"));
        assert!(recipe_error(r#"["invert"]"#).contains("JSON object"));
        assert!(recipe_error(r#"{"version": 1, "effects": ["invert"],"#).contains("malformed"));
        assert!(recipe_error("").contains("malformed"));
    }

    #[test]
    fn rejects_invalid_effects_with_their_index() {
        let (index, message) = effect_error(r#"{"version": 1, "effects": ["invert", "nope"]}"#);
        assert_eq!(index, 1);
        assert!(message.contains("unknown variant"), "{message}");

        // Missing required parameter.
        let (index, message) =
            effect_error(r#"{"version": 1, "effects": [{"gaussian_blur": {}}]}"#);
        assert_eq!(index, 0);
        assert!(message.contains("missing field `radius`"), "{message}");

        // Wrong parameter type.
        let (_, message) =
            effect_error(r#"{"version": 1, "effects": [{"posterize": {"levels": "four"}}]}"#);
        assert!(message.contains("invalid type"), "{message}");

        // Typo in a parameter name is not silently ignored.
        let (_, message) = effect_error(
            r#"{"version": 1, "effects": [{"gaussian_blur": {"radius": 1.0, "radios": 2}}]}"#,
        );
        assert!(message.contains("unknown parameter `radios`"), "{message}");
        assert!(message.contains("radius"), "{message}");
    }

    #[test]
    fn non_finite_numbers_follow_serde_and_sanitized() {
        // JSON has no NaN/Infinity literals: they are syntax errors.
        assert!(
            recipe_error(r#"{"version": 1, "effects": [{"gaussian_blur": {"radius": NaN}}]}"#)
                .contains("malformed")
        );
        assert!(
            recipe_error(r#"{"version": 1, "effects": [{"gaussian_blur": {"radius": Infinity}}]}"#)
                .contains("malformed")
        );
        // A finite JSON number beyond f32 range becomes ±inf in the f32 field
        // (serde's f64 -> f32 cast) and is then clamped by `sanitized()`
        // exactly like the editor clamps it.
        let chain = parse_recipe(
            r#"{"version": 1, "effects": [{"brightness_contrast": {"brightness": 1e39, "contrast": -1e39}}]}"#,
        )
        .unwrap();
        let spec = *chain[0].as_classical().unwrap();
        assert_eq!(
            spec,
            EffectSpec::BrightnessContrast {
                brightness: f32::INFINITY,
                contrast: f32::NEG_INFINITY
            }
        );
        assert_eq!(
            spec.sanitized(),
            EffectSpec::BrightnessContrast {
                brightness: f32::INFINITY,
                contrast: f32::NEG_INFINITY
            }
            .sanitized()
        );
        assert_eq!(
            spec.sanitized(),
            EffectSpec::BrightnessContrast {
                brightness: 1.0,
                contrast: -1.0
            }
        );
    }

    #[test]
    fn inline_effects_parse_in_order_and_hint_shell_quoting() {
        let chain = parse_inline_effects(&[
            "\"invert\"".to_owned(),
            "{\"gaussian_blur\":{\"radius\":2.0}}".to_owned(),
        ])
        .unwrap();
        assert_eq!(
            chain,
            vec![
                ChainStep::Classical(EffectSpec::Invert),
                ChainStep::Classical(EffectSpec::GaussianBlur { radius: 2.0 }),
            ]
        );
        match parse_inline_effects(&["\"invert\"".to_owned(), "invert".to_owned()]) {
            Err(HeadlessError::InvalidEffect { index, message }) => {
                assert_eq!(index, 1);
                assert!(message.contains("--effect '\"invert\"'"), "{message}");
            }
            other => panic!("expected effect error, got {other:?}"),
        }
        assert!(matches!(
            parse_inline_effects(&["{\"gaussian_blur\":{}}".to_owned()]),
            Err(HeadlessError::InvalidEffect { index: 0, .. })
        ));
    }

    #[test]
    fn parses_all_ai_effects_and_mixed_chains() {
        let chain = parse_recipe(
            r#"{
                "version": 1,
                "effects": [
                    "invert",
                    {"ai": {"effect": "upscale", "model": "realesrgan-x4v3", "params": {"scale": 4}}},
                    {"ai": {"effect": "inpaint", "model": "lama", "params": {"mask": "erase.png"}}},
                    {"ai": {"effect": "matte"}},
                    {"ai": {"effect": "colorize", "params": {"color_strength": 1.2, "original_blend": 0.1, "neutralize_cast": true}}},
                    {"ai": {"effect": "reference_colorize", "params": {"reference": "ref.png"}}},
                    {"ai": {"effect": "segment", "params": {"points": [{"x": 10, "y": 20, "foreground": true}, [30, 40, false]]}}},
                    {"ai": {"effect": "lineart"}},
                    {"ai": {"effect": "depth", "params": {"bokeh": true, "depth_blur": 12.0, "focus": 0.4}}},
                    {"ai": {"effect": "deblur"}},
                    {"ai": {"effect": "face_restore", "params": {"blend": 0.75}}},
                    {"ai": {"effect": "interpolate", "params": {"input2": "frame2.png", "timestep": 0.25}}}
                ]
            }"#,
        )
        .unwrap();
        assert_eq!(chain.len(), 12);
        assert!(chain[0].as_classical().is_some());
        for step in &chain[1..] {
            assert!(step.as_ai().is_some());
        }
    }

    #[test]
    fn rejects_unknown_ai_effect_and_lists_valid_names() {
        let (index, msg) =
            effect_error(r#"{"version": 1, "effects": [{"ai": {"effect": "magic_wand"}}]}"#);
        assert_eq!(index, 0);
        assert!(msg.contains("unknown AI effect `magic_wand`"), "{msg}");
        for valid in crate::ai::ALL_AI_EFFECT_NAMES {
            assert!(msg.contains(valid), "error should list `{valid}`: {msg}");
        }
    }

    #[test]
    fn rejects_missing_required_ai_params_and_unknown_fields() {
        // segment missing points
        let (_, msg) =
            effect_error(r#"{"version": 1, "effects": [{"ai": {"effect": "segment"}}]}"#);
        assert!(msg.contains("segment") && msg.contains("points"), "{msg}");

        // segment empty points
        let (_, msg) = effect_error(
            r#"{"version": 1, "effects": [{"ai": {"effect": "segment", "params": {"points": []}}}]}"#,
        );
        assert!(msg.contains("segment") && msg.contains("points"), "{msg}");

        // interpolate missing input2
        let (_, msg) =
            effect_error(r#"{"version": 1, "effects": [{"ai": {"effect": "interpolate"}}]}"#);
        assert!(
            msg.contains("interpolate") && msg.contains("input2"),
            "{msg}"
        );

        // reference_colorize missing reference
        let (_, msg) = effect_error(
            r#"{"version": 1, "effects": [{"ai": {"effect": "reference_colorize"}}]}"#,
        );
        assert!(
            msg.contains("reference_colorize") && msg.contains("reference"),
            "{msg}"
        );

        // upscale invalid scale
        let (_, msg) = effect_error(
            r#"{"version": 1, "effects": [{"ai": {"effect": "upscale", "params": {"scale": 3}}}]}"#,
        );
        assert!(msg.contains("upscale") && msg.contains("2 or 4"), "{msg}");

        // unknown field inside ai wrapper
        let (_, msg) = effect_error(
            r#"{"version": 1, "effects": [{"ai": {"effect": "deblur", "extra": 1}}]}"#,
        );
        assert!(msg.contains("unknown field"), "{msg}");

        // unknown field alongside ai key
        let (_, msg) = effect_error(
            r#"{"version": 1, "effects": [{"ai": {"effect": "deblur"}, "extra": 1}]}"#,
        );
        assert!(msg.contains("unknown field"), "{msg}");

        // unknown field inside params
        let (_, msg) = effect_error(
            r#"{"version": 1, "effects": [{"ai": {"effect": "deblur", "params": {"foo": 1}}}]}"#,
        );
        assert!(msg.contains("unknown field"), "{msg}");

        // URL rejected in model
        let (_, msg) = effect_error(
            r#"{"version": 1, "effects": [{"ai": {"effect": "deblur", "model": "https://example.com/m.onnx"}}]}"#,
        );
        assert!(msg.contains("not a URL"), "{msg}");
    }

    #[test]
    fn docs_list_every_effect() {
        let docs = include_str!("../../../docs/HEADLESS.md");
        for spec in EffectSpec::ALL.iter() {
            let name = effect_name(spec);
            assert!(
                docs.contains(&format!("\"{name}\"")),
                "docs/HEADLESS.md does not list effect `{name}`"
            );
        }
    }

    #[test]
    fn effect_names_come_from_serde() {
        assert_eq!(effect_name(&EffectSpec::Invert), "invert");
        assert_eq!(
            effect_name(&EffectSpec::GaussianBlur { radius: 1.0 }),
            "gaussian_blur"
        );
    }

    #[test]
    fn parses_workchain_json_with_metadata_fields() {
        let wf = crate::workflow::Workflow {
            version: crate::workflow::WORKFLOW_VERSION,
            id: "anime_cutout".to_owned(),
            name: "Anime Cutout".to_owned(),
            description: "Saved from MCP -> Workchains".to_owned(),
            folder: None,
            effects: vec![
                serde_json::json!("invert"),
                serde_json::json!({"sharpen": {"amount": 0.5}}),
            ],
        };
        let text = serde_json::to_string_pretty(&wf).unwrap();
        let chain = parse_recipe(&text).unwrap();
        assert_eq!(chain.len(), 2);
        assert_eq!(chain[0], ChainStep::Classical(EffectSpec::Invert));
    }
}
