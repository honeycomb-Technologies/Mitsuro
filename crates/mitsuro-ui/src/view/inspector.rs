//! Right-hand collapsible Coding Workbench panel:
//! - **Changes**: Interactive changed-file list + live unified Diff Viewer
//! - **Artifacts**: Claude-Code-grade loadable artifacts (HTML apps, SVG, Mermaid, React,
//!   workspace files, and server Reports) with Preview/Code toggle & native WebKitGTK WebView pop-out
//! - **Terminal**: Real multi-tab `libghostty-vt` PTY terminal with direct keyboard/paste/wheel
//!   capture, dynamic resize, TrueColor SGR, alternate screen, and Ghostty external pop-out
//! - **Preview**: Real embedded interactive Chromium viewport (`rune::NativeSurface`) +
//!   one-click native WebKitGTK WebView window + discovered localhost ports
//! - **Tasks**: Thread checklist + scheduled background runs

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use mitsuro_protocol::ThreadTaskStatusDto;
use rune::native_surface::SurfaceFit;
use rune::{
    col, el, icon, memo, rich, row, spacer, text, Color, Drag, El, Key, KeyEvent, Phase,
    PointerEvent, ScrollSpec, TextStyle, Tx, WheelEvent,
};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit,
    Markdown, Spinner, TextInput,
};

use crate::artifacts::{ArtifactKind, ArtifactOrigin, ArtifactRecord, ArtifactViewMode};
use crate::brand::{
    ICON_ARTIFACT, ICON_BACK, ICON_CLOCK, ICON_CLOSE, ICON_CODE, ICON_COPY, ICON_DIFF, ICON_EXPAND,
    ICON_EXTERNAL, ICON_EYE, ICON_FILE, ICON_FORWARD, ICON_GIT, ICON_GLOBE, ICON_MEMORY,
    ICON_MONITOR, ICON_PLAY, ICON_PLUS, ICON_REFRESH, ICON_SMARTPHONE, ICON_TASKS, ICON_TERMINAL,
};
use crate::state::{InspectorTab, MitsuroUiState, UiCommand};
use crate::terminal::{key_event_to_pty_bytes, paste_to_pty_bytes};
use crate::tokens::MitsuroTokens;
use crate::view::mitsuro_markdown_style;

pub(super) fn build_inspector(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let artifact_count = s.artifact_count();
    let header = row()
        .key("inspector-tabs")
        .w_full()
        .h(46.0)
        .px(8.0)
        .gap(3.0)
        .center_y()
        .window_drag()
        .child(workbench_tab(
            "Changes",
            &ICON_DIFF,
            s.inspector_tab == InspectorTab::Changes,
            InspectorTab::Changes,
            (!s.git.files.is_empty()).then_some(s.git.files.len()),
            k,
            m,
        ))
        .child(workbench_tab(
            "Artifacts",
            &ICON_ARTIFACT,
            s.inspector_tab == InspectorTab::Artifacts,
            InspectorTab::Artifacts,
            (artifact_count > 0).then_some(artifact_count),
            k,
            m,
        ))
        .child(workbench_tab(
            "Terminal",
            &ICON_TERMINAL,
            s.inspector_tab == InspectorTab::Terminal,
            InspectorTab::Terminal,
            None,
            k,
            m,
        ))
        .child(workbench_tab(
            "Browser",
            &ICON_GLOBE,
            s.inspector_tab == InspectorTab::Preview,
            InspectorTab::Preview,
            None,
            k,
            m,
        ))
        .child(workbench_tab(
            "Tasks",
            &ICON_TASKS,
            s.inspector_tab == InspectorTab::Tasks,
            InspectorTab::Tasks,
            None,
            k,
            m,
        ))
        .child(spacer())
        .child(
            IconButton::new(&ICON_EXPAND)
                .label(if s.inspector_wide {
                    "Standard workbench width"
                } else {
                    "Widen workbench"
                })
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut MitsuroUiState| s.toggle_inspector_width())
                .build(k)
                .key("workbench-widen-btn"),
        )
        .child(
            IconButton::new(&ICON_CLOSE)
                .label("Close workbench")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut MitsuroUiState| s.inspector.set_open(false))
                .build(k)
                .key("workbench-close-btn"),
        );

    let body = match s.inspector_tab {
        InspectorTab::Changes => build_changes_tab(s, k, m),
        InspectorTab::Artifacts => build_artifacts_tab(s, k, m),
        InspectorTab::Terminal => build_terminal_tab(s, k, m),
        InspectorTab::Preview => build_preview_tab(s, k, m),
        InspectorTab::Tasks => build_tasks_tab(s, k, m),
    };

    col()
        .key("inspector-rail")
        .w_full()
        .h_full()
        .fill(m.surface)
        .child(header)
        .child(el().w_full().h(1.0).fill(m.border))
        .child(body.w_full().grow(1.0).min_h(0.0))
}

fn workbench_tab(
    label: &'static str,
    glyph: &'static rune::Icon,
    active: bool,
    tab: InspectorTab,
    count: Option<usize>,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    let mut tab_el = row()
        .key(format!("inspector-tab-{label}"))
        .role("button")
        .label(label)
        .h(28.0)
        .px(7.0)
        .radius(7.0)
        .gap(5.0)
        .center_y()
        .fill(if active {
            m.surface_strong
        } else {
            Color::TRANSPARENT
        })
        .border(1.0, if active { m.border } else { Color::TRANSPARENT })
        .hover(k.c.hover)
        .hit()
        .on_press(move |s: &mut MitsuroUiState| {
            s.open_workbench_tab(tab);
        })
        .child(icon(glyph, 13.0).color(if active { m.pulse } else { m.muted_foreground }));

    if active {
        tab_el = tab_el.child(text(label).font(k.ty.small_medium).color(m.foreground));
    }

    if let Some(n) = count {
        tab_el = tab_el.child(
            text(n.to_string())
                .font(TextStyle::new(k.ty.small.size - 1.0, 600.0).mono())
                .color(if active { m.brass } else { m.muted_foreground }),
        );
    }

    tab_el
}

// ---------------------------------------------------------------------------
// 1. Changes (Git Diff Viewer)
// ---------------------------------------------------------------------------

fn build_changes_tab(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let total_adds: usize = s.git.files.iter().map(|f| f.additions).sum();
    let total_dels: usize = s.git.files.iter().map(|f| f.deletions).sum();

    let mut summary = row()
        .w_full()
        .px(12.0)
        .py(9.0)
        .gap(8.0)
        .center_y()
        .child(icon(&ICON_GIT, 13.0).color(m.brass))
        .child(
            text(
                s.git
                    .branch
                    .clone()
                    .unwrap_or_else(|| "No git repository".to_string()),
            )
            .font(k.ty.text_small_medium)
            .color(m.foreground)
            .truncate()
            .grow(1.0),
        );

    if total_adds > 0 || total_dels > 0 {
        summary = summary
            .child(
                text(format!("+{total_adds}"))
                    .font(TextStyle::new(k.ty.small.size, 600.0).mono())
                    .color(m.success),
            )
            .child(
                text(format!("-{total_dels}"))
                    .font(TextStyle::new(k.ty.small.size, 600.0).mono())
                    .color(m.error),
            );
    }

    summary = summary.child(
        IconButton::new(&ICON_REFRESH)
            .label("Refresh git diff")
            .variant(IconButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut MitsuroUiState| {
                s.git_file_diffs.clear();
                s.emit(UiCommand::RefreshGit);
                if let Some(sel) = s.selected_diff_file.clone() {
                    s.loading_diff_file = Some(sel.clone());
                    s.emit(UiCommand::LoadGitDiff { file_path: sel });
                }
            })
            .build(k)
            .key("diff-refresh-btn"),
    );

    if !s.git.in_repo {
        return col()
            .w_full()
            .h_full()
            .child(summary)
            .child(el().w_full().h(1.0).fill(m.border))
            .child(
                col().w_full().padding(16.0).child(
                    text("Open a git repository folder to inspect working tree diffs.")
                        .font(k.ty.text_small)
                        .color(m.muted_foreground)
                        .wrap(),
                ),
            );
    }

    if s.git.files.is_empty() {
        return col()
            .w_full()
            .h_full()
            .child(summary)
            .child(el().w_full().h(1.0).fill(m.border))
            .child(
                col().w_full().padding(16.0).child(
                    text("Working tree is clean — no uncommitted changes.")
                        .font(k.ty.text_small)
                        .color(m.muted_foreground)
                        .wrap(),
                ),
            );
    }

    let selected_path = s
        .selected_diff_file
        .as_deref()
        .or_else(|| s.git.files.first().map(|f| f.path.as_str()));

    let mut file_rows = col().w_full().px(8.0).py(6.0).gap(3.0);
    for f in &s.git.files {
        let is_selected = selected_path == Some(f.path.as_str());
        let path_click = f.path.clone();
        let file_name = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
        let dir_hint = f
            .path
            .rsplit_once('/')
            .map(|(dir, _)| dir.to_string())
            .unwrap_or_default();
        let status_color = match f.status.as_str() {
            "A" | "??" => m.success,
            "D" => m.error,
            _ => m.brass,
        };
        file_rows = file_rows.child(
            row()
                .key(format!("diff-file-{}", f.path))
                .role("button")
                .label(format!("Inspect diff for {}", f.path))
                .w_full()
                .px(8.0)
                .py(5.0)
                .radius(8.0)
                .gap(8.0)
                .center_y()
                .fill(if is_selected {
                    m.surface_elevated
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if is_selected {
                        m.border
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover(k.c.hover)
                .hit()
                .on_press(move |s: &mut MitsuroUiState| {
                    s.select_diff_file(&path_click);
                })
                .child(
                    text(f.status.clone())
                        .font(TextStyle::new(k.ty.small.size, 650.0).mono())
                        .color(status_color),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(file_name)
                                .font(if is_selected {
                                    k.ty.text_small_medium
                                } else {
                                    k.ty.text_small
                                })
                                .color(m.foreground)
                                .truncate(),
                        )
                        .children((!dir_hint.is_empty()).then(|| {
                            text(dir_hint)
                                .font(TextStyle::new(k.ty.small.size - 1.0, 400.0).mono())
                                .color(m.muted_foreground)
                                .truncate()
                        })),
                )
                .child(
                    row()
                        .gap(4.0)
                        .center_y()
                        .children((f.additions > 0).then(|| {
                            text(format!("+{}", f.additions))
                                .font(k.ty.small)
                                .color(m.success)
                        }))
                        .children((f.deletions > 0).then(|| {
                            text(format!("-{}", f.deletions))
                                .font(k.ty.small)
                                .color(m.error)
                        })),
                ),
        );
    }

    let file_list_h = ((s.git.files.len() as f32) * 50.0 + 16.0).min(210.0);

    let diff_viewer = if let Some(path) = selected_path {
        let diff_entry = s.git_file_diffs.get(path);
        let is_loading = s.loading_diff_file.as_deref() == Some(path);
        let mut hdr = row()
            .w_full()
            .px(12.0)
            .py(7.0)
            .gap(8.0)
            .center_y()
            .fill(m.surface_elevated)
            .child(
                text(path.to_string())
                    .font(TextStyle::new(k.ty.small.size, 520.0).mono())
                    .color(m.foreground)
                    .truncate()
                    .grow(1.0),
            );
        if let Some(d) = diff_entry {
            let patch_copy = d.patch.clone();
            hdr = hdr.child(
                IconButton::new(&ICON_COPY)
                    .label("Copy diff patch")
                    .variant(IconButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press_tx(move |_s: &mut MitsuroUiState, tx: &mut Tx| {
                        tx.copy(patch_copy.clone());
                    })
                    .build(k)
                    .key("diff-copy-btn"),
            );
        }

        let body = if is_loading {
            row()
                .w_full()
                .padding(14.0)
                .gap(8.0)
                .center_y()
                .child(Spinner::new().size(14.0).color(m.pulse).build(k))
                .child(
                    text("Loading diff…")
                        .font(k.ty.text_small)
                        .color(m.muted_foreground),
                )
        } else if let Some(d) = diff_entry {
            if d.binary {
                el().w_full().padding(14.0).child(
                    text("Binary file — patch preview unavailable.")
                        .font(k.ty.text_small)
                        .color(m.muted_foreground),
                )
            } else if d.patch.trim().is_empty() {
                el().w_full().padding(14.0).child(
                    text("No line diff available (untracked or empty change).")
                        .font(k.ty.text_small)
                        .color(m.muted_foreground),
                )
            } else {
                let patch_memo = memo(
                    "wb-diff-rows-memo",
                    (path, d.patch.as_str(), d.truncated, m.dark, s.ui_scale),
                    || {
                        let mut rows = col().w_full().py(6.0).gap(1.0);
                        for (idx, line) in d.patch.lines().take(260).enumerate() {
                            let is_hdr = line.starts_with("@@")
                                || line.starts_with("+++")
                                || line.starts_with("---")
                                || line.starts_with("diff ");
                            let is_add = line.starts_with('+') && !line.starts_with("+++");
                            let is_del = line.starts_with('-') && !line.starts_with("---");
                            let (bg, fg) = if is_hdr {
                                (Color::TRANSPARENT, m.thinking)
                            } else if is_add {
                                (
                                    m.success.alpha(if m.dark { 0.16 } else { 0.18 }),
                                    m.foreground,
                                )
                            } else if is_del {
                                (
                                    m.error.alpha(if m.dark { 0.16 } else { 0.18 }),
                                    m.foreground,
                                )
                            } else {
                                (Color::TRANSPARENT, m.muted_foreground)
                            };
                            let mut r = row()
                                .key(format!("wb-diff-{idx}"))
                                .w_full()
                                .px(8.0)
                                .py(1.5)
                                .fill(bg);
                            if is_add || is_del {
                                r = r.gap(6.0).child(
                                    el().w(2.5).h(15.0).radius(1.0).fill(if is_add {
                                        m.success
                                    } else {
                                        m.error
                                    }),
                                );
                            }
                            r = r.child(
                                text(line.to_string())
                                    .font(TextStyle::new(k.ty.small.size, 420.0).mono())
                                    .color(fg)
                                    .wrap()
                                    .selectable(true)
                                    .grow(1.0),
                            );
                            rows = rows.child(r);
                        }
                        if d.truncated {
                            rows = rows.child(
                                text("… diff truncated …")
                                    .font(k.ty.small)
                                    .color(m.muted_foreground)
                                    .px(10.0)
                                    .py(6.0),
                            );
                        }
                        rows
                    },
                );
                col()
                    .key("workbench-diff-scroll")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .fill(m.code_surface)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(patch_memo)
            }
        } else {
            let load_path = path.to_string();
            col().w_full().padding(14.0).gap(8.0).items_start().child(
                Button::new("Load Diff")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut MitsuroUiState| {
                        s.select_diff_file(&load_path);
                    })
                    .build(k),
            )
        };

        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(hdr)
            .child(el().w_full().h(1.0).fill(m.border))
            .child(body)
    } else {
        col().w_full().grow(1.0)
    };

    col()
        .w_full()
        .h_full()
        .child(summary)
        .child(el().w_full().h(1.0).fill(m.border))
        .child(
            col()
                .key("diff-files-scroll")
                .w_full()
                .h(file_list_h)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .scroll_edge_fade(12.0)
                .child(file_rows),
        )
        .child(el().w_full().h(1.0).fill(m.border))
        .child(diff_viewer)
}

// ---------------------------------------------------------------------------
// 2. Loadable Claude-Code-Style Artifacts
// ---------------------------------------------------------------------------

fn artifact_kind_icon(kind: ArtifactKind) -> &'static rune::Icon {
    match kind {
        ArtifactKind::Html | ArtifactKind::React => &ICON_GLOBE,
        ArtifactKind::Svg => &ICON_EYE,
        ArtifactKind::Mermaid => &ICON_DIFF,
        ArtifactKind::Markdown => &ICON_ARTIFACT,
        ArtifactKind::Code => &ICON_CODE,
    }
}

fn artifact_kind_color(kind: ArtifactKind, m: MitsuroTokens) -> Color {
    match kind {
        ArtifactKind::Html | ArtifactKind::React => m.pulse,
        ArtifactKind::Svg | ArtifactKind::Mermaid => m.brass,
        ArtifactKind::Markdown => m.thinking,
        ArtifactKind::Code => m.muted_foreground,
    }
}

fn build_artifacts_tab(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    if let Some(ref art) = s.active_artifact_record {
        return build_loaded_artifact_view(art, s, k, m);
    }

    let items = s.all_artifacts();
    let top = row()
        .w_full()
        .px(12.0)
        .py(9.0)
        .gap(8.0)
        .center_y()
        .child(icon(&ICON_ARTIFACT, 13.0).color(m.brass))
        .child(
            text("Artifacts & Reports")
                .font(k.ty.text_small_medium)
                .color(m.foreground)
                .grow(1.0),
        )
        .child(
            IconButton::new(&ICON_REFRESH)
                .label("Refresh artifacts")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut MitsuroUiState| s.emit(UiCommand::RefreshArtifacts))
                .build(k)
                .key("artifacts-refresh-btn"),
        );

    let mut list = col().w_full().padding(10.0).gap(8.0);
    if items.is_empty() {
        list = list.child(
            text("HTML apps, SVG graphics, Mermaid diagrams, written files, and reports appear here when generated.")
                .font(k.ty.text_small)
                .color(m.muted_foreground)
                .wrap()
                .px(4.0)
                .py(6.0),
        );
    } else {
        for art in items {
            let art_click = art.clone();
            let kind_col = artifact_kind_color(art.kind, m);
            let mut card = col()
                .key(format!("artifact-{}", art.id))
                .role("button")
                .label(format!("Load artifact {}", art.title))
                .w_full()
                .padding(11.0)
                .radius(10.0)
                .gap(5.0)
                .fill(m.surface_elevated)
                .border(1.0, m.border)
                .hover(k.c.hover)
                .hit()
                .on_press(move |s: &mut MitsuroUiState| {
                    s.open_artifact(art_click.clone());
                })
                .child(
                    row()
                        .w_full()
                        .gap(7.0)
                        .center_y()
                        .child(icon(artifact_kind_icon(art.kind), 14.0).color(kind_col))
                        .child(
                            text(art.title.clone())
                                .font(k.ty.ui_medium)
                                .color(m.foreground)
                                .truncate()
                                .grow(1.0),
                        )
                        .child(
                            Badge::new(art.kind.badge())
                                .variant(
                                    if matches!(art.kind, ArtifactKind::Html | ArtifactKind::React)
                                    {
                                        BadgeVariant::Accent
                                    } else {
                                        BadgeVariant::Subtle
                                    },
                                )
                                .build(k),
                        ),
                )
                .child(
                    text(art.summary.clone())
                        .font(k.ty.small)
                        .color(m.muted_foreground)
                        .wrap(),
                );

            let mut meta_row = row().w_full().gap(5.0).center_y().pt(2.0);
            for tag in art.tags.iter().take(3) {
                meta_row = meta_row.child(
                    Badge::new(tag.clone())
                        .variant(BadgeVariant::Subtle)
                        .build(k),
                );
            }
            meta_row = meta_row.child(spacer()).child(
                text(art.created_at.clone())
                    .font(k.ty.small)
                    .color(m.muted_foreground),
            );
            card = card.child(meta_row);
            list = list.child(card);
        }
    }

    col()
        .w_full()
        .h_full()
        .child(top)
        .child(el().w_full().h(1.0).fill(m.border))
        .child(
            col()
                .key("artifacts-list-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
}

fn build_loaded_artifact_view(
    art: &ArtifactRecord,
    s: &MitsuroUiState,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    let copy_src = art.content.clone().unwrap_or_default();
    let art_for_webview = art.clone();
    let report_promote = match &art.origin {
        ArtifactOrigin::ServerReport { report_id } => Some(report_id.clone()),
        _ => None,
    };

    let mut top = row()
        .key("artifact-viewer-header")
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(6.0)
        .center_y()
        .child(
            IconButton::new(&ICON_BACK)
                .label("Back to artifacts")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut MitsuroUiState| {
                    s.active_artifact_record = None;
                    s.active_artifact = None;
                })
                .build(k)
                .key("artifact-back-btn"),
        )
        .child(icon(artifact_kind_icon(art.kind), 14.0).color(artifact_kind_color(art.kind, m)))
        .child(
            text(art.title.clone())
                .font(k.ty.ui_medium)
                .color(m.foreground)
                .truncate()
                .grow(1.0),
        )
        .child(
            Badge::new(art.kind.badge())
                .variant(BadgeVariant::Subtle)
                .build(k),
        );

    if art.kind.supports_webview() && art.content.is_some() {
        top = top.child(
            IconButton::new(&ICON_EXTERNAL)
                .label("Pop out in separate window")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut MitsuroUiState| {
                    s.open_artifact_in_webview(&art_for_webview);
                })
                .build(k)
                .key("artifact-open-webview-btn"),
        );
    }

    // Secondary action bar: Preview | Code segmented toggle + Copy + Promote to Memory
    let mut subbar = row()
        .w_full()
        .px(10.0)
        .py(6.0)
        .gap(6.0)
        .center_y()
        .fill(m.surface_elevated);

    if art.kind.supports_inline_preview() {
        let is_preview = s.artifact_view_mode == ArtifactViewMode::Preview;
        subbar = subbar
            .child(
                Button::new("Preview")
                    .icon(&ICON_EYE)
                    .variant(if is_preview {
                        ButtonVariant::Neutral
                    } else {
                        ButtonVariant::GhostMuted
                    })
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut MitsuroUiState| {
                        s.artifact_view_mode = ArtifactViewMode::Preview;
                    })
                    .build(k)
                    .key("artifact-mode-preview"),
            )
            .child(
                Button::new("Code")
                    .icon(&ICON_CODE)
                    .variant(if !is_preview {
                        ButtonVariant::Neutral
                    } else {
                        ButtonVariant::GhostMuted
                    })
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut MitsuroUiState| {
                        s.artifact_view_mode = ArtifactViewMode::Code;
                    })
                    .build(k)
                    .key("artifact-mode-code"),
            );
    } else {
        subbar = subbar.child(
            text(art.language.clone())
                .font(k.ty.mono)
                .color(m.muted_foreground),
        );
    }

    subbar = subbar.child(spacer());

    if let Some(rid) = report_promote {
        subbar = subbar.child(
            Button::new("Save to Memory")
                .icon(&ICON_MEMORY)
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut MitsuroUiState| {
                    s.emit(UiCommand::PromoteArtifactToMemory {
                        report_id: rid.clone(),
                    });
                })
                .build(k)
                .key("artifact-promote-btn"),
        );
    }

    subbar = subbar.child(
        IconButton::new(&ICON_COPY)
            .label("Copy artifact source")
            .variant(IconButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press_tx(move |_s: &mut MitsuroUiState, tx: &mut Tx| {
                tx.copy(copy_src.clone());
            })
            .build(k)
            .key("artifact-copy-btn"),
    );

    let body = if art.loading {
        row()
            .w_full()
            .padding(24.0)
            .gap(10.0)
            .center()
            .child(Spinner::new().size(16.0).color(m.pulse).build(k))
            .child(
                text("Loading artifact…")
                    .font(k.ty.ui)
                    .color(m.muted_foreground),
            )
    } else {
        let content = art.content.as_deref().unwrap_or("");
        let show_code =
            s.artifact_view_mode == ArtifactViewMode::Code || !art.kind.supports_inline_preview();

        if show_code {
            let code_memo = memo(
                format!("artifact-code-memo-{}", art.id),
                (&art.id, &art.language, content, m.dark, s.ui_scale),
                || {
                    let fenced = format!("```{}\n{}\n```", art.language, content);
                    Markdown::new(fenced)
                        .style(mitsuro_markdown_style(k, m))
                        .selectable(true)
                        .scroll_wide(true)
                        .build(k)
                        .key(format!("artifact-src-{}", art.id))
                },
            );
            col()
                .key("artifact-code-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(12.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(code_memo)
        } else {
            match art.kind {
                ArtifactKind::Markdown => {
                    let md_memo = memo(
                        format!("artifact-md-memo-{}", art.id),
                        (
                            &art.id,
                            content,
                            &art.tags,
                            &art.sources,
                            m.dark,
                            s.ui_scale,
                        ),
                        || {
                            let mut reader = col().w_full().padding(14.0).gap(12.0);
                            if !art.tags.is_empty() {
                                let mut tags = row().w_full().gap(5.0).flex_wrap();
                                for tag in &art.tags {
                                    tags = tags.child(
                                        Badge::new(tag.clone())
                                            .variant(BadgeVariant::Subtle)
                                            .build(k),
                                    );
                                }
                                reader = reader.child(tags);
                            }
                            reader = reader.child(
                                Markdown::new(content.to_string())
                                    .style(mitsuro_markdown_style(k, m))
                                    .selectable(true)
                                    .scroll_wide(true)
                                    .build(k)
                                    .key(format!("artifact-md-{}", art.id)),
                            );
                            if !art.sources.is_empty() {
                                let mut src_col = col().w_full().gap(4.0).pt(8.0);
                                src_col = src_col.child(
                                    text("Sources")
                                        .font(k.ty.small_medium)
                                        .color(m.muted_foreground),
                                );
                                for src in &art.sources {
                                    src_col = src_col.child(
                                        text(src.clone())
                                            .font(k.ty.small)
                                            .color(m.foreground)
                                            .wrap(),
                                    );
                                }
                                reader = reader
                                    .child(el().w_full().h(1.0).fill(m.border))
                                    .child(src_col);
                            }
                            reader
                        },
                    );
                    col()
                        .key("artifact-md-scroll")
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(md_memo)
                }
                ArtifactKind::Mermaid => {
                    let mmd_memo = memo(
                        format!("artifact-mmd-memo-{}", art.id),
                        (&art.id, content, m.dark, s.ui_scale),
                        || {
                            let fenced = format!("```mermaid\n{}\n```", content);
                            Markdown::new(fenced)
                                .style(mitsuro_markdown_style(k, m))
                                .selectable(true)
                                .scroll_wide(true)
                                .build(k)
                                .key(format!("artifact-mmd-{}", art.id))
                        },
                    );
                    col()
                        .key("artifact-mermaid-scroll")
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .padding(14.0)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(mmd_memo)
                }
                ArtifactKind::Html | ArtifactKind::Svg | ArtifactKind::React => {
                    if s.artifact_preview_has_frame {
                        let art_sid = s
                            .artifact_preview_session_id
                            .clone()
                            .unwrap_or_else(|| "__artifact__".to_string());
                        let sid_drag = art_sid.clone();
                        let sid_move = art_sid.clone();
                        let sid_rclick = art_sid.clone();
                        let sid_wheel = art_sid.clone();
                        let sid_key = art_sid;

                        el().key("artifact-live-surface")
                            .w_full()
                            .grow(1.0)
                            .min_h(0.0)
                            .fill(m.background)
                            .native_surface(&s.artifact_preview_surface, SurfaceFit::Fit)
                            .focusable(true)
                            .hit()
                            .on_layout(|s: &mut MitsuroUiState, rect: [f32; 4]| {
                                let prev = s.artifact_preview_layout_rect;
                                s.artifact_preview_layout_rect = rect;
                                let dw = (rect[2] - prev[2]).abs();
                                let dh = (rect[3] - prev[3]).abs();
                                if rect[2] >= 200.0
                                    && rect[3] >= 160.0
                                    && (dw >= 16.0 || dh >= 16.0)
                                {
                                    s.emit(UiCommand::ArtifactResize {
                                        width: rect[2].round() as u32,
                                        height: rect[3].round() as u32,
                                    });
                                }
                            })
                            .on_drag(move |s: &mut MitsuroUiState, d: &mut Drag, tx: &mut Tx| {
                                if d.phase == Phase::Down {
                                    s.browser_focused = false;
                                    s.terminal_focused = false;
                                    tx.focus("artifact-live-surface", false);
                                } else {
                                    tx.live_only();
                                }
                                let (x, y) = map_surface_point(
                                    s.artifact_preview_layout_rect,
                                    s.artifact_preview_device_size,
                                    d.x,
                                    d.y,
                                );
                                let event_type = match d.phase {
                                    Phase::Down => "mousePressed",
                                    Phase::Move => "mouseMoved",
                                    Phase::Up => "mouseReleased",
                                };
                                s.emit(UiCommand::BrowserMouseEvent {
                                    session_id: sid_drag.clone(),
                                    event_type: event_type.to_string(),
                                    x_milli: (x * 1000.0) as i32,
                                    y_milli: (y * 1000.0) as i32,
                                    button: "left".to_string(),
                                    click_count: d.clicks.clamp(1, 3) as u8,
                                    delta_x_milli: 0,
                                    delta_y_milli: 0,
                                });
                            })
                            .on_pointer_move_local(
                                move |s: &mut MitsuroUiState, ev: PointerEvent, tx: &mut Tx| {
                                    tx.live_only();
                                    if !throttle_pointer_move_16ms() {
                                        return;
                                    }
                                    let (x, y) = map_surface_point(
                                        s.artifact_preview_layout_rect,
                                        s.artifact_preview_device_size,
                                        ev.x,
                                        ev.y,
                                    );
                                    s.emit(UiCommand::BrowserMouseEvent {
                                        session_id: sid_move.clone(),
                                        event_type: "mouseMoved".to_string(),
                                        x_milli: (x * 1000.0) as i32,
                                        y_milli: (y * 1000.0) as i32,
                                        button: "none".to_string(),
                                        click_count: 0,
                                        delta_x_milli: 0,
                                        delta_y_milli: 0,
                                    });
                                },
                            )
                            .on_secondary_press_local(
                                move |s: &mut MitsuroUiState, ev: PointerEvent, tx: &mut Tx| {
                                    tx.live_only();
                                    let (x, y) = map_surface_point(
                                        s.artifact_preview_layout_rect,
                                        s.artifact_preview_device_size,
                                        ev.x,
                                        ev.y,
                                    );
                                    for ev_ty in ["mousePressed", "mouseReleased"] {
                                        s.emit(UiCommand::BrowserMouseEvent {
                                            session_id: sid_rclick.clone(),
                                            event_type: ev_ty.to_string(),
                                            x_milli: (x * 1000.0) as i32,
                                            y_milli: (y * 1000.0) as i32,
                                            button: "right".to_string(),
                                            click_count: 1,
                                            delta_x_milli: 0,
                                            delta_y_milli: 0,
                                        });
                                    }
                                },
                            )
                            .on_wheel(move |s: &mut MitsuroUiState, ev: WheelEvent, tx: &mut Tx| {
                                tx.live_only();
                                let (x, y) = map_surface_point(
                                    s.artifact_preview_layout_rect,
                                    s.artifact_preview_device_size,
                                    ev.x,
                                    ev.y,
                                );
                                s.emit(UiCommand::BrowserMouseEvent {
                                    session_id: sid_wheel.clone(),
                                    event_type: "mouseWheel".to_string(),
                                    x_milli: (x * 1000.0) as i32,
                                    y_milli: (y * 1000.0) as i32,
                                    button: "none".to_string(),
                                    click_count: 0,
                                    delta_x_milli: (-ev.dx * 1000.0) as i32,
                                    delta_y_milli: (-ev.dy * 1000.0) as i32,
                                });
                                true
                            })
                            .on_key(move |s: &mut MitsuroUiState, ev: &KeyEvent, tx: &mut Tx| {
                                let Some((key, code, txt)) = browser_key_spec(ev) else {
                                    return false;
                                };
                                tx.live_only();
                                s.emit(UiCommand::BrowserKeyEvent {
                                    session_id: sid_key.clone(),
                                    event_type: "keyDown".to_string(),
                                    key: key.clone(),
                                    code: code.clone(),
                                    text: txt,
                                });
                                s.emit(UiCommand::BrowserKeyEvent {
                                    session_id: sid_key.clone(),
                                    event_type: "keyUp".to_string(),
                                    key,
                                    code,
                                    text: None,
                                });
                                true
                            })
                    } else {
                        let art_retry = art.clone();
                        let mut status_box = col()
                            .w_full()
                            .grow(1.0)
                            .padding(24.0)
                            .center()
                            .gap(12.0)
                            .fill(m.background);

                        if let Some(ref err) = s.artifact_preview_error {
                            status_box = status_box
                                .child(
                                    row()
                                        .w_full()
                                        .max_w(400.0)
                                        .px(12.0)
                                        .py(10.0)
                                        .radius(10.0)
                                        .fill(k.c.danger.bg)
                                        .border(1.0, k.c.danger.border)
                                        .child(
                                            text(err.clone())
                                                .font(k.ty.small)
                                                .color(k.c.danger.fg)
                                                .wrap(),
                                        ),
                                )
                                .child(
                                    row()
                                        .gap(8.0)
                                        .child(
                                            Button::new("Retry Preview")
                                                .icon(&ICON_REFRESH)
                                                .variant(ButtonVariant::Neutral)
                                                .control_size(ControlSize::Small)
                                                .on_press(move |s: &mut MitsuroUiState| {
                                                    s.open_artifact(art_retry.clone());
                                                })
                                                .build(k)
                                                .key("artifact-retry-preview-btn"),
                                        )
                                        .child(
                                            Button::new("View Source")
                                                .icon(&ICON_CODE)
                                                .variant(ButtonVariant::GhostMuted)
                                                .control_size(ControlSize::Small)
                                                .on_press(|s: &mut MitsuroUiState| {
                                                    s.artifact_view_mode = ArtifactViewMode::Code;
                                                })
                                                .build(k),
                                        ),
                                );
                        } else {
                            status_box = status_box
                                .child(
                                    row()
                                        .gap(10.0)
                                        .center_y()
                                        .child(Spinner::new().size(16.0).color(m.pulse).build(k))
                                        .child(
                                            text(format!(
                                                "Rendering {} in Atlas Browser…",
                                                art.title
                                            ))
                                            .font(k.ty.ui)
                                            .color(m.foreground),
                                        ),
                                )
                                .child(
                                    Button::new("View Source")
                                        .icon(&ICON_CODE)
                                        .variant(ButtonVariant::GhostMuted)
                                        .control_size(ControlSize::Small)
                                        .on_press(|s: &mut MitsuroUiState| {
                                            s.artifact_view_mode = ArtifactViewMode::Code;
                                        })
                                        .build(k),
                                );
                        }
                        status_box
                    }
                }
                ArtifactKind::Code => col(),
            }
        }
    };

    col()
        .w_full()
        .h_full()
        .child(top)
        .child(el().w_full().h(1.0).fill(m.border))
        .child(subbar)
        .child(el().w_full().h(1.0).fill(m.border))
        .child(body)
}

// ---------------------------------------------------------------------------
// 3. Real Multi-Tab `libghostty-vt` PTY Terminal
// ---------------------------------------------------------------------------

fn build_terminal_tab(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let active = s.active_terminal();
    let active_id = active.map(|t| t.id.clone());

    // Multi-tab Ghostty strip
    let mut tab_bar = row()
        .key("terminal-tab-strip")
        .w_full()
        .px(8.0)
        .py(6.0)
        .gap(4.0)
        .center_y();

    for tab in &s.terminal_tabs {
        let is_selected = active_id.as_deref() == Some(tab.id.as_str());
        let sel_id = tab.id.clone();
        let close_id = tab.id.clone();
        let dot_color = if tab.connected {
            m.success
        } else if tab.error.is_some() || tab.exited_code.is_some() {
            m.error
        } else {
            m.brass
        };
        tab_bar = tab_bar.child(
            row()
                .key(format!("term-tab-{}", tab.id))
                .h(26.0)
                .px(7.0)
                .radius(7.0)
                .gap(5.0)
                .center_y()
                .fill(if is_selected {
                    m.surface_elevated
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if is_selected {
                        m.border
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover(k.c.hover)
                .hit()
                .on_press(move |s: &mut MitsuroUiState| {
                    s.active_terminal_tab = Some(sel_id.clone());
                })
                .child(el().size(6.0, 6.0).radius(3.0).fill(dot_color))
                .child(
                    text(tab.label.clone())
                        .font(if is_selected {
                            k.ty.small_medium
                        } else {
                            k.ty.small
                        })
                        .color(if is_selected {
                            m.foreground
                        } else {
                            m.muted_foreground
                        })
                        .max_w(120.0)
                        .truncate(),
                )
                .child(
                    row()
                        .key(format!("term-tab-close-{}", tab.id))
                        .role("button")
                        .label("Close terminal tab")
                        .size(16.0, 16.0)
                        .radius(4.0)
                        .center()
                        .hover(k.c.hover)
                        .hit()
                        .on_press(move |s: &mut MitsuroUiState| {
                            s.close_terminal_tab(&close_id);
                        })
                        .child(icon(&ICON_CLOSE, 9.0).color(m.muted_foreground)),
                ),
        );
    }

    tab_bar = tab_bar
        .child(
            IconButton::new(&ICON_PLUS)
                .label("New libghostty-vt terminal tab")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut MitsuroUiState| s.create_terminal_tab())
                .build(k)
                .key("term-new-tab-btn"),
        )
        .child(spacer())
        .child(
            IconButton::new(&ICON_EXTERNAL)
                .label("Open external Ghostty window")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut MitsuroUiState| {
                    let working_dir = s.active_directory.clone();
                    s.emit(UiCommand::OpenExternalGhostty { working_dir });
                })
                .build(k)
                .key("term-open-ghostty-btn"),
        );

    // Status & quick-action strip (libghostty-vt badge, grid size, Ctrl+C, Clear, Reconnect)
    let (engine_label, grid_str, scroll_offset, app_cursor, bracketed) = if let Some(t) = active {
        (
            t.backend_label.clone(),
            format!("{}×{}", t.viewport.cols, t.viewport.rows),
            t.viewport.scroll_offset,
            t.viewport.app_cursor_keys,
            t.viewport.bracketed_paste,
        )
    } else {
        (
            "libghostty-vt".to_string(),
            "80×24".to_string(),
            0,
            false,
            false,
        )
    };

    let mut status_bar = row()
        .w_full()
        .px(10.0)
        .py(5.0)
        .gap(6.0)
        .center_y()
        .fill(m.surface_elevated)
        .child(
            Badge::new(engine_label)
                .variant(BadgeVariant::Subtle)
                .build(k),
        )
        .child(
            text(grid_str)
                .font(TextStyle::new(k.ty.small.size - 1.0, 450.0).mono())
                .color(m.muted_foreground),
        );

    if scroll_offset > 0 {
        let tid_bot = active_id.clone().unwrap_or_default();
        status_bar = status_bar.child(
            Button::new(format!("↑ {scroll_offset} · Live"))
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut MitsuroUiState| {
                    s.emit(UiCommand::TerminalScroll {
                        tab_id: tid_bot.clone(),
                        delta_lines: -(scroll_offset as i32),
                    });
                })
                .build(k),
        );
    }

    status_bar = status_bar.child(spacer());

    if let Some(ref tid) = active_id {
        let tid_sigint = tid.clone();
        let tid_clear = tid.clone();
        let tid_reconn = tid.clone();
        status_bar = status_bar
            .child(
                Button::new("Ctrl+C")
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut MitsuroUiState| {
                        s.emit(UiCommand::TerminalInput {
                            tab_id: tid_sigint.clone(),
                            bytes: vec![0x03],
                        });
                    })
                    .build(k)
                    .key("term-ctrl-c-btn"),
            )
            .child(
                Button::new("Clear")
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut MitsuroUiState| {
                        s.emit(UiCommand::TerminalClear {
                            tab_id: tid_clear.clone(),
                        });
                    })
                    .build(k)
                    .key("term-clear-btn"),
            )
            .child(
                IconButton::new(&ICON_REFRESH)
                    .label("Reconnect PTY")
                    .variant(IconButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut MitsuroUiState| {
                        s.emit(UiCommand::ReconnectTerminal {
                            tab_id: tid_reconn.clone(),
                        });
                    })
                    .build(k)
                    .key("term-reconnect-btn"),
            );
    }

    // Real libghostty-vt terminal canvas
    let term_bg = m.background;
    let term_fg = m.foreground;

    let terminal_viewport = if let Some(tab) = active {
        let mono_font = TextStyle::new(12.5, 420.0).mono();
        let grid_col = memo(
            "terminal-grid-memo",
            (
                &tab.id,
                tab.viewport.render_rev,
                tab.viewport.rendered_rows.len(),
                &tab.error,
                m.dark,
                s.ui_scale,
            ),
            || {
                let mut grid = col().w_full().grow(1.0).min_h(0.0).px(10.0).py(8.0);
                if let Some(ref err) = tab.error {
                    grid = grid.child(
                        row()
                            .w_full()
                            .mb(6.0)
                            .px(8.0)
                            .py(5.0)
                            .radius(6.0)
                            .fill(k.c.danger.bg)
                            .border(1.0, k.c.danger.border)
                            .child(
                                text(err.clone())
                                    .font(k.ty.small)
                                    .color(k.c.danger.fg)
                                    .wrap(),
                            ),
                    );
                }
                if tab.viewport.rendered_rows.is_empty() {
                    grid = grid.child(
                        row()
                            .gap(8.0)
                            .center_y()
                            .child(Spinner::new().size(13.0).color(m.pulse).build(k))
                            .child(
                                text("Starting libghostty-vt shell session…")
                                    .font(mono_font)
                                    .color(m.muted_foreground),
                            ),
                    );
                } else {
                    for (ridx, line) in tab.viewport.rendered_rows.iter().enumerate() {
                        grid = grid.child(
                            el().key(format!("gt-row-{}-{ridx}", tab.id))
                                .w_full()
                                .h(17.5)
                                .child(
                                    rich(line.text.clone(), line.spans.clone())
                                        .font(mono_font)
                                        .color(term_fg)
                                        .truncate(),
                                ),
                        );
                    }
                }
                grid
            },
        );

        let tid_key = tab.id.clone();
        let tid_paste = tab.id.clone();
        let tid_wheel = tab.id.clone();
        let tid_layout = tab.id.clone();

        el().key("workbench-terminal-surface")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .fill(term_bg)
            .border(
                1.0,
                if s.terminal_focused {
                    m.pulse.alpha(0.55)
                } else {
                    Color::TRANSPARENT
                },
            )
            .focusable(true)
            .hit()
            .on_press_tx(|s: &mut MitsuroUiState, tx: &mut Tx| {
                s.terminal_focused = true;
                s.browser_focused = false;
                tx.focus("workbench-terminal-surface", false);
            })
            .on_key(move |s: &mut MitsuroUiState, ev: &KeyEvent, tx: &mut Tx| {
                if ev.mods.ctrl && ev.mods.shift {
                    if let Key::Command('c') = ev.key {
                        if let Some(t) = s.active_terminal() {
                            let dump = t
                                .viewport
                                .rendered_rows
                                .iter()
                                .map(|r| r.text.trim_end())
                                .collect::<Vec<_>>()
                                .join("\n");
                            tx.copy(dump);
                            return true;
                        }
                    }
                }
                if ev.mods.shift && matches!(ev.key, Key::PageUp | Key::PageDown) {
                    tx.live_only();
                    let delta = if matches!(ev.key, Key::PageUp) {
                        10
                    } else {
                        -10
                    };
                    s.emit(UiCommand::TerminalScroll {
                        tab_id: tid_key.clone(),
                        delta_lines: delta,
                    });
                    return true;
                }
                if let Some(bytes) = key_event_to_pty_bytes(ev, app_cursor) {
                    tx.live_only();
                    s.emit(UiCommand::TerminalInput {
                        tab_id: tid_key.clone(),
                        bytes,
                    });
                    return true;
                }
                false
            })
            .on_paste(move |s: &mut MitsuroUiState, pasted: &str, tx: &mut Tx| {
                if !pasted.is_empty() {
                    tx.live_only();
                    s.emit(UiCommand::TerminalInput {
                        tab_id: tid_paste.clone(),
                        bytes: paste_to_pty_bytes(pasted, bracketed),
                    });
                }
            })
            .on_wheel(move |s: &mut MitsuroUiState, ev: WheelEvent, tx: &mut Tx| {
                tx.live_only();
                let lines = (ev.dy / 18.0).round() as i32;
                if lines != 0 {
                    s.emit(UiCommand::TerminalScroll {
                        tab_id: tid_wheel.clone(),
                        delta_lines: lines,
                    });
                }
                true
            })
            .on_layout(move |s: &mut MitsuroUiState, rect: [f32; 4]| {
                let inner_w = (rect[2] - 20.0).max(120.0);
                let inner_h = (rect[3] - 16.0).max(80.0);
                let cols = ((inner_w / 7.6).floor() as u16).clamp(24, 240);
                let rows = ((inner_h / 17.5).floor() as u16).clamp(6, 100);
                if (cols, rows) != s.terminal_last_grid {
                    s.terminal_last_grid = (cols, rows);
                    s.emit(UiCommand::TerminalResize {
                        tab_id: tid_layout.clone(),
                        cols,
                        rows,
                    });
                }
            })
            .child(grid_col)
    } else {
        col()
            .w_full()
            .grow(1.0)
            .center()
            .gap(10.0)
            .fill(term_bg)
            .child(icon(&ICON_TERMINAL, 26.0).color(m.muted_foreground))
            .child(
                text("No libghostty-vt terminal open")
                    .font(k.ty.ui)
                    .color(m.muted_foreground),
            )
            .child(
                Button::new("New Terminal")
                    .icon(&ICON_PLUS)
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut MitsuroUiState| s.create_terminal_tab())
                    .build(k)
                    .key("term-empty-new-btn"),
            )
    };

    let mut panel = col()
        .w_full()
        .h_full()
        .child(tab_bar)
        .child(el().w_full().h(1.0).fill(m.border))
        .child(status_bar)
        .child(el().w_full().h(1.0).fill(m.border))
        .child(terminal_viewport);

    if !s.processes.is_empty() {
        let mut procs = col()
            .w_full()
            .px(10.0)
            .py(6.0)
            .gap(4.0)
            .fill(m.surface_elevated);
        procs = procs.child(
            text(format!("BACKGROUND PROCESSES ({})", s.processes.len()))
                .font(TextStyle::new(10.0, 600.0))
                .color(m.muted_foreground),
        );
        for proc_item in s.processes.iter().take(4) {
            let pid = proc_item.id.clone();
            procs = procs.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        text(proc_item.command.clone())
                            .font(k.ty.small)
                            .color(m.foreground)
                            .truncate()
                            .grow(1.0),
                    )
                    .child(
                        Badge::new(proc_item.status.clone())
                            .variant(BadgeVariant::Subtle)
                            .build(k),
                    )
                    .child(
                        Button::new("Stop")
                            .variant(ButtonVariant::Danger)
                            .control_size(ControlSize::Small)
                            .on_press(move |s: &mut MitsuroUiState| {
                                s.emit(UiCommand::KillProcess {
                                    process_id: pid.clone(),
                                });
                            })
                            .build(k),
                    ),
            );
        }
        panel = panel
            .child(el().w_full().h(1.0).fill(m.border))
            .child(procs);
    }

    panel
}

// ---------------------------------------------------------------------------
// 4. Real Embedded Browser (`NativeSurface`) + Native WebKitGTK WebView Window
// ---------------------------------------------------------------------------

fn build_preview_tab(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let active_sid = s
        .active_browser_tab
        .clone()
        .or_else(|| s.browser_tabs.first().map(|t| t.id.clone()));

    // Browser tabs bar + Pop out real WebKitGTK WebView window
    let mut tab_strip = row()
        .key("browser-tab-strip")
        .w_full()
        .px(8.0)
        .py(6.0)
        .gap(4.0)
        .center_y();

    for tab in &s.browser_tabs {
        let is_sel = active_sid.as_deref() == Some(tab.id.as_str());
        let sel_id = tab.id.clone();
        let close_id = tab.id.clone();
        let label = tab
            .title
            .as_deref()
            .filter(|t| !t.trim().is_empty() && !t.eq_ignore_ascii_case("browser"))
            .or(tab.url.as_deref())
            .unwrap_or("Browser")
            .to_string();
        tab_strip = tab_strip.child(
            row()
                .key(format!("browser-tab-{}", tab.id))
                .h(26.0)
                .px(7.0)
                .radius(7.0)
                .gap(5.0)
                .center_y()
                .fill(if is_sel {
                    m.surface_elevated
                } else {
                    Color::TRANSPARENT
                })
                .border(1.0, if is_sel { m.border } else { Color::TRANSPARENT })
                .hover(k.c.hover)
                .hit()
                .on_press(move |s: &mut MitsuroUiState| {
                    s.emit(UiCommand::BrowserSelectTab {
                        session_id: sel_id.clone(),
                    });
                })
                .child(icon(&ICON_GLOBE, 11.0).color(if is_sel {
                    m.pulse
                } else {
                    m.muted_foreground
                }))
                .child(
                    text(label)
                        .font(if is_sel {
                            k.ty.small_medium
                        } else {
                            k.ty.small
                        })
                        .color(if is_sel {
                            m.foreground
                        } else {
                            m.muted_foreground
                        })
                        .max_w(115.0)
                        .truncate(),
                )
                .child(
                    row()
                        .role("button")
                        .label("Close browser tab")
                        .size(16.0, 16.0)
                        .radius(4.0)
                        .center()
                        .hover(k.c.hover)
                        .hit()
                        .on_press(move |s: &mut MitsuroUiState| {
                            s.emit(UiCommand::BrowserCloseTab {
                                session_id: close_id.clone(),
                            });
                        })
                        .child(icon(&ICON_CLOSE, 9.0).color(m.muted_foreground)),
                ),
        );
    }

    let status_dot = if s.browser_connected && s.browser_has_frame {
        m.success
    } else if s.browser_error.is_some() {
        m.error
    } else {
        m.brass
    };
    tab_strip = tab_strip
        .child(
            IconButton::new(&ICON_PLUS)
                .label("New browser tab")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut MitsuroUiState| s.submit_preview_url(true))
                .build(k)
                .key("browser-new-tab-btn"),
        )
        .child(spacer())
        .child(
            row()
                .h(22.0)
                .px(7.0)
                .radius(6.0)
                .gap(5.0)
                .center_y()
                .fill(m.surface_elevated)
                .border(1.0, m.border)
                .child(el().size(5.5, 5.5).radius(3.0).fill(status_dot))
                .child(
                    text(s.browser_backend_label.clone())
                        .font(TextStyle::new(10.5, 550.0).mono())
                        .color(m.muted_foreground),
                ),
        )
        .child(
            IconButton::new(&ICON_EXTERNAL)
                .label("Pop out in separate window")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut MitsuroUiState| {
                    let raw = s.preview_url_input.text.trim().to_string();
                    let url = if raw.is_empty() {
                        "http://127.0.0.1:5173".to_string()
                    } else if raw.starts_with("http://") || raw.starts_with("https://") {
                        raw
                    } else if raw.starts_with(':') {
                        format!("http://127.0.0.1{raw}")
                    } else {
                        format!("https://{raw}")
                    };
                    s.open_url_in_webview(url);
                })
                .build(k)
                .key("preview-open-webview-btn"),
        );

    // Navigation & URL bar
    let is_desktop_vp = s.browser_viewport_mode != "mobile";
    let vp_sid = active_sid.clone().unwrap_or_default();
    let ctrl_sid = active_sid.clone().unwrap_or_default();
    let mut nav_bar = row()
        .w_full()
        .px(8.0)
        .py(6.0)
        .gap(4.0)
        .center_y()
        .fill(m.surface_elevated)
        .child(
            IconButton::new(&ICON_BACK)
                .label("Back")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut MitsuroUiState| s.emit(UiCommand::BrowserBack))
                .build(k),
        )
        .child(
            IconButton::new(&ICON_FORWARD)
                .label("Forward")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut MitsuroUiState| s.emit(UiCommand::BrowserForward))
                .build(k),
        )
        .child(
            IconButton::new(&ICON_REFRESH)
                .label("Reload")
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut MitsuroUiState| s.emit(UiCommand::BrowserReload))
                .build(k),
        )
        .child(
            el().grow(1.0).min_w(0.0).child(
                TextInput::new(&s.preview_url_input)
                    .placeholder("http://127.0.0.1:5173 or https://…")
                    .width(None)
                    .on_edit(|s: &mut MitsuroUiState| &mut s.preview_url_input)
                    .on_submit(|s: &mut MitsuroUiState, _| s.submit_preview_url(false))
                    .build(k)
                    .key("preview-url-input"),
            ),
        )
        .child(
            IconButton::new(if is_desktop_vp {
                &ICON_MONITOR
            } else {
                &ICON_SMARTPHONE
            })
            .label(if is_desktop_vp {
                "Switch to mobile viewport"
            } else {
                "Switch to desktop viewport"
            })
            .variant(IconButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut MitsuroUiState| {
                let next = if s.browser_viewport_mode == "mobile" {
                    "desktop"
                } else {
                    "mobile"
                };
                s.emit(UiCommand::BrowserToggleViewport {
                    session_id: vp_sid.clone(),
                    mode: next.to_string(),
                });
            })
            .build(k)
            .key("browser-viewport-toggle"),
        );

    if s.browser_connected && !s.browser_has_control && !ctrl_sid.is_empty() {
        nav_bar = nav_bar.child(
            Button::new("Control")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut MitsuroUiState| {
                    s.emit(UiCommand::BrowserTakeControl {
                        session_id: ctrl_sid.clone(),
                    });
                })
                .build(k)
                .key("browser-take-control-btn"),
        );
    }

    // Compact discovered local server port pills
    let mut ports_strip = row()
        .w_full()
        .px(10.0)
        .py(5.0)
        .gap(5.0)
        .center_y()
        .flex_wrap();
    if !s.preview_ports.is_empty() {
        ports_strip = ports_strip.child(
            text("LOCAL")
                .font(TextStyle::new(10.0, 650.0))
                .color(m.muted_foreground),
        );
        for port in &s.preview_ports {
            let p_url = port.url.clone();
            let p_url_wv = port.url.clone();
            ports_strip = ports_strip.child(
                row()
                    .key(format!("port-pill-{}", port.port))
                    .h(23.0)
                    .px(7.0)
                    .radius(6.0)
                    .gap(5.0)
                    .center_y()
                    .fill(m.surface_elevated)
                    .border(1.0, m.border)
                    .hover(k.c.hover)
                    .hit()
                    .on_press(move |s: &mut MitsuroUiState| {
                        s.preview_url_input = rune::TextEdit::new(p_url.clone());
                        s.submit_preview_url(false);
                    })
                    .child(el().size(5.5, 5.5).radius(3.0).fill(if port.active {
                        m.success
                    } else {
                        m.muted_foreground
                    }))
                    .child(
                        text(format!(":{} {}", port.port, port.name))
                            .font(TextStyle::new(11.0, 500.0).mono())
                            .color(m.foreground),
                    )
                    .child(
                        row()
                            .role("button")
                            .label("Open port in WebView window")
                            .size(15.0, 15.0)
                            .radius(4.0)
                            .center()
                            .hover(k.c.hover)
                            .hit()
                            .on_press(move |s: &mut MitsuroUiState| {
                                s.open_url_in_webview(p_url_wv.clone());
                            })
                            .child(icon(&ICON_EXTERNAL, 10.0).color(m.muted_foreground)),
                    ),
            );
        }
    }

    // Main live GPU Chromium viewport OR quick-launch WebView card
    let viewport = if s.browser_has_frame {
        let sid_drag = active_sid.clone().unwrap_or_default();
        let sid_move = active_sid.clone().unwrap_or_default();
        let sid_rclick = active_sid.clone().unwrap_or_default();
        let sid_wheel = active_sid.clone().unwrap_or_default();
        let sid_key = active_sid.unwrap_or_default();

        el().key("workbench-browser-surface")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .fill(m.background)
            .native_surface(&s.browser_surface, SurfaceFit::Fit)
            .focusable(true)
            .hit()
            .on_layout(|s: &mut MitsuroUiState, rect: [f32; 4]| {
                let prev = s.browser_layout_rect;
                s.browser_layout_rect = rect;
                let dw = (rect[2] - prev[2]).abs();
                let dh = (rect[3] - prev[3]).abs();
                if rect[2] >= 200.0 && rect[3] >= 160.0 && (dw >= 16.0 || dh >= 16.0) {
                    s.emit(UiCommand::BrowserResize {
                        width: rect[2].round() as u32,
                        height: rect[3].round() as u32,
                    });
                }
            })
            .on_drag(move |s: &mut MitsuroUiState, d: &mut Drag, tx: &mut Tx| {
                if d.phase == Phase::Down {
                    s.browser_focused = true;
                    s.terminal_focused = false;
                    tx.focus("workbench-browser-surface", false);
                } else {
                    tx.live_only();
                }
                let (x, y) = map_browser_point(s, d.x, d.y);
                let event_type = match d.phase {
                    Phase::Down => "mousePressed",
                    Phase::Move => "mouseMoved",
                    Phase::Up => "mouseReleased",
                };
                s.emit(UiCommand::BrowserMouseEvent {
                    session_id: sid_drag.clone(),
                    event_type: event_type.to_string(),
                    x_milli: (x * 1000.0) as i32,
                    y_milli: (y * 1000.0) as i32,
                    button: "left".to_string(),
                    click_count: d.clicks.clamp(1, 3) as u8,
                    delta_x_milli: 0,
                    delta_y_milli: 0,
                });
            })
            .on_pointer_move_local(
                move |s: &mut MitsuroUiState, ev: PointerEvent, tx: &mut Tx| {
                    tx.live_only();
                    if !s.browser_has_control || !throttle_pointer_move_16ms() {
                        return;
                    }
                    let (x, y) = map_browser_point(s, ev.x, ev.y);
                    s.emit(UiCommand::BrowserMouseEvent {
                        session_id: sid_move.clone(),
                        event_type: "mouseMoved".to_string(),
                        x_milli: (x * 1000.0) as i32,
                        y_milli: (y * 1000.0) as i32,
                        button: "none".to_string(),
                        click_count: 0,
                        delta_x_milli: 0,
                        delta_y_milli: 0,
                    });
                },
            )
            .on_secondary_press_local(
                move |s: &mut MitsuroUiState, ev: PointerEvent, tx: &mut Tx| {
                    tx.live_only();
                    let (x, y) = map_browser_point(s, ev.x, ev.y);
                    for ev_ty in ["mousePressed", "mouseReleased"] {
                        s.emit(UiCommand::BrowserMouseEvent {
                            session_id: sid_rclick.clone(),
                            event_type: ev_ty.to_string(),
                            x_milli: (x * 1000.0) as i32,
                            y_milli: (y * 1000.0) as i32,
                            button: "right".to_string(),
                            click_count: 1,
                            delta_x_milli: 0,
                            delta_y_milli: 0,
                        });
                    }
                },
            )
            .on_wheel(move |s: &mut MitsuroUiState, ev: WheelEvent, tx: &mut Tx| {
                tx.live_only();
                let (x, y) = map_browser_point(s, ev.x, ev.y);
                s.emit(UiCommand::BrowserMouseEvent {
                    session_id: sid_wheel.clone(),
                    event_type: "mouseWheel".to_string(),
                    x_milli: (x * 1000.0) as i32,
                    y_milli: (y * 1000.0) as i32,
                    button: "none".to_string(),
                    click_count: 0,
                    delta_x_milli: (-ev.dx * 1000.0) as i32,
                    delta_y_milli: (-ev.dy * 1000.0) as i32,
                });
                true
            })
            .on_key(move |s: &mut MitsuroUiState, ev: &KeyEvent, tx: &mut Tx| {
                let Some((key, code, txt)) = browser_key_spec(ev) else {
                    return false;
                };
                tx.live_only();
                s.emit(UiCommand::BrowserKeyEvent {
                    session_id: sid_key.clone(),
                    event_type: "keyDown".to_string(),
                    key: key.clone(),
                    code: code.clone(),
                    text: txt,
                });
                s.emit(UiCommand::BrowserKeyEvent {
                    session_id: sid_key.clone(),
                    event_type: "keyUp".to_string(),
                    key,
                    code,
                    text: None,
                });
                true
            })
    } else {
        let mut status_col = col()
            .w_full()
            .grow(1.0)
            .padding(24.0)
            .center()
            .gap(12.0)
            .fill(m.background);

        if let Some(ref err) = s.browser_error {
            status_col = status_col
                .child(
                    row()
                        .w_full()
                        .max_w(380.0)
                        .px(12.0)
                        .py(10.0)
                        .radius(10.0)
                        .fill(k.c.danger.bg)
                        .border(1.0, k.c.danger.border)
                        .child(
                            text(err.clone())
                                .font(k.ty.small)
                                .color(k.c.danger.fg)
                                .wrap(),
                        ),
                )
                .child(
                    Button::new("Retry Browser")
                        .icon(&ICON_REFRESH)
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut MitsuroUiState| s.submit_preview_url(false))
                        .build(k)
                        .key("preview-load-inline-btn"),
                );
        } else {
            let current_url = s.preview_url_input.text.trim().to_string();
            status_col = status_col
                .child(
                    row()
                        .gap(10.0)
                        .center_y()
                        .child(Spinner::new().size(16.0).color(m.pulse).build(k))
                        .child(
                            text(format!("Starting {} Browser…", s.browser_backend_label))
                                .font(k.ty.ui)
                                .color(m.foreground),
                        ),
                )
                .child(
                    text(if current_url.is_empty() {
                        "http://127.0.0.1:5173".to_string()
                    } else {
                        current_url
                    })
                    .font(k.ty.mono)
                    .color(m.muted_foreground),
                )
                .child(
                    Button::new("Reload")
                        .icon(&ICON_PLAY)
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut MitsuroUiState| s.submit_preview_url(false))
                        .build(k)
                        .key("preview-load-inline-btn"),
                );
        }
        status_col
    };

    let mut panel = col()
        .w_full()
        .h_full()
        .child(tab_strip)
        .child(el().w_full().h(1.0).fill(m.border))
        .child(nav_bar)
        .child(el().w_full().h(1.0).fill(m.border));

    if !s.preview_ports.is_empty() {
        panel = panel
            .child(ports_strip)
            .child(el().w_full().h(1.0).fill(m.border));
    }

    panel.child(viewport)
}

fn throttle_pointer_move_16ms() -> bool {
    static LAST_MOVE_MS: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let prev = LAST_MOVE_MS.load(Ordering::Relaxed);
    if now.saturating_sub(prev) < 16 {
        return false;
    }
    LAST_MOVE_MS.store(now, Ordering::Relaxed);
    true
}

fn map_browser_point(s: &MitsuroUiState, local_x: f32, local_y: f32) -> (f32, f32) {
    map_surface_point(
        s.browser_layout_rect,
        s.browser_device_size,
        local_x,
        local_y,
    )
}

fn map_surface_point(
    layout_rect: [f32; 4],
    device_size: (f32, f32),
    local_x: f32,
    local_y: f32,
) -> (f32, f32) {
    let w = layout_rect[2].max(1.0);
    let h = layout_rect[3].max(1.0);
    let (dev_w, dev_h) = device_size;
    // Account for `SurfaceFit::Fit` letterboxing inside the container.
    let scale = (w / dev_w.max(1.0)).min(h / dev_h.max(1.0));
    let drawn_w = dev_w * scale;
    let drawn_h = dev_h * scale;
    let pad_x = (w - drawn_w) * 0.5;
    let pad_y = (h - drawn_h) * 0.5;
    let nx = ((local_x - pad_x) / drawn_w.max(1.0)).clamp(0.0, 1.0);
    let ny = ((local_y - pad_y) / drawn_h.max(1.0)).clamp(0.0, 1.0);
    (nx * dev_w, ny * dev_h)
}

fn browser_key_spec(ev: &KeyEvent) -> Option<(String, String, Option<String>)> {
    match &ev.key {
        Key::Text(t) if !t.is_empty() => Some((t.clone(), t.clone(), Some(t.clone()))),
        Key::Enter => Some(("Enter".into(), "Enter".into(), Some("\r".into()))),
        Key::Backspace => Some(("Backspace".into(), "Backspace".into(), None)),
        Key::Tab => Some(("Tab".into(), "Tab".into(), None)),
        Key::Escape => Some(("Escape".into(), "Escape".into(), None)),
        Key::Left => Some(("ArrowLeft".into(), "ArrowLeft".into(), None)),
        Key::Right => Some(("ArrowRight".into(), "ArrowRight".into(), None)),
        Key::Up => Some(("ArrowUp".into(), "ArrowUp".into(), None)),
        Key::Down => Some(("ArrowDown".into(), "ArrowDown".into(), None)),
        Key::Home => Some(("Home".into(), "Home".into(), None)),
        Key::End => Some(("End".into(), "End".into(), None)),
        Key::PageUp => Some(("PageUp".into(), "PageUp".into(), None)),
        Key::PageDown => Some(("PageDown".into(), "PageDown".into(), None)),
        Key::Delete => Some(("Delete".into(), "Delete".into(), None)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 5. Tasks & Schedules
// ---------------------------------------------------------------------------

fn build_tasks_tab(s: &MitsuroUiState, k: &Kit, m: MitsuroTokens) -> El {
    let tasks_body = if s.tasks.is_empty() {
        text("No active checklist items on this thread.")
            .font(k.ty.text_small)
            .color(m.muted_foreground)
            .wrap()
    } else {
        let mut rows = col().w_full().gap(9.0);
        for task in &s.tasks {
            let (dot_color, badge_label, badge_var) = match task.status {
                ThreadTaskStatusDto::Completed => (m.success, "done", BadgeVariant::Subtle),
                ThreadTaskStatusDto::InProgress => (m.pulse, "active", BadgeVariant::Accent),
                ThreadTaskStatusDto::Skipped => (m.muted_foreground, "skip", BadgeVariant::Subtle),
                ThreadTaskStatusDto::Pending => (m.brass, "todo", BadgeVariant::Neutral),
            };
            rows = rows.child(
                row()
                    .key(format!("task-{}", task.id))
                    .w_full()
                    .gap(10.0)
                    .center_y()
                    .child(el().size(7.0, 7.0).radius(4.0).fill(dot_color))
                    .child(
                        text(task.title.clone())
                            .font(k.ty.text_small)
                            .color(m.foreground)
                            .wrap()
                            .grow(1.0),
                    )
                    .child(Badge::new(badge_label).variant(badge_var).build(k)),
            );
        }
        rows
    };

    let sched_body = if s.schedules.is_empty() {
        text("No scheduled background runs configured.")
            .font(k.ty.text_small)
            .color(m.muted_foreground)
            .wrap()
    } else {
        let mut rows = col().w_full().gap(8.0);
        for sched in &s.schedules {
            let run_id = sched.id.clone();
            let toggle_id = sched.id.clone();
            let is_paused = sched.status.eq_ignore_ascii_case("paused");
            rows = rows.child(
                col()
                    .key(format!("sched-{}", sched.id))
                    .w_full()
                    .padding(10.0)
                    .radius(10.0)
                    .fill(m.background)
                    .border(1.0, m.border)
                    .gap(8.0)
                    .child(
                        row()
                            .w_full()
                            .center_y()
                            .gap(8.0)
                            .child(
                                text(sched.name.clone())
                                    .font(k.ty.text_small_medium)
                                    .color(m.foreground)
                                    .truncate()
                                    .grow(1.0),
                            )
                            .child(
                                Badge::new(sched.status.clone())
                                    .variant(if is_paused {
                                        BadgeVariant::Neutral
                                    } else {
                                        BadgeVariant::Accent
                                    })
                                    .build(k),
                            ),
                    )
                    .child(
                        row()
                            .w_full()
                            .gap(6.0)
                            .child(
                                Button::new("Run now")
                                    .variant(ButtonVariant::Neutral)
                                    .control_size(ControlSize::Small)
                                    .on_press(move |s: &mut MitsuroUiState| {
                                        s.emit(UiCommand::RunSchedule {
                                            schedule_id: run_id.clone(),
                                        });
                                    })
                                    .build(k),
                            )
                            .child(
                                Button::new(if is_paused { "Resume" } else { "Pause" })
                                    .variant(ButtonVariant::GhostMuted)
                                    .control_size(ControlSize::Small)
                                    .on_press(move |s: &mut MitsuroUiState| {
                                        s.emit(UiCommand::ToggleSchedulePause {
                                            schedule_id: toggle_id.clone(),
                                            pause: !is_paused,
                                        });
                                    })
                                    .build(k),
                            ),
                    ),
            );
        }
        rows
    };

    col()
        .w_full()
        .h_full()
        .padding(12.0)
        .gap(12.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(section_card("Thread Tasks", &ICON_TASKS, tasks_body, k, m))
        .child(section_card("Schedules", &ICON_CLOCK, sched_body, k, m))
}

fn section_card(
    title: &'static str,
    glyph: &'static rune::Icon,
    body: El,
    k: &Kit,
    m: MitsuroTokens,
) -> El {
    col()
        .w_full()
        .radius(12.0)
        .fill(m.surface_elevated)
        .border(1.0, m.border)
        .child(
            row()
                .w_full()
                .px(12.0)
                .py(10.0)
                .gap(8.0)
                .center_y()
                .child(icon(glyph, 13.0).color(m.muted_foreground))
                .child(text(title).font(k.ty.text_small_medium).color(m.foreground)),
        )
        .child(el().w_full().h(1.0).fill(m.border))
        .child(col().w_full().padding(12.0).gap(8.0).child(body))
}

#[allow(dead_code)]
fn _keep_unused_icon() -> &'static rune::Icon {
    &ICON_FILE
}
