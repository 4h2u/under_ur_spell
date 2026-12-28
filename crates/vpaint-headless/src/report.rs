//! Run report (`--report text|json`).

use std::fmt::Write as _;

use serde::Serialize;

/// One executed effect step.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct StepReport {
    pub index: usize,
    pub effect: String,
    /// `gpu`, `cpu`, `cpu-fallback`, or `ai-sidecar`.
    pub backend: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub millis: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_error: Option<String>,
}

/// Summary of a successful headless run.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Report {
    pub input: String,
    pub output: String,
    pub input_width: u32,
    pub input_height: u32,
    pub output_width: u32,
    pub output_height: u32,
    /// `--device` as requested (`auto`, `gpu`, `cpu`).
    pub device_requested: String,
    /// `gpu` when a headless GPU engine was used for the chain, else `cpu` (or `ai-sidecar`).
    pub device_used: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_adapter: Option<String>,
    /// Why `--device auto` ended up on the CPU, if it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_fallback_reason: Option<String>,
    pub effect_count: usize,
    pub steps: Vec<StepReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask: Option<String>,
    /// `alpha` or `luma` when a mask was used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask_source: Option<String>,
    pub total_millis: f64,
}

/// Formats an elapsed duration in milliseconds cleanly (`142 ms`, `12.4 ms`, or `1.23 s`).
pub fn format_duration(millis: f64) -> String {
    if millis >= 1000.0 {
        format!("{:.2} s", millis / 1000.0)
    } else if millis >= 100.0 {
        format!("{:.0} ms", millis)
    } else {
        format!("{:.1} ms", millis)
    }
}

impl Report {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_owned())
    }

    /// Concise one-line success summary printed to stderr on every successful
    /// run (both default mode and `--report json`).
    pub fn to_summary_line(&self) -> String {
        let dims =
            if self.input_width == self.output_width && self.input_height == self.output_height {
                format!("{}x{}", self.output_width, self.output_height)
            } else {
                format!(
                    "{}x{} -> {}x{}",
                    self.input_width, self.input_height, self.output_width, self.output_height
                )
            };
        let effect_word = if self.effect_count == 1 {
            "effect"
        } else {
            "effects"
        };
        format!(
            "vpaint: ok: {} -> {} ({dims}) | device: {} | {} {effect_word} | total: {}",
            self.input,
            self.output,
            self.device_used,
            self.effect_count,
            format_duration(self.total_millis),
        )
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "input : {} ({}x{})",
            self.input, self.input_width, self.input_height
        );
        let _ = writeln!(
            out,
            "output: {} ({}x{})",
            self.output, self.output_width, self.output_height
        );
        let _ = write!(
            out,
            "device: {} (requested {})",
            self.device_used, self.device_requested
        );
        if let Some(adapter) = &self.gpu_adapter {
            let _ = write!(out, " on {adapter}");
        }
        out.push('\n');
        if let Some(reason) = &self.gpu_fallback_reason {
            let _ = writeln!(out, "gpu fallback: {reason}");
        }
        if let Some(mask) = &self.mask {
            let _ = writeln!(
                out,
                "mask  : {mask} ({})",
                self.mask_source.as_deref().unwrap_or("?")
            );
        }
        let _ = writeln!(out, "effects: {}", self.effect_count);
        for step in &self.steps {
            let model_suffix = match &step.model {
                Some(model) => format!(" [{model}]"),
                None => String::new(),
            };
            let _ = writeln!(
                out,
                "  [{}] {:<24} {:<12} {:>9.2} ms{model_suffix}",
                step.index, step.effect, step.backend, step.millis
            );
        }
        let _ = writeln!(out, "total : {}", format_duration(self.total_millis));
        out
    }
}
