//! eframe/egui desktop reviewer: one 900x600 window with a recent-bundles
//! sidebar, verification/validation checklist, leak + duplicate findings,
//! semantic preview, action distribution bars and decision controls.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use anyhow::Result;
use eframe::egui;

use crate::brand;
use crate::bundle::{CheckStatus, Limits};
use crate::ledger::{self, Decision, DecisionRequest, LedgerEntry, ReviewState};
use crate::scan::{self, Eligibility, ScanOutcome};
use crate::validate::MAX_LINE_BYTES;
use crate::view::{PreviewFrame, ENTITY_PALETTE, MISS_RGB, VIEW_H, VIEW_W};

fn c_pass() -> egui::Color32 {
    egui::Color32::from_rgb(96, 200, 128)
}
fn c_fail() -> egui::Color32 {
    egui::Color32::from_rgb(235, 96, 96)
}
fn c_warn() -> egui::Color32 {
    egui::Color32::from_rgb(232, 190, 88)
}
fn c_info() -> egui::Color32 {
    egui::Color32::from_rgb(130, 170, 220)
}

fn status_color(s: CheckStatus) -> egui::Color32 {
    match s {
        CheckStatus::Pass => c_pass(),
        CheckStatus::Fail => c_fail(),
        CheckStatus::Warn => c_warn(),
        CheckStatus::Info => c_info(),
    }
}

fn status_tag(s: CheckStatus) -> &'static str {
    match s {
        CheckStatus::Pass => "PASS",
        CheckStatus::Fail => "FAIL",
        CheckStatus::Warn => "WARN",
        CheckStatus::Info => "INFO",
    }
}

fn decision_color(d: Decision) -> egui::Color32 {
    match d {
        Decision::Accepted => c_pass(),
        Decision::Rejected => c_fail(),
        Decision::NeedsFollowup => c_warn(),
        Decision::Pending => c_info(),
    }
}

fn truncate_mid(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let keep = max.saturating_sub(1) / 2;
    let head: String = s.chars().take(keep).collect();
    let tail: String = s.chars().skip(n.saturating_sub(keep)).collect();
    format!("{head}…{tail}")
}

fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let head: String = s.chars().take(max).collect();
        format!("{head}…")
    }
}

fn parse_tags(s: &str) -> Vec<String> {
    s.split(',')
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GroupChoice {
    None,
    Train,
    Eval,
}

impl GroupChoice {
    fn label(self) -> &'static str {
        match self {
            GroupChoice::None => "none",
            GroupChoice::Train => "train",
            GroupChoice::Eval => "eval",
        }
    }
    fn as_opt(self) -> Option<&'static str> {
        match self {
            GroupChoice::None => None,
            GroupChoice::Train => Some("train"),
            GroupChoice::Eval => Some("eval"),
        }
    }
    fn from_opt(g: Option<&str>) -> Self {
        match g {
            Some("train") => GroupChoice::Train,
            Some("eval") => GroupChoice::Eval,
            _ => GroupChoice::None,
        }
    }
}

type ScanMsg = Result<(ScanOutcome, ReviewState), String>;

pub struct ReviewerApp {
    state_dir: PathBuf,
    state: ReviewState,
    state_error: Option<String>,
    selected_key: Option<String>,
    outcome: Option<ScanOutcome>,
    frame_idx: usize,
    note: String,
    tags_text: String,
    group: GroupChoice,
    accept_copy: bool,
    message: Option<(bool, String)>,
    scanning: bool,
    scan_rx: Option<Receiver<ScanMsg>>,
}

impl ReviewerApp {
    pub fn new(_cc: &eframe::CreationContext<'_>, state_dir: PathBuf) -> Self {
        let (state, state_error) = match ReviewState::load(&state_dir) {
            Ok(s) => (s, None),
            Err(e) => (ReviewState::default(), Some(format!("{e:#}"))),
        };
        Self {
            state_dir,
            state,
            state_error,
            selected_key: None,
            outcome: None,
            frame_idx: 0,
            note: String::new(),
            tags_text: String::new(),
            group: GroupChoice::None,
            accept_copy: false,
            message: None,
            scanning: false,
            scan_rx: None,
        }
    }

    fn load_note_fields(&mut self, key: &str) {
        if let Some(e) = self.state.entries.get(key) {
            self.note = e.note.clone();
            self.tags_text = e.tags.join(", ");
            self.group = GroupChoice::from_opt(e.group.as_deref());
        } else {
            self.note.clear();
            self.tags_text.clear();
            self.group = GroupChoice::None;
        }
    }

    fn start_scan(&mut self, source: PathBuf, ctx: &egui::Context) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        self.message = None;
        // Drop any previous outcome so decisions cannot run against a stale
        // scan while this one is in flight or if it fails.
        self.outcome = None;
        let (tx, rx) = mpsc::channel::<ScanMsg>();
        let ctx2 = ctx.clone();
        let sd = self.state_dir.clone();
        std::thread::spawn(move || {
            let res = scan::scan_and_reload(&source, &sd).map_err(|e| format!("{e:#}"));
            let _ = tx.send(res);
            ctx2.request_repaint();
        });
        self.scan_rx = Some(rx);
    }

    fn poll_scan(&mut self) {
        let Some(rx) = &self.scan_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok((outcome, state))) => {
                self.scan_rx = None;
                self.scanning = false;
                self.selected_key = Some(outcome.report.entry_key.clone());
                self.frame_idx = 0;
                self.state = state;
                self.state_error = None;
                self.accept_copy = false;
                self.load_note_fields(&outcome.report.entry_key);
                let eligible = outcome.report.eligibility.accept_eligible;
                self.message = Some((
                    eligible,
                    if eligible {
                        "Scan complete: ready to accept.".to_string()
                    } else {
                        format!(
                            "Scan complete: blocked ({} reason(s)).",
                            outcome.report.eligibility.blockers.len()
                        )
                    },
                ));
                self.outcome = Some(outcome);
            }
            Ok(Err(e)) => {
                self.scan_rx = None;
                self.scanning = false;
                self.outcome = None;
                self.message = Some((false, format!("Scan failed: {e}")));
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.scan_rx = None;
                self.scanning = false;
                self.outcome = None;
                self.message = Some((
                    false,
                    "Scan stopped unexpectedly (worker disconnected); no fresh scan is loaded."
                        .to_string(),
                ));
            }
        }
    }

    fn select_entry(&mut self, key: &str) {
        if self.selected_key.as_deref() == Some(key) {
            return;
        }
        self.selected_key = Some(key.to_string());
        if self
            .outcome
            .as_ref()
            .map(|o| o.report.entry_key != key)
            .unwrap_or(false)
        {
            self.outcome = None;
        }
        self.frame_idx = 0;
        self.message = None;
        self.accept_copy = false;
        self.load_note_fields(key);
    }

    fn reload_ledger(&mut self) {
        // A reloaded ledger may change duplicate/leakage context, so require a
        // fresh scan before decisions are enabled again.
        self.outcome = None;
        match ReviewState::load(&self.state_dir) {
            Ok(s) => {
                self.state = s;
                self.state_error = None;
                self.frame_idx = 0;
                if let Some(k) = self.selected_key.clone() {
                    self.load_note_fields(&k);
                }
                self.message = None;
            }
            Err(e) => self.state_error = Some(format!("{e:#}")),
        }
    }

    fn record_decision(&mut self, decision: Decision) {
        if self.scanning {
            self.message = Some((false, "Please wait for the scan to finish.".to_string()));
            return;
        }
        if let Some(err) = &self.state_error {
            self.message = Some((false, format!("Ledger error: {err}")));
            return;
        }
        let Some(key) = self.selected_key.clone() else {
            return;
        };
        let Some(outcome) = &self.outcome else {
            self.message = Some((
                false,
                "No fresh scan is loaded; re-scan the source before deciding.".to_string(),
            ));
            return;
        };
        if outcome.report.entry_key != key {
            return;
        }
        let eligibility: Eligibility = outcome.report.eligibility.clone();
        let req = DecisionRequest {
            decision,
            note: Some(self.note.as_str()),
            tags: Some(parse_tags(&self.tags_text)),
            group: Some(self.group.as_opt()),
            accept_copy: self.accept_copy && decision == Decision::Accepted,
        };
        match ledger::decide(&self.state_dir, &key, &req, &eligibility) {
            Ok(done) => {
                self.state = done.state;
                self.load_note_fields(&key);
                let msg = if let Some(p) = &done.accepted_copy_path {
                    format!("Accepted; original copied to {}", p.display())
                } else if let Some(c) = self
                    .state
                    .entries
                    .get(&key)
                    .and_then(|e| e.accepted_copy.as_ref())
                {
                    format!(
                        "Decision recorded: {} (existing accepted copy: {})",
                        done.event.decision.label(),
                        c
                    )
                } else {
                    format!("Decision recorded: {}.", done.event.decision.label())
                };
                self.message = Some((true, msg));
            }
            Err(e) => self.message = Some((false, format!("{e:#}"))),
        }
    }

    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(brand::window_title()).strong().size(17.0));
                ui.separator();
                if ui
                    .add_enabled(!self.scanning, egui::Button::new("Open bundle ZIP…"))
                    .clicked()
                {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Ferncove bundle", &["zip"])
                        .set_title("Open contributor bundle ZIP")
                        .pick_file()
                    {
                        self.start_scan(path, ctx);
                    }
                }
                if ui
                    .add_enabled(!self.scanning, egui::Button::new("Open extracted folder…"))
                    .clicked()
                {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("Open extracted bundle folder")
                        .pick_folder()
                    {
                        self.start_scan(path, ctx);
                    }
                }
                if ui
                    .add_enabled(!self.scanning, egui::Button::new("Reload ledger"))
                    .clicked()
                {
                    self.reload_ledger();
                }
                if self.scanning {
                    ui.spinner();
                    ui.label("Scanning…");
                }
            });
            ui.small(format!(
                "State folder: {} · local only, never uploads · read-only on raw bundles",
                self.state_dir.display()
            ));
            if let Some(err) = &self.state_error {
                ui.colored_label(c_fail(), format!("Ledger error: {err}"));
            }
            ui.add_space(2.0);
        });
    }

    fn left_panel(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("recent_panel")
            .resizable(false)
            .exact_width(238.0)
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.label(egui::RichText::new("Recent bundles").strong());
                ui.small("Ledger: review-state.json + decisions.jsonl");
                ui.separator();
                let entries: Vec<&LedgerEntry> = self.state.sorted_entries();
                let selected = self.selected_key.clone();
                let mut select: Option<String> = None;
                let mut rescan: Option<PathBuf> = None;
                egui::ScrollArea::vertical()
                    .id_salt("recent_scroll")
                    .max_height(330.0)
                    .show(ui, |ui| {
                        if entries.is_empty() {
                            ui.small("No bundles reviewed yet. Open a bundle ZIP or extracted folder above.");
                        }
                        for e in &entries {
                            let is_sel = selected.as_deref() == Some(e.entry_key.as_str());
                            let name = Path::new(&e.source_path)
                                .file_name()
                                .and_then(|n| n.to_str())
                                .map(str::to_string)
                                .unwrap_or_else(|| e.source_path.clone());
                            if ui
                                .selectable_label(
                                    is_sel,
                                    format!(
                                        "{} · {}",
                                        truncate_mid(&name, 22),
                                        e.decision.label()
                                    ),
                                )
                                .clicked()
                            {
                                select = Some(e.entry_key.clone());
                            }
                            let elig = e
                                .stats
                                .as_ref()
                                .map(|s| if s.accept_eligible { "eligible" } else { "blocked" })
                                .unwrap_or("no scan");
                            let rows = e.stats.as_ref().map(|s| s.rows).unwrap_or(0);
                            let alerts = e
                                .stats
                                .as_ref()
                                .map(|s| s.quality_alerts)
                                .unwrap_or(0);
                            ui.horizontal(|ui| {
                                ui.add_space(4.0);
                                ui.colored_label(decision_color(e.decision), "●");
                                ui.small(format!(
                                    "{} · {rows} rows · {elig}",
                                    truncate_mid(e.bundle_id.as_deref().unwrap_or("no bundle id"), 14)
                                ));
                            });
                            if alerts > 0 {
                                ui.horizontal(|ui| {
                                    ui.add_space(4.0);
                                    ui.colored_label(
                                        c_warn(),
                                        format!("{alerts} quality alert(s) (advisory)"),
                                    );
                                });
                            }
                            ui.add_space(2.0);
                        }
                    });
                ui.separator();
                if let Some(sel) = &selected {
                    if let Some(e) = entries.iter().find(|e| &e.entry_key == sel) {
                        let fresh = self
                            .outcome
                            .as_ref()
                            .map(|o| o.report.entry_key == e.entry_key)
                            .unwrap_or(false);
                        if fresh {
                            ui.colored_label(c_pass(), "Fresh scan loaded.");
                        }
                        let src = PathBuf::from(&e.source_path);
                        if src.exists() {
                            if ui
                                .add_enabled(!self.scanning, egui::Button::new("Re-scan selected source"))
                                .clicked()
                            {
                                rescan = Some(src);
                            }
                            ui.small("Re-scan re-verifies hashes and refreshes the preview.");
                        } else {
                            ui.colored_label(c_warn(), "Source path is not available.");
                            ui.small("Showing the stored ledger record only. Re-open the bundle to enable decisions.");
                        }
                    }
                }
                drop(entries);
                if let Some(k) = select {
                    self.select_entry(&k);
                }
                if let Some(src) = rescan {
                    self.start_scan(src, ctx);
                }
            });
    }

    fn bottom_panel(&mut self, ctx: &egui::Context) {
        let selected = self.selected_key.clone();
        let entry_info: Option<(Decision, usize)> = selected
            .as_ref()
            .and_then(|k| self.state.entries.get(k))
            .map(|e| {
                (
                    e.decision,
                    e.stats.as_ref().map(|s| s.quality_alerts).unwrap_or(0),
                )
            });
        let fresh_elig: Option<Eligibility> = self
            .outcome
            .as_ref()
            .filter(|o| selected.as_deref() == Some(o.report.entry_key.as_str()))
            .map(|o| o.report.eligibility.clone());
        let scanning = self.scanning;
        let ledger_error = self.state_error.is_some();
        let can_decide = !scanning && !ledger_error && fresh_elig.is_some();
        let can_accept =
            can_decide && fresh_elig.as_ref().map(|e| e.accept_eligible).unwrap_or(false);
        egui::TopBottomPanel::bottom("decision_panel").show(ctx, |ui| {
            ui.add_space(3.0);
            match (&entry_info, &fresh_elig) {
                (Some((decision, alerts)), Some(el)) => {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Decision:").strong());
                        ui.colored_label(decision_color(*decision), decision.label());
                        if el.accept_eligible {
                            ui.colored_label(c_pass(), "READY TO ACCEPT");
                        } else {
                            ui.colored_label(
                                c_fail(),
                                format!("BLOCKED ({} reason(s))", el.blockers.len()),
                            );
                        }
                        if *alerts > 0 {
                            ui.colored_label(
                                c_warn(),
                                format!("{alerts} quality alert(s) (advisory, not blockers)"),
                            );
                        }
                    });
                }
                (Some((decision, alerts)), None) => {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Decision:").strong());
                        ui.colored_label(decision_color(*decision), decision.label());
                        ui.colored_label(
                            c_warn(),
                            "No fresh scan for this entry — re-scan the source to enable decisions.",
                        );
                        if *alerts > 0 {
                            ui.colored_label(
                                c_warn(),
                                format!("{alerts} quality alert(s) (advisory)"),
                            );
                        }
                    });
                }
                _ => {
                    ui.small("Open a bundle or select a recent one to record a decision.");
                }
            }

            ui.horizontal(|ui| {
                ui.label("Note:");
                ui.add_enabled(
                    can_decide,
                    egui::TextEdit::singleline(&mut self.note)
                        .hint_text("local note (never uploaded)")
                        .desired_width(250.0),
                );
                ui.label("Tags:");
                ui.add_enabled(
                    can_decide,
                    egui::TextEdit::singleline(&mut self.tags_text)
                        .hint_text("comma,separated")
                        .desired_width(110.0),
                );
                ui.add_enabled_ui(can_decide, |ui| {
                    let mut group = self.group;
                    egui::ComboBox::from_id_salt("group_combo")
                        .selected_text(format!("Group: {}", group.label()))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut group, GroupChoice::None, "none");
                            ui.selectable_value(&mut group, GroupChoice::Train, "train");
                            ui.selectable_value(&mut group, GroupChoice::Eval, "eval");
                        });
                    self.group = group;
                });
                ui.add_enabled(
                    can_decide,
                    egui::Checkbox::new(&mut self.accept_copy, "Copy original to accepted/"),
                );
            });
            ui.horizontal(|ui| {
                let accept = ui
                    .add_enabled(can_decide && can_accept, egui::Button::new("Accept"))
                    .on_disabled_hover_text("Accept needs a fresh scan that passes every gate");
                let reject = ui.add_enabled(can_decide, egui::Button::new("Reject"));
                let follow = ui.add_enabled(can_decide, egui::Button::new("Needs follow-up"));
                let pending = ui.add_enabled(can_decide, egui::Button::new("Pending"));
                if accept.clicked() {
                    self.record_decision(Decision::Accepted);
                } else if reject.clicked() {
                    self.record_decision(Decision::Rejected);
                } else if follow.clicked() {
                    self.record_decision(Decision::NeedsFollowup);
                } else if pending.clicked() {
                    self.record_decision(Decision::Pending);
                }
                if let Some((ok, msg)) = &self.message {
                    let color = if *ok { c_pass() } else { c_fail() };
                    ui.colored_label(color, short(msg, 90));
                }
            });
            if scanning {
                ui.small("Decision controls are disabled while a scan is running.");
            } else if ledger_error {
                ui.small("Decision controls are disabled until the ledger error is resolved.");
            }
            if can_decide && !can_accept {
                if let Some(el) = &fresh_elig {
                    ui.small(format!("Accept disabled: {}", short(&el.blockers.join("; "), 180)));
                }
            }
            if can_accept && self.accept_copy {
                ui.small("Accept will copy the original bundle to <state-dir>/accepted/<bundle_id>/ (never overwrites).");
            }
            ui.add_space(2.0);
        });
    }

    fn central_panel(&mut self, ctx: &egui::Context) {
        let scanning = self.scanning;
        let selected = self.selected_key.clone();
        let mut frame_idx = self.frame_idx;
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("central_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if scanning {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Scanning bundle: safe extraction, hash verification, independent validation, leak scan…");
                        });
                        ui.separator();
                    }
                    let outcome = self.outcome.as_ref().filter(|o| {
                        selected.as_deref() == Some(o.report.entry_key.as_str())
                    });
                    if let Some(o) = outcome {
                        render_scan(ui, o, &mut frame_idx);
                    } else if let Some(k) = &selected {
                        if let Some(e) = self.state.entries.get(k) {
                            render_ledger_entry(ui, e, &self.state_dir);
                        } else {
                            render_welcome(ui);
                        }
                    } else {
                        render_welcome(ui);
                    }
                });
        });
        self.frame_idx = frame_idx;
    }
}

impl eframe::App for ReviewerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_scan();
        self.top_bar(ctx);
        self.left_panel(ctx);
        self.bottom_panel(ctx);
        self.central_panel(ctx);
    }
}

fn kv(ui: &mut egui::Ui, key: &str, value: &str) {
    ui.label(egui::RichText::new(key).color(egui::Color32::from_gray(150)));
    ui.label(value);
    ui.end_row();
}

fn render_welcome(ui: &mut egui::Ui) {
    ui.add_space(6.0);
    ui.heading(format!("{} — local bundle review", brand::APP_NAME));
    ui.add_space(4.0);
    ui.label("Open a contributor bundle (ZIP or extracted folder) to verify it and decide whether it may enter the dataset. Everything happens on this machine; nothing is uploaded and the raw bundle is never modified.");
    ui.add_space(6.0);
    for line in [
        "1. Safe open: allowlisted paths only, strict entry/size caps, ZIP extracted to the reviewer cache only.",
        "2. Manifest verification: format + version, bundle_id/take_uid, every listed file's bytes + SHA-256, no missing or extra files, consent/license text hash, optional sibling .sha256.",
        "3. Independent validation: streams take/meta.json and take/NNNNNN.jsonl; schema-2 rows, tick order, action ranges + control agreement, slot alignment, 48x27 rle2_v1 view contract, vox16, and agreement with validation/report.json + manifest summaries.",
        "4. Leak scan: Windows paths, display-name/player leftovers, note/task/goal fields, wall-clock \"t\", player: entity names and display-name-looking metadata across manifest, take metadata, notices, validation report and shards.",
        "5. Ledger: bundle SHA-256 / bundle_id / take_uid / contributor / shard hashes dedup and train-vs-eval contributor conflicts.",
        "6. Decisions: pending, accepted, rejected, needs follow-up; optional local note/tags; optional accepted copy in the state folder.",
    ] {
        ui.small(line);
    }
    ui.add_space(6.0);
    ui.label(egui::RichText::new(brand::VIEW_LABEL).strong());
    ui.small("Eye frames are decoded from the 48x27 semantic RLE view and drawn as coloured cells. This is a coarse block/entity/distance grid, not a screenshot and not pixels from the player's screen.");
    ui.add_space(6.0);
    let limits = Limits::default();
    ui.small(format!(
        "Safety caps: max {} entries, max {} GiB uncompressed total, max {} GiB per file, max {} MiB per JSONL line. Not a legal certification; acceptance is a reviewer judgement aided by automated checks.",
        limits.max_entries,
        limits.max_total_uncompressed / (1024 * 1024 * 1024),
        limits.max_single_file / (1024 * 1024 * 1024),
        MAX_LINE_BYTES / (1024 * 1024)
    ));
}

fn render_ledger_entry(ui: &mut egui::Ui, e: &LedgerEntry, state_dir: &Path) {
    let name = Path::new(&e.source_path)
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| e.source_path.clone());
    ui.horizontal(|ui| {
        ui.heading(short(&name, 34));
        ui.colored_label(decision_color(e.decision), egui::RichText::new(e.decision.label()).strong());
    });
    ui.small("Stored ledger record (no fresh scan loaded for this entry).");
    ui.add_space(4.0);
    egui::Grid::new("ledger_grid")
        .num_columns(2)
        .spacing([12.0, 3.0])
        .striped(true)
        .show(ui, |ui| {
            kv(ui, "Entry key", &e.entry_key);
            kv(ui, "Bundle ID", e.bundle_id.as_deref().unwrap_or("?"));
            kv(ui, "Take UID", e.take_uid.as_deref().unwrap_or("?"));
            kv(ui, "Contributor ID", e.contributor_id.as_deref().unwrap_or("?"));
            kv(ui, "Source", &format!("{} ({})", e.source_path, e.source_kind));
            kv(ui, "ZIP SHA-256", e.bundle_sha256.as_deref().unwrap_or("(folder input)"));
            kv(ui, "Content SHA-256", &e.content_sha256);
            kv(ui, "Candidate group", e.group.as_deref().unwrap_or("none"));
            kv(ui, "Note", if e.note.is_empty() { "(none)" } else { &e.note });
            let tags_text = if e.tags.is_empty() {
                "(none)".to_string()
            } else {
                e.tags.join(", ")
            };
            kv(ui, "Tags", &tags_text);
            if let Some(c) = &e.accepted_copy {
                let full = state_dir.join(c);
                kv(
                    ui,
                    "Accepted copy",
                    &format!("{} ({})", full.display(), if full.exists() { "present" } else { "missing" }),
                );
            }
            if let Some(s) = &e.stats {
                kv(
                    ui,
                    "Last scan",
                    &format!(
                        "{} · bundle_valid={} validation_passed={} accept_eligible={}",
                        e.last_scan_utc.as_deref().unwrap_or("?"),
                        s.bundle_valid,
                        s.validation_passed,
                        s.accept_eligible
                    ),
                );
                kv(
                    ui,
                    "Take stats",
                    &format!(
                        "{} rows · {} ticks · {:.2} s · {} eye frames · {} cubes · quality {:?}",
                        s.rows, s.ticks, s.duration_s, s.views, s.cubes, s.quality
                    ),
                );
                kv(
                    ui,
                    "Findings",
                    &format!(
                        "{} critical leak(s) · {} validation error(s) · {} warning(s) · {} duplicate blocker(s) · {} quality alert(s) (advisory)",
                        s.critical_leaks,
                        s.validation_errors,
                        s.validation_warnings,
                        s.duplicate_blockers,
                        s.quality_alerts
                    ),
                );
            }
            kv(ui, "First seen", &e.first_seen_utc);
            kv(ui, "Updated", &e.updated_at_utc);
        });
    if !e.blockers.is_empty() {
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Blockers at last scan").strong().color(c_fail()));
        for b in &e.blockers {
            ui.small(format!("• {b}"));
        }
    }
    ui.add_space(4.0);
    ui.small("Re-scan the source to load the full checklist, leak findings, semantic preview and action distribution and to enable decision buttons.");
}

fn render_scan(ui: &mut egui::Ui, o: &ScanOutcome, frame_idx: &mut usize) {
    let r = &o.report;
    let name = Path::new(&r.source_path)
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| r.source_path.clone());
    ui.horizontal(|ui| {
        ui.heading(short(&name, 30));
        if r.eligibility.accept_eligible {
            ui.colored_label(c_pass(), egui::RichText::new("READY TO ACCEPT").strong());
        } else {
            ui.colored_label(c_fail(), egui::RichText::new("BLOCKED").strong());
        }
    });
    ui.small(format!(
        "{} input · scanned {} · entry {}",
        r.source_kind,
        r.scanned_at_utc,
        short(&r.entry_key, 30)
    ));
    if !r.eligibility.blockers.is_empty() {
        for b in &r.eligibility.blockers {
            ui.colored_label(c_fail(), format!("• {b}"));
        }
    }
    ui.small("Eligibility is a gate result, not an automatic decision: review the checklist, then record accept/reject/follow-up/pending with an optional local note and tags below. Warnings and advisory quality alerts never block acceptance.");
    ui.add_space(4.0);

    // ---- identity / digest summary ----
    egui::Grid::new("scan_identity")
        .num_columns(2)
        .spacing([10.0, 2.0])
        .striped(true)
        .show(ui, |ui| {
            kv(ui, "Bundle ID", r.verification.bundle_id.as_deref().unwrap_or("?"));
            kv(ui, "Take UID", r.verification.take_uid.as_deref().unwrap_or("?"));
            kv(ui, "Contributor", r.verification.contributor_id.as_deref().unwrap_or("?"));
            kv(
                ui,
                "ZIP SHA-256",
                r.bundle_sha256.as_deref().unwrap_or("(extracted folder input)"),
            );
            if let Some(sib) = &r.sibling_sha256 {
                kv(ui, "Sibling .sha256", &format!("{:?} — {}", sib.status, sib.detail));
            }
            kv(
                ui,
                "Manifest listed / present / verified",
                &format!(
                    "{} / {} / {}",
                    r.verification.files_listed,
                    r.verification.files_present,
                    r.verification.files_verified
                ),
            );
            kv(
                ui,
                "Validation",
                &format!(
                    "{} rows · {} ticks · {:.2} s · {} eye frames ({:.1}%) · {} cubes ({:.1}%) · {:.1}% full state · quality {:?}",
                    r.validation.rows,
                    r.validation.ticks,
                    r.validation.duration_s,
                    r.validation.views,
                    r.validation.view_pct,
                    r.validation.cubes,
                    r.validation.cube_pct,
                    r.validation.view_state_pct,
                    r.validation.quality
                ),
            );
        });
    ui.add_space(4.0);

    // ---- checklist ----
    ui.label(egui::RichText::new("Verification & validation checklist").strong());
    for c in &r.checks {
        ui.horizontal(|ui| {
            ui.colored_label(status_color(c.status), egui::RichText::new(status_tag(c.status)).strong().monospace());
            ui.label(&c.label);
        });
        ui.small(format!("      {}", short(&c.detail, 150)));
    }
    ui.add_space(4.0);

    // ---- gameplay quality signals (advisory only) ----
    let q = &r.validation.quality_signals;
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new("Gameplay quality signals (advisory only — never block acceptance)")
            .strong(),
    );
    ui.small(format!(
        "deaths: {} dead row(s) / {} transition(s) · idle: {} row(s), longest run {} · actions: {} change(s), longest same-action run {} of {} valid-action row(s) · yaw reversals {} · position jumps {} · dimension changes {}",
        q.dead_rows,
        q.death_events,
        q.idle_rows,
        q.longest_idle_run,
        q.action_change_rows,
        q.longest_same_action_run,
        r.validation.action_dist.total(),
        q.yaw_reversals,
        q.position_jumps,
        q.dimension_changes
    ));
    if q.alerts.is_empty() {
        ui.colored_label(c_pass(), "No heuristic quality alerts.");
    } else {
        for a in &q.alerts {
            ui.colored_label(
                c_warn(),
                format!("• [{}] {}", a.code, short(&a.message, 160)),
            );
        }
    }

    // ---- problems ----
    let ver_errors = &r.verification.errors;
    if !ver_errors.is_empty() {
        egui::CollapsingHeader::new(format!("Verification errors ({})", ver_errors.len()))
            .default_open(true)
            .show(ui, |ui| {
                for e in ver_errors {
                    ui.colored_label(c_fail(), format!("• {}", short(e, 180)));
                }
            });
    }
    let val_errors = &r.validation.errors;
    if !val_errors.is_empty() || r.validation.errors_dropped > 0 {
        egui::CollapsingHeader::new(format!(
            "Independent validation errors ({}{})",
            val_errors.len(),
            if r.validation.errors_dropped > 0 {
                format!(" + {} more", r.validation.errors_dropped)
            } else {
                String::new()
            }
        ))
        .default_open(true)
        .show(ui, |ui| {
            for e in val_errors {
                ui.colored_label(c_fail(), format!("• {}", short(e, 180)));
            }
        });
    }
    let warnings = &r.validation.warnings;
    if !warnings.is_empty() {
        egui::CollapsingHeader::new(format!("Validation warnings ({})", warnings.len()))
            .default_open(false)
            .show(ui, |ui| {
                for w in warnings {
                    ui.colored_label(c_warn(), format!("• {}", short(w, 180)));
                }
            });
    }
    let dis = &r.validation.consistency.disagreements;
    if !dis.is_empty() {
        egui::CollapsingHeader::new(format!("Summary disagreements ({})", dis.len()))
            .default_open(true)
            .show(ui, |ui| {
                for d in dis {
                    ui.colored_label(
                        c_fail(),
                        format!(
                            "• {} {}: reported {} vs computed {}",
                            d.source,
                            d.field,
                            short(&d.reported, 40),
                            short(&d.computed, 40)
                        ),
                    );
                }
            });
    }

    // ---- leaks ----
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new(format!(
            "Leak findings — {} critical, {} warning ({} file scanned)",
            r.leaks.critical_count, r.leaks.warning_count, r.leaks.scanned_files
        ))
        .strong(),
    );
    if r.leaks.findings.is_empty() {
        ui.colored_label(c_pass(), "No leak patterns found in bundle files.");
    } else {
        for f in &r.leaks.findings {
            let color = match f.severity {
                crate::leaks::Severity::Critical => c_fail(),
                crate::leaks::Severity::Warning => c_warn(),
                crate::leaks::Severity::Info => c_info(),
            };
            let loc = match f.line {
                Some(l) => format!("{}:{}", f.file, l),
                None => f.file.clone(),
            };
            ui.colored_label(
                color,
                format!(
                    "• [{}] {} at {} — {}",
                    crate::leaks::severity_label(f.severity),
                    f.category,
                    loc,
                    short(&f.detail, 100)
                ),
            );
        }
        if r.leaks.findings_dropped > 0 {
            ui.small(format!("({} further findings not shown)", r.leaks.findings_dropped));
        }
    }
    ui.add_space(4.0);

    // ---- dedup ----
    ui.label(egui::RichText::new("Duplicate / train-eval leakage awareness").strong());
    if r.dedup.duplicates.is_empty() {
        ui.colored_label(c_pass(), "No duplicate bundle_id, ZIP hash, take_uid, shard hash or contributor group conflict against active ledger entries (rejected entries do not block).");
    } else {
        for d in &r.dedup.duplicates {
            ui.colored_label(c_fail(), format!("• {} — {}", d.kind, short(&d.detail, 130)));
        }
    }
    if !r.dedup.contributor_groups_in_use.is_empty() {
        ui.small(format!(
            "Contributor already has bundles in candidate group(s): {}",
            r.dedup.contributor_groups_in_use.join(", ")
        ));
    }
    for n in &r.dedup.notes {
        ui.small(format!("note: {n}"));
    }
    ui.add_space(8.0);
    ui.separator();

    // ---- semantic preview ----
    render_preview(ui, o, frame_idx);

    ui.add_space(8.0);
    ui.separator();

    // ---- action distribution ----
    ui.label(egui::RichText::new("Action distribution (all valid-action rows)").strong());
    render_action_dist(ui, &o.action_dist);

    ui.add_space(8.0);
    ui.separator();

    // ---- basic stats ----
    ui.label(egui::RichText::new("Basic stats").strong());
    let v = &r.validation;
    egui::Grid::new("scan_stats")
        .num_columns(4)
        .spacing([10.0, 2.0])
        .striped(true)
        .show(ui, |ui| {
            kv(ui, "Rows", &v.rows.to_string());
            kv(ui, "Ticks", &v.ticks.to_string());
            ui.end_row();
            kv(ui, "Duration (s)", &format!("{:.2}", v.duration_s));
            kv(ui, "Shards", &v.shards.to_string());
            ui.end_row();
            kv(ui, "Eye frames", &format!("{} ({:.1}%)", v.views, v.view_pct));
            kv(ui, "Cube frames", &format!("{} ({:.1}%)", v.cubes, v.cube_pct));
            ui.end_row();
            kv(ui, "Full state on eye frames", &format!("{:.1}%", v.view_state_pct));
            kv(ui, "Dropped / state errors", &format!("{} / {}", v.dropped, v.state_errors));
            ui.end_row();
            kv(ui, "Write errors", &v.write_errors.to_string());
            kv(ui, "Tick gaps / gap ticks", &format!("{} / {}", v.tick_gaps, v.gap_ticks));
            ui.end_row();
            kv(ui, "Moving / looking rows", &format!("{} / {}", v.moving_rows, v.looking_rows));
            kv(ui, "Jump / dig / place rows", &format!("{} / {} / {}", v.jump_rows, v.dig_rows, v.place_rows));
            ui.end_row();
            kv(ui, "Shard bytes", &v.bytes.to_string());
            kv(ui, "Projected 10 h (GB)", &format!("{:.2}", v.projected_10h_bytes / 1e9));
            ui.end_row();
            kv(ui, "Inventory stacks", &v.inventory_stacks.to_string());
            kv(ui, "Item types", &v.item_types.len().to_string());
            ui.end_row();
            kv(ui, "Entity types", &if v.entity_types.is_empty() { "none".into() } else { short(&v.entity_types.join(", "), 40) });
            kv(ui, "Palette ids seen", &v.palette_ids.len().to_string());
            ui.end_row();
        });
    ui.add_space(6.0);
    ui.small(format!("Validator scope: {}", r.validator_scope));
    ui.small("Reviewer note: automated checks aid a human decision; they are not a legal certification, and acceptance never uploads anything.");
}

fn render_preview(ui: &mut egui::Ui, o: &ScanOutcome, frame_idx: &mut usize) {
    ui.label(egui::RichText::new(brand::VIEW_LABEL).strong().size(15.0));
    ui.small("48x27 rle2_v1 semantic cells · deterministic muted block palette (id 0..24) · distance shading · entities highlighted. Not a screenshot.");
    if o.preview.is_empty() {
        ui.colored_label(c_warn(), "No valid eye frames available to preview.");
        return;
    }
    let n = o.preview.len();
    if *frame_idx >= n {
        *frame_idx = n - 1;
    }
    ui.horizontal(|ui| {
        if ui.button("< Prev").clicked() && *frame_idx > 0 {
            *frame_idx -= 1;
        }
        if ui.button("Next >").clicked() && *frame_idx + 1 < n {
            *frame_idx += 1;
        }
        let f = &o.preview[*frame_idx];
        ui.label(format!(
            "Frame {}/{} · tick {} · view_tick {}",
            *frame_idx + 1,
            n,
            f.tick,
            f.view_tick
                .map(|v| v.to_string())
                .unwrap_or_else(|| "?".into())
        ));
    });
    let f: &PreviewFrame = &o.preview[*frame_idx];
    let (resp, painter) = ui.allocate_painter(egui::vec2(528.0, 297.0), egui::Sense::hover());
    let rect = resp.rect;
    let cw = rect.width() / VIEW_W as f32;
    let ch = rect.height() / VIEW_H as f32;
    for y in 0..VIEW_H {
        for x in 0..VIEW_W {
            let rgb = f.rgb_at(x, y);
            let min = egui::pos2(rect.left() + x as f32 * cw, rect.top() + y as f32 * ch);
            let cell = egui::Rect::from_min_size(min, egui::vec2(cw + 0.6, ch + 0.6));
            painter.rect_filled(cell, 0u8, egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
        }
    }
    let hover = resp.hover_pos().and_then(|p| {
        if !rect.contains(p) {
            return None;
        }
        let x = (((p.x - rect.left()) / cw).floor() as usize).min(VIEW_W - 1);
        let y = (((p.y - rect.top()) / ch).floor() as usize).min(VIEW_H - 1);
        Some(f.cell_label(x, y))
    });
    let _ = resp.on_hover_text(hover.unwrap_or_else(|| "hover a cell for block/entity + distance".into()));
    let pals = f.palette_ids();
    ui.small(format!(
        "Cell (23,13) is the crosshair · palette ids present: {} · entity cells: {} · entities: {}",
        pals.len(),
        f.entity_cells(),
        if f.entities.is_empty() {
            "none".to_string()
        } else {
            short(&f.entities.join(", "), 60)
        }
    ));
    ui.horizontal(|ui| {
        let (r, p) = ui.allocate_painter(egui::vec2(14.0, 14.0), egui::Sense::hover());
        p.rect_filled(r.rect, 0u8, egui::Color32::from_rgb(MISS_RGB[0], MISS_RGB[1], MISS_RGB[2]));
        ui.small("miss");
        let (r2, p2) = ui.allocate_painter(egui::vec2(14.0, 14.0), egui::Sense::hover());
        let e = ENTITY_PALETTE[0];
        p2.rect_filled(r2.rect, 0u8, egui::Color32::from_rgb(e[0], e[1], e[2]));
        ui.small("entity (highlighted)");
        ui.small("blocks: 25 muted colours, brighter = nearer");
    });
}

fn dist_column(ui: &mut egui::Ui, title: &str, items: &[(String, u64)], total: u64) {
    ui.label(egui::RichText::new(title).strong());
    for (label, count) in items {
        let frac = if total > 0 {
            *count as f32 / total as f32
        } else {
            0.0
        };
        ui.add(
            egui::ProgressBar::new(frac)
                .desired_width(250.0)
                .text(format!("{label:<8} {count:>6} ({:>4.1}%)", frac * 100.0)),
        );
    }
}

fn render_action_dist(ui: &mut egui::Ui, d: &crate::validate::ActionDist) {
    let total = d.total();
    if total == 0 {
        ui.colored_label(c_warn(), "No rows with a valid-range action.");
        return;
    }
    ui.small(format!(
        "{total} rows with valid actions · {} distinct action code(s)",
        d.distinct_codes
    ));
    let mv_labels = ["stop", "forward", "back", "left", "right"];
    let mv: Vec<(String, u64)> = mv_labels
        .iter()
        .enumerate()
        .map(|(i, l)| (l.to_string(), d.mv[i]))
        .collect();
    let yaw_labels: Vec<String> = (-4..=4).map(|v| format!("yaw {:+}", v)).collect();
    let yaw: Vec<(String, u64)> = yaw_labels
        .iter()
        .enumerate()
        .map(|(i, l)| (l.clone(), d.yaw[i]))
        .collect();
    let pitch_labels = ["pitch -2", "pitch -1", "pitch 0", "pitch +1", "pitch +2"];
    let pitch: Vec<(String, u64)> = pitch_labels
        .iter()
        .enumerate()
        .map(|(i, l)| (l.to_string(), d.pitch[i]))
        .collect();
    let btn_labels = ["jump", "sneak", "sprint", "dig", "place"];
    let btn: Vec<(String, u64)> = btn_labels
        .iter()
        .enumerate()
        .map(|(i, l)| (l.to_string(), d.buttons[i]))
        .collect();
    let mut slot_labels = vec!["keep".to_string()];
    for i in 1..=9 {
        slot_labels.push(format!("slot {i}"));
    }
    let slot: Vec<(String, u64)> = slot_labels
        .iter()
        .enumerate()
        .map(|(i, l)| (l.clone(), d.slot[i]))
        .collect();
    ui.columns(2, |cols| {
        dist_column(&mut cols[0], "Movement", &mv, total);
        cols[0].add_space(4.0);
        dist_column(&mut cols[0], "Pitch step", &pitch, total);
        cols[0].add_space(4.0);
        dist_column(&mut cols[0], "Buttons (bit counts)", &btn, total);
        dist_column(&mut cols[1], "Yaw step", &yaw, total);
        cols[1].add_space(4.0);
        dist_column(&mut cols[1], "Hotbar slot", &slot, total);
    });
}

/// Launch the desktop GUI at 900x600.
pub fn run_gui(state_dir: Option<PathBuf>) -> Result<()> {
    let state_dir = state_dir.unwrap_or_else(brand::default_state_dir);
    let title = brand::window_title();
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([900.0, 600.0])
            .with_min_inner_size([900.0, 600.0])
            .with_title(&title),
        ..Default::default()
    };
    eframe::run_native(
        &title,
        native_options,
        Box::new(move |cc| Ok(Box::new(ReviewerApp::new(cc, state_dir)))),
    )
    .map_err(|e| anyhow::anyhow!("could not start the GUI: {e}"))
}
