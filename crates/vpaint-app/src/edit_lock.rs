//! Unified GUI / AI / Live-MCP edit lock.
//!
//! Coordinates document-mutating operations across the three actors that can
//! touch a document:
//! 1. The human user via interactive canvas/dialog edits (`EditLock::LiveEffectPreview`,
//!    `EditLock::CanvasInteraction`, `EditLock::FloatingEdit`),
//! 2. Background AI jobs (`EditLock::AiSidecarJob`, `EditLock::AiColorizeJob`),
//! 3. Live MCP tool calls from an external AI agent.
//!
//! Every mutating Live MCP tool, every AI job start, and canvas/history
//! mutations on an AI-locked tab consult this single source of truth so no two
//! writers can race or silently overwrite each other's work.

use crate::app::EditorApp;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EditLock {
    /// An interactive live effect preview dialog is open in the GUI.
    LiveEffectPreview,
    /// The user is actively drawing or dragging on the canvas.
    CanvasInteraction,
    /// The user has an uncommitted floating paste, shape, or text edit.
    FloatingEdit,
    /// A background AI sidecar effect is running on `session_id`.
    AiSidecarJob { label: String, session_id: u64 },
    /// A background AI colorizer / DACoN job is running on `session_id`.
    AiColorizeJob { label: String, session_id: u64 },
}

impl EditLock {
    /// Human- and agent-readable explanation returned when Live MCP is blocked.
    pub(crate) fn mcp_rejection_message(&self) -> String {
        match self {
            Self::LiveEffectPreview => {
                "An interactive Effect Preview dialog is currently open in the GUI; retry after the user applies or cancels it.".to_owned()
            }
            Self::CanvasInteraction => {
                "The user is currently drawing or dragging on the canvas; retry once they finish.".to_owned()
            }
            Self::FloatingEdit => {
                "The user has an active floating paste, shape, or text edit; retry after they commit or cancel it.".to_owned()
            }
            Self::AiSidecarJob { label, .. } | Self::AiColorizeJob { label, .. } => format!(
                "An AI effect ({label}) is currently running on this document; retry after it finishes or is cancelled."
            ),
        }
    }

    /// Explanation shown in the GUI when starting a new AI job is blocked.
    pub(crate) fn ai_start_rejection_message(&self) -> String {
        match self {
            Self::LiveEffectPreview => {
                "Apply or cancel the open Effect Preview dialog before starting an AI effect."
                    .to_owned()
            }
            Self::CanvasInteraction => {
                "Finish the current canvas stroke or drag before starting an AI effect.".to_owned()
            }
            Self::FloatingEdit => {
                "Commit or cancel the active floating paste, shape, or text edit before starting an AI effect."
                    .to_owned()
            }
            Self::AiSidecarJob { label, .. } | Self::AiColorizeJob { label, .. } => format!(
                "Another AI effect ({label}) is already running. Wait for it to finish or cancel it first."
            ),
        }
    }
}

impl EditorApp {
    /// Returns the active interactive GUI edit lock, if any.
    pub(crate) fn active_gui_lock(&self) -> Option<EditLock> {
        if self.live_effect_preview.is_some() || self.workchain_live_preview.is_some() {
            return Some(EditLock::LiveEffectPreview);
        }
        if self.stroke.is_some()
            || self.drag.is_some()
            || self.clone_stroke.is_some()
            || self.recolor_stroke.is_some()
            || self.pencil_last.is_some()
        {
            return Some(EditLock::CanvasInteraction);
        }
        if self.paste_transform.is_some() || self.floating_shape.is_some() || self.show_text_dialog
        {
            return Some(EditLock::FloatingEdit);
        }
        None
    }

    /// Returns the active background AI job lock (sidecar or colorizer), if any.
    pub(crate) fn active_ai_job_lock(&self) -> Option<EditLock> {
        if let Some(job) = &self.ai_sidecar_job {
            return Some(EditLock::AiSidecarJob {
                label: job.label.clone(),
                session_id: job.target.session_id,
            });
        }
        if self.ai_job.is_some() {
            return Some(EditLock::AiColorizeJob {
                label: self.ai_colorize_job_label.clone(),
                session_id: self.ai_target_session_id,
            });
        }
        None
    }

    /// Returns `true` if any background AI job (sidecar or colorizer) is running.
    pub(crate) fn is_ai_job_running(&self) -> bool {
        self.ai_sidecar_job.is_some() || self.ai_job.is_some()
    }

    /// Returns the running AI job's label if it locks the currently active tab.
    pub(crate) fn active_ai_lock_on_current_session(&self) -> Option<String> {
        match self.active_ai_job_lock() {
            Some(EditLock::AiSidecarJob { label, session_id })
            | Some(EditLock::AiColorizeJob { label, session_id })
                if session_id == self.active_session_id =>
            {
                Some(label)
            }
            _ => None,
        }
    }

    /// Returns `true` if a background AI job is targeting `session_id`.
    pub(crate) fn is_session_locked_by_ai(&self, session_id: u64) -> bool {
        matches!(
            self.active_ai_job_lock(),
            Some(EditLock::AiSidecarJob { session_id: s, .. })
                | Some(EditLock::AiColorizeJob { session_id: s, .. })
                if s == session_id
        )
    }

    /// Guard for all mutating Live MCP tool calls.
    pub(crate) fn ensure_can_mutate_via_mcp(&self) -> Result<(), String> {
        if let Some(lock) = self.active_gui_lock() {
            return Err(lock.mcp_rejection_message());
        }
        if let Some(lock) = self.active_ai_job_lock() {
            let targets_active = match &lock {
                EditLock::AiSidecarJob { session_id, .. }
                | EditLock::AiColorizeJob { session_id, .. } => {
                    *session_id == self.active_session_id
                }
                _ => false,
            };
            if targets_active {
                return Err(lock.mcp_rejection_message());
            }
        }
        Ok(())
    }

    /// Guard before spawning any background AI job (sidecar or colorizer).
    pub(crate) fn ensure_can_start_ai_job(&self) -> Result<(), String> {
        if let Some(lock) = self.active_ai_job_lock() {
            return Err(lock.ai_start_rejection_message());
        }
        if let Some(lock) = self.active_gui_lock() {
            return Err(lock.ai_start_rejection_message());
        }
        Ok(())
    }

    /// Requests cancellation of whichever background AI job is currently active.
    pub(crate) fn cancel_active_ai_job(&mut self) {
        if let Some(job) = &self.ai_sidecar_job {
            job.cancel();
            self.status = format!("Cancelling {}…", job.label);
        } else if let Some(job) = &self.ai_job {
            job.cancel();
            self.ai_colorize_status = format!("Cancelling {}…", self.ai_colorize_job_label);
            self.status = self.ai_colorize_status.clone();
        }
    }

    /// Cancels any background AI job targeting `session_id` (for example when
    /// that tab is closed).
    pub(crate) fn cancel_ai_jobs_for_session(&mut self, session_id: u64) {
        if let Some(job) = &self.ai_sidecar_job
            && job.target.session_id == session_id
        {
            job.cancel();
        }
        if let Some(job) = &self.ai_job
            && self.ai_target_session_id == session_id
        {
            job.cancel();
        }
    }
}
