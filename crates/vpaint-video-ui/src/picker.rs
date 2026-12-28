//! `vpaint`-style built-in media file browser using pure `std::fs`.

use std::path::{Component, Path, PathBuf};

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, vec2};

use crate::theme::{
    ACCENT_PINK, AUDIO_WAVE, BG_FIELD, BG_PANEL, BG_TOOLBAR, CornerButton, SAKURA, TEXT_MUTED,
    TEXT_PRIMARY, UnderlineSelect, jp_heading, selectable_value, small_button,
};

const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "mov", "webm", "avi", "m4v", "wav", "mp3", "flac", "ogg", "png", "jpg", "jpeg",
    "webp",
];

const PICKER_DEFAULT_WIDTH: f32 = 920.0;
const PICKER_DEFAULT_HEIGHT: f32 = 580.0;
const PICKER_MIN_WIDTH: f32 = 640.0;
const PICKER_MIN_HEIGHT: f32 = 380.0;
const PICKER_SCREEN_MARGIN: f32 = 24.0;

/// Display mode for the center browser pane.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum BrowserView {
    #[default]
    List,
    Grid,
}

/// Quick-access directory entry in the left Places sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub label: String,
    pub path: PathBuf,
}

/// Single directory listing entry cached by [`MediaFilePicker`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub extension: String,
}

/// Built-in media file browser styled after `vpaint`'s picker dialog.
#[derive(Clone, Debug)]
pub struct MediaFilePicker {
    pub open: bool,
    pub current_dir: PathBuf,
    pub selected: Option<PathBuf>,
    pub path_input: String,
    pub filter: String,
    pub media_only: bool,
    pub show_hidden: bool,
    pub view: BrowserView,
    pub error: Option<String>,
    entries: Vec<BrowserEntry>,
    places: Vec<Place>,
}

impl Default for MediaFilePicker {
    fn default() -> Self {
        let initial_dir = std::env::current_dir()
            .ok()
            .filter(|p| p.is_dir())
            .or_else(home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        let path_input = initial_dir.to_string_lossy().into_owned();
        let places = discover_places();
        let mut picker = Self {
            open: false,
            current_dir: initial_dir,
            selected: None,
            path_input,
            filter: String::new(),
            media_only: true,
            show_hidden: false,
            view: BrowserView::List,
            error: None,
            entries: Vec::new(),
            places,
        };
        picker.refresh();
        picker
    }
}

impl MediaFilePicker {
    /// Opens the picker at its current directory and refreshes entries.
    pub fn open(&mut self) {
        self.open = true;
        self.places = discover_places();
        if self.path_input.trim().is_empty() {
            self.path_input = self.current_dir.to_string_lossy().into_owned();
        }
        self.refresh();
    }

    /// Opens the picker navigated to `dir`.
    pub fn open_at(&mut self, dir: PathBuf) {
        self.open = true;
        self.places = discover_places();
        self.navigate(dir);
    }

    /// Closes the picker without emitting a selection.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// Changes directory, clears the active selection, updates `path_input`, and refreshes.
    pub fn navigate(&mut self, dir: PathBuf) {
        self.current_dir = dir;
        self.selected = None;
        self.path_input = self.current_dir.to_string_lossy().into_owned();
        self.refresh();
    }

    /// Re-reads `self.current_dir` from disk using `std::fs` and applies current filters.
    pub fn refresh(&mut self) {
        self.entries.clear();
        self.error = None;

        let read_dir = match std::fs::read_dir(&self.current_dir) {
            Ok(iter) => iter,
            Err(err) => {
                self.error = Some(format!("Cannot read directory: {err}"));
                return;
            }
        };

        let needle = self.filter.trim().to_ascii_lowercase();
        let mut entries = Vec::new();
        for item in read_dir.flatten() {
            let file_name = item.file_name().to_string_lossy().into_owned();
            if !self.show_hidden && file_name.starts_with('.') {
                continue;
            }
            let path = item.path();
            let meta = item.metadata().ok();
            let is_dir = meta.as_ref().is_some_and(std::fs::Metadata::is_dir);
            let size = if is_dir {
                0
            } else {
                meta.as_ref().map_or(0, std::fs::Metadata::len)
            };
            let extension = if is_dir {
                String::new()
            } else {
                extension_of(&path)
            };

            if !is_dir && self.media_only && !is_supported_extension_str(&extension) {
                continue;
            }
            if !needle.is_empty() && !file_name.to_ascii_lowercase().contains(&needle) {
                continue;
            }

            entries.push(BrowserEntry {
                name: file_name,
                path,
                is_dir,
                size,
                extension,
            });
        }

        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                })
                .then_with(|| a.name.cmp(&b.name))
        });
        self.entries = entries;
    }

    /// Returns the currently visible sorted entries.
    pub fn entries(&self) -> &[BrowserEntry] {
        &self.entries
    }

    /// Returns the discovered quick-access sidebar places.
    pub fn places(&self) -> &[Place] {
        &self.places
    }

    /// Renders the centered file browser window. Returns `Some(path)` when the user confirms a file.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<PathBuf> {
        if !self.open {
            return None;
        }

        let screen = ctx.screen_rect().size();
        let max_w = if screen.x.is_finite() && screen.x > PICKER_SCREEN_MARGIN + 64.0 {
            screen.x - PICKER_SCREEN_MARGIN
        } else {
            PICKER_DEFAULT_WIDTH
        };
        let max_h = if screen.y.is_finite() && screen.y > PICKER_SCREEN_MARGIN + 64.0 {
            screen.y - PICKER_SCREEN_MARGIN
        } else {
            PICKER_DEFAULT_HEIGHT
        };
        let min_w = PICKER_MIN_WIDTH.min(max_w);
        let min_h = PICKER_MIN_HEIGHT.min(max_h);
        let default_size = vec2(
            PICKER_DEFAULT_WIDTH.clamp(min_w, max_w),
            PICKER_DEFAULT_HEIGHT.clamp(min_h, max_h),
        );

        let mut window_open = self.open;
        let mut navigate_to: Option<PathBuf> = None;
        let mut confirmed_file: Option<PathBuf> = None;
        let mut do_refresh = false;
        let mut do_cancel = false;
        let mut do_confirm = false;

        let path_input_id = egui::Id::new("vpaint_video_picker_path_input");

        egui::Window::new("Import Media  取り込み")
            .id(egui::Id::new("vpaint_video_media_picker"))
            .open(&mut window_open)
            .collapsible(false)
            .resizable(true)
            .min_size(vec2(min_w, min_h))
            .max_size(vec2(max_w, max_h))
            .default_size(default_size)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .frame(
                egui::Frame::window(ctx.style().as_ref())
                    .fill(BG_PANEL)
                    .corner_radius(CornerRadius::same(8))
                    .stroke(Stroke::NONE)
                    .inner_margin(egui::Margin::same(12)),
            )
            .show(ctx, |ui| {
                ui.set_clip_rect(ui.max_rect());

                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    do_cancel = true;
                }

                // Bottom bar drawn first via bottom_up so center columns fill remaining height.
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.horizontal(|ui| {
                        let edit_w = (ui.available_width() - 176.0).max(120.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.path_input)
                                .id(path_input_id)
                                .hint_text("/path/to/media.mp4")
                                .desired_width(edit_w),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            do_confirm = true;
                        }

                        let import_enabled = !self.path_input.trim().is_empty();
                        if ui
                            .add_enabled(
                                import_enabled,
                                CornerButton::new("Import").min_width(78.0),
                            )
                            .clicked()
                        {
                            do_confirm = true;
                        }

                        if ui
                            .add(CornerButton::new("Cancel").min_width(78.0))
                            .clicked()
                        {
                            do_cancel = true;
                        }
                    });
                    ui.add_space(6.0);

                    if let Some(err) = &self.error {
                        ui.label(
                            egui::RichText::new(format!("⚠ {err}"))
                                .size(11.0)
                                .color(Color32::from_rgb(255, 96, 96)),
                        );
                    }

                    // Top-down main content.
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        // Top toolbar: Up, Refresh, Breadcrumbs, Filter, Media only, Hidden, List/Grid.
                        egui::Frame::new()
                            .fill(BG_TOOLBAR)
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(egui::Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    if small_button(ui, "↑")
                                        .on_hover_text("Parent directory")
                                        .clicked()
                                        && let Some(parent) = self.current_dir.parent()
                                    {
                                        navigate_to = Some(parent.to_path_buf());
                                    }
                                    if small_button(ui, "Refresh").clicked() {
                                        do_refresh = true;
                                    }

                                    ui.add_space(4.0);

                                    egui::ScrollArea::horizontal()
                                        .id_salt("vpaint_video_picker_breadcrumbs")
                                        .max_width((ui.available_width() * 0.65).max(120.0))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 3.0;
                                                let crumbs = breadcrumbs(&self.current_dir);
                                                for (idx, (label, path)) in
                                                    crumbs.iter().enumerate()
                                                {
                                                    if idx > 0 {
                                                        ui.label(
                                                            egui::RichText::new("/")
                                                                .size(11.0)
                                                                .color(TEXT_MUTED),
                                                        );
                                                    }
                                                    let is_last = idx + 1 == crumbs.len();
                                                    if is_last {
                                                        ui.label(
                                                            egui::RichText::new(label)
                                                                .size(11.0)
                                                                .color(ACCENT_PINK),
                                                        );
                                                    } else if ui
                                                        .link(
                                                            egui::RichText::new(label)
                                                                .size(11.0)
                                                                .color(TEXT_PRIMARY),
                                                        )
                                                        .clicked()
                                                    {
                                                        navigate_to = Some(path.clone());
                                                    }
                                                }
                                            });
                                        });
                                });

                                ui.add_space(4.0);

                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new("Filter:").size(11.0).color(TEXT_MUTED),
                                    );
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut self.filter)
                                                .hint_text("Search name…")
                                                .desired_width(180.0),
                                        )
                                        .changed()
                                    {
                                        do_refresh = true;
                                    }
                                    if small_button(ui, "×")
                                        .on_hover_text("Clear filter")
                                        .clicked()
                                        && !self.filter.is_empty()
                                    {
                                        self.filter.clear();
                                        do_refresh = true;
                                    }

                                    ui.add_space(6.0);

                                    if ui.checkbox(&mut self.media_only, "Media only").changed() {
                                        do_refresh = true;
                                    }
                                    if ui.checkbox(&mut self.show_hidden, "Hidden").changed() {
                                        do_refresh = true;
                                    }

                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            selectable_value(
                                                ui,
                                                &mut self.view,
                                                BrowserView::Grid,
                                                "Grid",
                                            );
                                            selectable_value(
                                                ui,
                                                &mut self.view,
                                                BrowserView::List,
                                                "List",
                                            );
                                        },
                                    );
                                });
                            });

                        ui.add_space(8.0);

                        // 3-column body: Places sidebar | Center Browser | Info pane.
                        let body_h = ui.available_height().max(120.0);
                        let total_w = ui.available_width().max(480.0);
                        let places_w = 152.0;
                        let info_w = 212.0;
                        let center_w = (total_w - places_w - info_w - 20.0).max(160.0);

                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;

                            // Left Places sidebar (`BG_TOOLBAR`).
                            egui::Frame::new()
                                .fill(BG_TOOLBAR)
                                .corner_radius(CornerRadius::same(7))
                                .inner_margin(egui::Margin::same(8))
                                .show(ui, |ui| {
                                    ui.set_width(places_w - 16.0);
                                    ui.set_min_height((body_h - 16.0).max(80.0));
                                    jp_heading(ui, "PLACES", "場所");
                                    egui::ScrollArea::vertical()
                                        .id_salt("vpaint_video_picker_places")
                                        .max_height((body_h - 52.0).max(60.0))
                                        .show(ui, |ui| {
                                            for place in &self.places {
                                                let active = place.path == self.current_dir;
                                                if ui
                                                    .add(
                                                        UnderlineSelect::new(active, &place.label)
                                                            .min_width(ui.available_width()),
                                                    )
                                                    .clicked()
                                                {
                                                    navigate_to = Some(place.path.clone());
                                                }
                                            }
                                        });
                                });

                            // Center scrollable file browser (`BG_FIELD`, borderless).
                            egui::Frame::new()
                                .fill(BG_FIELD)
                                .corner_radius(CornerRadius::same(7))
                                .inner_margin(egui::Margin::same(8))
                                .show(ui, |ui| {
                                    ui.set_width(center_w - 16.0);
                                    ui.set_min_height((body_h - 16.0).max(80.0));

                                    egui::ScrollArea::vertical()
                                        .id_salt("vpaint_video_picker_entries")
                                        .max_height((body_h - 44.0).max(60.0))
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            if self.entries.is_empty() {
                                                ui.add_space(12.0);
                                                ui.label(
                                                    egui::RichText::new("(no matching entries)")
                                                        .size(11.0)
                                                        .color(TEXT_MUTED),
                                                );
                                                return;
                                            }

                                            match self.view {
                                                BrowserView::List => {
                                                    for entry in &self.entries {
                                                        let selected = self.selected.as_ref()
                                                            == Some(&entry.path);
                                                        let resp =
                                                            draw_list_entry(ui, entry, selected);
                                                        if resp.double_clicked() {
                                                            if entry.is_dir {
                                                                navigate_to =
                                                                    Some(entry.path.clone());
                                                            } else {
                                                                confirmed_file =
                                                                    Some(entry.path.clone());
                                                            }
                                                        } else if resp.clicked() {
                                                            self.selected =
                                                                Some(entry.path.clone());
                                                            self.path_input = entry
                                                                .path
                                                                .to_string_lossy()
                                                                .into_owned();
                                                        }
                                                    }
                                                }
                                                BrowserView::Grid => {
                                                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                                                    ui.horizontal_wrapped(|ui| {
                                                        for entry in &self.entries {
                                                            let selected = self.selected.as_ref()
                                                                == Some(&entry.path);
                                                            let resp = draw_grid_entry(
                                                                ui, entry, selected,
                                                            );
                                                            if resp.double_clicked() {
                                                                if entry.is_dir {
                                                                    navigate_to =
                                                                        Some(entry.path.clone());
                                                                } else {
                                                                    confirmed_file =
                                                                        Some(entry.path.clone());
                                                                }
                                                            } else if resp.clicked() {
                                                                self.selected =
                                                                    Some(entry.path.clone());
                                                                self.path_input = entry
                                                                    .path
                                                                    .to_string_lossy()
                                                                    .into_owned();
                                                            }
                                                        }
                                                    });
                                                }
                                            }
                                        });

                                    ui.add_space(2.0);
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} entries",
                                            self.entries.len()
                                        ))
                                        .size(10.0)
                                        .color(TEXT_MUTED),
                                    );
                                });

                            // Right Info pane (`BG_TOOLBAR`).
                            egui::Frame::new()
                                .fill(BG_TOOLBAR)
                                .corner_radius(CornerRadius::same(7))
                                .inner_margin(egui::Margin::same(10))
                                .show(ui, |ui| {
                                    ui.set_width(info_w - 20.0);
                                    ui.set_min_height((body_h - 20.0).max(80.0));
                                    jp_heading(ui, "INFO", "情報");
                                    render_info_pane(ui, self.selected.as_deref(), &self.entries);
                                });
                        });
                    });
                });
            });

        if do_confirm && confirmed_file.is_none() {
            let trimmed = self.path_input.trim();
            if !trimmed.is_empty() {
                let candidate = PathBuf::from(trimmed);
                let resolved = if candidate.is_absolute() {
                    candidate
                } else {
                    self.current_dir.join(candidate)
                };
                if resolved.is_dir() {
                    navigate_to = Some(resolved);
                } else {
                    confirmed_file = Some(resolved);
                }
            }
        }

        if let Some(dir) = navigate_to {
            self.navigate(dir);
        } else if do_refresh {
            self.refresh();
        }

        if let Some(path) = confirmed_file {
            self.open = false;
            return Some(path);
        }

        if do_cancel || !window_open {
            self.open = false;
        }
        None
    }
}

fn draw_list_entry(ui: &mut egui::Ui, entry: &BrowserEntry, selected: bool) -> egui::Response {
    let width = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 25.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let painter = ui.painter();
        let radius = CornerRadius::same(5);
        let bg = if selected {
            Color32::from_white_alpha(22)
        } else if hovered {
            Color32::from_white_alpha(12)
        } else {
            Color32::TRANSPARENT
        };
        painter.rect_filled(rect, radius, bg);

        let (badge, badge_color) = entry_badge(entry);
        let badge_rect = Rect::from_center_size(
            Pos2::new(rect.left() + 22.0, rect.center().y),
            vec2(36.0, 15.0),
        );
        painter.rect_filled(badge_rect, 3.0, badge_color.linear_multiply(0.22));
        painter.text(
            badge_rect.center(),
            Align2::CENTER_CENTER,
            badge,
            FontId::monospace(8.5),
            badge_color,
        );

        let name_x = badge_rect.right() + 8.0;
        let max_name_w = (rect.right() - name_x - 66.0).max(40.0);
        let max_chars = (max_name_w / 6.5).floor().max(8.0) as usize;
        let display_name = if entry.is_dir {
            format!("{}/", entry.name)
        } else {
            entry.name.clone()
        };
        painter.text(
            Pos2::new(name_x, rect.center().y),
            Align2::LEFT_CENTER,
            truncate_chars(&display_name, max_chars),
            FontId::proportional(11.0),
            if selected {
                ACCENT_PINK
            } else if entry.is_dir {
                SAKURA
            } else {
                TEXT_PRIMARY
            },
        );

        if !entry.is_dir {
            painter.text(
                Pos2::new(rect.right() - 8.0, rect.center().y),
                Align2::RIGHT_CENTER,
                format_bytes(entry.size),
                FontId::monospace(9.5),
                TEXT_MUTED,
            );
        }
    }
    response.on_hover_text(&entry.name)
}

fn draw_grid_entry(ui: &mut egui::Ui, entry: &BrowserEntry, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(104.0, 82.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let radius = CornerRadius::same(7);
        let bg = if selected {
            Color32::from_white_alpha(22)
        } else if response.hovered() {
            Color32::from_white_alpha(14)
        } else {
            BG_PANEL
        };
        painter.rect_filled(rect, radius, bg);
        if selected {
            painter.rect_stroke(
                rect,
                radius,
                Stroke::new(1.5_f32, ACCENT_PINK),
                egui::StrokeKind::Inside,
            );
        }

        let (badge, badge_color) = entry_badge(entry);
        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.center().x, rect.top() + 28.0),
            vec2(52.0, 26.0),
        );
        painter.rect_filled(icon_rect, 4.0, badge_color.linear_multiply(0.22));
        painter.text(
            icon_rect.center(),
            Align2::CENTER_CENTER,
            badge,
            FontId::monospace(10.0),
            badge_color,
        );

        painter.text(
            Pos2::new(rect.center().x, rect.bottom() - 22.0),
            Align2::CENTER_CENTER,
            truncate_chars(&entry.name, 13),
            FontId::proportional(10.0),
            if selected { ACCENT_PINK } else { TEXT_PRIMARY },
        );

        let sub = if entry.is_dir {
            "Folder".to_owned()
        } else {
            format_bytes(entry.size)
        };
        painter.text(
            Pos2::new(rect.center().x, rect.bottom() - 9.0),
            Align2::CENTER_CENTER,
            sub,
            FontId::monospace(8.5),
            TEXT_MUTED,
        );
    }
    response.on_hover_text(&entry.name)
}

fn render_info_pane(ui: &mut egui::Ui, selected: Option<&Path>, entries: &[BrowserEntry]) {
    let Some(sel_path) = selected else {
        ui.label(
            egui::RichText::new("Select a file or folder to inspect details.")
                .size(10.5)
                .color(TEXT_MUTED),
        );
        ui.add_space(10.0);
        ui.label(
            egui::RichText::new(
                "Double-click a folder to open it, or double-click a media file to import.",
            )
            .size(10.0)
            .color(TEXT_MUTED),
        );
        return;
    };

    let entry = entries.iter().find(|e| e.path == sel_path);
    let name = sel_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| sel_path.display().to_string());
    let is_dir = entry.map_or_else(|| sel_path.is_dir(), |e| e.is_dir);
    let size = entry.map_or(0, |e| e.size);
    let ext = entry.map(|e| e.extension.as_str()).unwrap_or("");
    let kind_text = if is_dir {
        "Directory"
    } else if is_video_ext(ext) {
        "Video"
    } else if is_audio_ext(ext) {
        "Audio"
    } else if is_image_ext(ext) {
        "Image"
    } else {
        "File"
    };

    ui.label(
        egui::RichText::new(truncate_chars(&name, 26))
            .size(11.5)
            .strong()
            .color(TEXT_PRIMARY),
    )
    .on_hover_text(&name);
    ui.add_space(6.0);

    ui.label(egui::RichText::new("Type").size(10.0).color(TEXT_MUTED));
    ui.label(
        egui::RichText::new(kind_text)
            .size(10.5)
            .color(if is_dir || is_video_ext(ext) {
                ACCENT_PINK
            } else if is_audio_ext(ext) {
                AUDIO_WAVE
            } else {
                TEXT_PRIMARY
            }),
    );
    ui.add_space(4.0);

    if !is_dir {
        ui.label(egui::RichText::new("Size").size(10.0).color(TEXT_MUTED));
        ui.label(
            egui::RichText::new(format_bytes(size))
                .size(10.5)
                .monospace()
                .color(TEXT_PRIMARY),
        );
        ui.add_space(4.0);
    }

    ui.label(egui::RichText::new("Path").size(10.0).color(TEXT_MUTED));
    ui.label(
        egui::RichText::new(sel_path.display().to_string())
            .size(9.5)
            .monospace()
            .color(TEXT_MUTED),
    );
    ui.add_space(10.0);

    let hint = if is_dir {
        "Double-click to open folder."
    } else {
        "Double-click or press Enter to import."
    };
    ui.label(egui::RichText::new(hint).size(10.0).color(SAKURA));
}

fn entry_badge(entry: &BrowserEntry) -> (&'static str, Color32) {
    if entry.is_dir {
        ("[DIR]", SAKURA)
    } else if is_video_ext(&entry.extension) {
        ("VID", ACCENT_PINK)
    } else if is_audio_ext(&entry.extension) {
        ("AUD", AUDIO_WAVE)
    } else if is_image_ext(&entry.extension) {
        ("IMG", SAKURA)
    } else {
        ("FILE", TEXT_MUTED)
    }
}

/// Returns whether `path` has a supported video, audio, or image extension.
pub fn is_media_extension(path: &Path) -> bool {
    is_supported_extension_str(&extension_of(path))
}

fn is_supported_extension_str(ext: &str) -> bool {
    MEDIA_EXTENSIONS.contains(&ext)
}

fn is_video_ext(ext: &str) -> bool {
    matches!(ext, "mp4" | "mkv" | "mov" | "webm" | "avi" | "m4v")
}

fn is_audio_ext(ext: &str) -> bool {
    matches!(ext, "wav" | "mp3" | "flac" | "ogg")
}

fn is_image_ext(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "webp")
}

fn extension_of(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn discover_places() -> Vec<Place> {
    let mut places = Vec::new();
    let mut push_unique = |label: &str, path: PathBuf| {
        if path.is_dir() && places.iter().all(|p: &Place| p.path != path) {
            places.push(Place {
                label: label.to_owned(),
                path,
            });
        }
    };

    if let Some(home) = home_dir() {
        push_unique("Home", home.clone());
        for (label, subdir) in [
            ("Desktop", "Desktop"),
            ("Documents", "Documents"),
            ("Downloads", "Downloads"),
            ("Videos", "Videos"),
            ("Pictures", "Pictures"),
        ] {
            push_unique(label, home.join(subdir));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        push_unique("Current", cwd);
    }
    push_unique("/", PathBuf::from("/"));
    places
}

fn breadcrumbs(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut parts = Vec::new();
    let mut acc = PathBuf::new();
    if dir.has_root() {
        acc.push(Component::RootDir);
        parts.push(("/".to_owned(), PathBuf::from("/")));
    }
    for comp in dir.components() {
        if let Component::Normal(name) = comp {
            acc.push(name);
            parts.push((name.to_string_lossy().into_owned(), acc.clone()));
        }
    }
    parts
}

/// Formats a byte count into a compact human-readable string (e.g. `12.4 MB`).
pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.1} GB", bytes as f64 / GIB)
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / MIB)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}
